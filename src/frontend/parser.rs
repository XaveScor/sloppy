use super::*;
use crate::ast::*;
use crate::integer::IntKind;

#[derive(Clone)]
pub struct Integer(pub(super) sM3_ast_Integer);

#[derive(Clone)]
struct Source(Rc<str>);
impl Source {
    fn named(&self, n: &sM3_ast_Named) -> Type {
        let name = n.m_name.text().to_owned();
        if name == "$tuple" {
            Type::Tuple(n.m_arguments_list.iter().map(|t| self.ty(t)).collect())
        } else if n.m_parameter {
            Type::Param(name)
        } else if n.m_arguments_list.is_empty() {
            Type::Record(name)
        } else {
            Type::Applied(
                name,
                n.m_arguments_list.iter().map(|t| self.ty(t)).collect(),
            )
        }
    }

    fn ty(&self, t: &sM3_ast_Type) -> Type {
        use sM3_ast_Type::*;
        match t {
            V0(p) => match p.m_name.text() {
                "bool" => Type::Bool,
                "bytes" => Type::List(Box::new(IntKind::U8.ty())),
                "str" => Type::Str,
                "void" => Type::Void,
                "Buffer" => Type::Buffer,
                name => IntKind::parse(name).unwrap().ty(),
            },
            V1(list) => Type::List(Box::new(self.refined(
                self.ty(&list.m_item),
                "<element>",
                list.m_binder.text(),
                &list.m_conditions,
            ))),
            V2(n) => self.named(n),
            V3(loan) => Type::Borrow(Box::new(self.ty(&loan.m_target))),
        }
    }

    fn refined(&self, base: Type, name: &str, binder: &str, items: &[sM3_ast_Expr]) -> Type {
        if items.is_empty() {
            return base;
        }
        Type::Refined(Rc::new(Refinement {
            name: name.into(),
            binder: binder.into(),
            base,
            conditions: items.iter().map(|e| self.expr(e)).collect(),
        }))
    }
}
impl Source {
    fn pos(&self, at: &sM5_lexer_Cursor) -> Pos {
        Pos {
            file: if at.m_file.bytes().is_empty() {
                self.0.clone()
            } else {
                at.m_file.text().into()
            },
            line: at.m_line as usize,
            column: at.m_column as usize,
        }
    }

    fn error(&self, e: sM6_parser_ParseError) -> Errors {
        self.pos(&e.m_at)
            .issue(e.m_code.diagnostic_literal(), e.m_message.text())
    }

    fn bindings(&self, bindings: &[sM3_ast_Binding]) -> Vec<Binding> {
        bindings
            .iter()
            .map(|b| Binding {
                private: b.m_hidden,
                name: b.m_name.text().into(),
                ty: self.ty(&b.m_ty),
            })
            .collect()
    }

    fn effects(&self, items: &[sM3_ast_ErrorType]) -> Vec<(Pos, Type)> {
        items
            .iter()
            .map(|e| (self.pos(&e.m_at), self.ty(&e.m_ty)))
            .collect()
    }

    fn prototype(&self, p: &sM3_ast_Prototype) -> Prototype {
        Prototype {
            params: self.bindings(&p.m_params),
            result: self.ty(&p.m_output),
            failures: self.effects(&p.m_failures),
        }
    }

    fn generics(&self, items: &[sM3_ast_Generic]) -> Vec<Generic> {
        items
            .iter()
            .map(|g| Generic {
                name: g.m_name.text().into(),
                callback: match &g.m_callback {
                    sM3_ast_Callback::V0(_) => None,
                    sM3_ast_Callback::V1(p) => Some(self.prototype(p)),
                },
            })
            .collect()
    }

    fn expr(&self, e: &sM3_ast_Expr) -> Expr {
        Expr {
            tree: Rc::new(Tree(e.clone())),
            pos: self.pos(&e.m_at),
        }
    }

    fn nominal(&self, n: &sM3_ast_Nominal) -> Nominal {
        Nominal {
            refinement: (!n.m_conditions.is_empty()).then(|| {
                self.refined(
                    self.ty(&n.m_variants[0]),
                    n.m_name.text(),
                    n.m_binder.text(),
                    &n.m_conditions,
                )
            }),
            public: n.m_public,
            name: n.m_name.text().into(),
            generics: self.generics(&n.m_generics),
            variants: n
                .m_variants
                .iter()
                .map(|t| Variant { ty: self.ty(t) })
                .collect(),
        }
    }

    fn record(&self, r: &sM3_ast_Record) -> Record {
        Record {
            public: r.m_public,
            name: r.m_name.text().into(),
            generics: self.generics(&r.m_generics),
            resource: r.m_linear,
            fields: self.bindings(&r.m_fields),
        }
    }

    fn signature(&self, f: &sM3_ast_Function) -> Function {
        let outputs: Vec<String> = f.m_outputs.iter().map(|n| n.text().into()).collect();
        Function {
            pure: f.m_is_pure,
            outputs,
            pos: self.pos(&f.m_at),
            public: f.m_public,
            name: f.m_name.text().into(),
            generics: self.generics(&f.m_generics),
            asynchronous: f.m_asynchronous,
            external: f.m_external,
            test: f.m_testing,
            params: self.bindings(&f.m_params),
            result: self.ty(&f.m_output),
            failures: self.effects(&f.m_failures),
            requires: f.m_pre.iter().map(|e| self.expr(e)).collect(),
            ensures: f.m_post.iter().map(|e| self.expr(e)).collect(),
        }
    }

    fn append(&self, program: &mut Program, unit: &sM3_ast_File) {
        program
            .constants
            .extend(unit.m_constants.iter().map(|c| Constant {
                public: c.m_public,
                name: c.m_name.text().into(),
                kind: IntKind::parse(c.m_base.text()).unwrap(),
                value: Integer(c.m_value.clone()),
            }));
        program
            .nominal
            .extend(unit.m_nominal.iter().map(|n| self.nominal(n)));
        program
            .records
            .extend(unit.m_records.iter().map(|r| self.record(r)));
        program
            .functions
            .extend(unit.m_functions.iter().map(|f| self.signature(f)));
    }
}

#[derive(Clone)]
pub struct Tree(pub(super) sM3_ast_Expr);

// Keep the parsed trees in Sloppy until the loader has visited dependencies.
// A source and its adjacent suite share a scope but have distinct positions.
#[derive(Clone, Default)]
pub struct Unit {
    pub module: Option<(Pos, String)>,
    pub imports: Vec<(Pos, String)>,
    pub external: Option<Pos>,
    pub has_tests: bool,
    files: Vec<(Source, sM5_trees_Tree)>,
}

#[cfg(test)]
pub fn read(unit: &mut Unit, file: &str, text: &str, tests: bool) -> Result<()> {
    read_with_cache(unit, file, text, tests, None)
}

pub fn read_with_cache(
    unit: &mut Unit,
    file: &str,
    text: &str,
    tests: bool,
    cache: Option<&mut cache::Cache>,
) -> Result<()> {
    let source = Source(file.into());
    let has_module = unit.module.is_some();
    let parse = || {
        let input = Str::owned(text.as_bytes().to_vec());
        match fM6_parser_parse(input, tests, has_module, false) {
            outM6_parser_parse::Done(parsed) => Ok(parsed.m_file),
            outM6_parser_parse::errM6_parser_ParseError(e) => Err(source.error(e)),
        }
    };
    let image = match cache {
        Some(c) => c.parse(file, text.as_bytes(), tests, has_module, parse)?,
        None => fM5_trees_plain(parse()?),
    };
    let tree = &image.m_file;
    if let outM7_resolve_headers::errM6_parser_ParseError(e) = fM7_resolve_headers(tree.clone()) {
        return Err(source.error(e));
    }
    let header = |h: &sM3_ast_Header| (source.pos(&h.m_at), h.m_name.text().into());
    if let sM3_ast_Module::V1(h) = &tree.m_header {
        unit.module = Some(header(h));
    }
    unit.imports.extend(tree.m_imports.iter().map(header));
    for f in tree.m_functions.iter() {
        unit.has_tests |= f.m_testing;
        if f.m_external && unit.external.is_none() {
            unit.external = Some(source.pos(&f.m_at));
        }
    }
    unit.files.push((source, image));
    Ok(())
}

pub struct Imports(sM7_resolve_Imports);

impl Imports {
    pub fn new() -> Self {
        Self(fM7_resolve_imports())
    }

    pub fn add(&mut self, pos: &Pos, path: &str) -> Result<()> {
        let alias = path.rsplit('.').next().unwrap();
        if !fM7_resolve_add_import(&mut self.0, alias.into(), path.into()) {
            return Err(pos.issue("E0601", format!("duplicate import '{alias}'")));
        }
        Ok(())
    }
}

#[derive(Default)]
pub struct Resolved {
    files: Vec<(Source, sM5_trees_Tree)>,
    module: Option<(Pos, String)>,
    imports: Vec<(Pos, String)>,
    pub adapters: Vec<std::path::PathBuf>,
}

impl Resolved {
    pub(super) fn files(&self) -> Rc<Vec<sM3_ast_File>> {
        list(self.files.iter().map(|(_, tree)| tree.m_file.clone()))
    }

    // Inspect describes the original templates, independent of instantiation.
    pub fn interface(&self) -> Program {
        let mut out = Program {
            module: self.module.clone(),
            imports: self.imports.clone(),
            ..Program::default()
        };
        for (source, tree) in &self.files {
            source.append(&mut out, &tree.m_file);
        }
        out
    }

    pub fn expand<'a>(
        &self,
        mut cache: Option<&'a mut cache::Cache>,
        tests: bool,
    ) -> Result<(Program, effects::Context, Option<cache::Plan<'a>>)> {
        let source = |index: u64| &self.files[index as usize].0;
        let prior = cache
            .as_deref_mut()
            .map_or_else(|| "".into(), |c| c.expansion(tests));
        let output = match f_expand(
            list(self.files.iter().map(|(_, tree)| tree.clone())),
            cache.is_some(),
            prior,
        ) {
            out_expand::Done(output) => output,
            out_expand::errM5_cache_Invalid(_) => return Err(cache.unwrap().malformed()),
            out_expand::errM8_generics_Failure(e) => return Err(source(e.m_file).error(e.m_error)),
        };
        if let Some(c) = cache.as_deref_mut() {
            c.expanded(tests, self.files.len(), &output);
        }
        let mut out = Program::default();
        let checked = output.m_checked;
        let expanded = checked.m_program;
        let paths = list(self.files.iter().map(|(s, _)| Str::from(s.0.as_ref())));
        let contracts = contracts::prepare(&expanded, paths.clone())?;
        let mut context = effects::Context {
            graph: output.m_context,
            indirect: checked.m_indirect,
            program: expanded,
            bodies: output.m_bodies,
            contracts,
            paths,
        };
        let mut plan = cache.map(|cache| {
            cache.plan(
                &context,
                tests,
                self.files.iter().map(|(src, _)| Str::from(src.0.as_ref())),
            )
        });
        for index in 0..context.program.m_functions.len() {
            let v = &context.program.m_functions[index];
            let src = source(v.m_file);
            let f = src.signature(&v.m_item);
            // Pure definitions are also proof templates for other functions.
            let hit = plan
                .as_mut()
                .is_some_and(|p| p.prepare(&context, &f, index));
            if f.pure || !hit {
                if let Some(p) = &mut plan {
                    let item = &mut Rc::make_mut(&mut context.program.m_functions)[index].m_item;
                    p.restore_body(&context.bodies[index], item)?;
                }
            }
            out.functions.push(f);
        }
        Ok((out, context, plan))
    }
}

pub struct Registry(
    sM7_resolve_Registry,
    std::collections::BTreeMap<String, Str>,
);

impl Default for Registry {
    fn default() -> Self {
        Self(f_new_registry(), Default::default())
    }
}

impl Registry {
    pub fn resolve(
        &mut self,
        unit: Unit,
        prefix: &str,
        imports: Imports,
        program: &mut Resolved,
        cache: Option<&mut cache::Cache>,
    ) -> Result<()> {
        let mut scope = fM7_resolve_begin(
            std::mem::replace(&mut self.0, f_new_registry()),
            prefix.into(),
            imports.0,
        );
        for (source, image) in &unit.files {
            if let outM7_resolve_collect::errM6_parser_ParseError(e) =
                fM7_resolve_collect(&mut scope, image.m_file.clone())
            {
                return Err(source.error(e));
            }
        }
        let (sources, images): (Vec<_>, Vec<_>) = unit.files.into_iter().unzip();
        let mut rewrite = |files: Vec<sM3_ast_File>| -> Result<Vec<sM3_ast_File>> {
            let mut resolved = vec![];
            for (source, file) in sources.iter().zip(files) {
                match fM7_resolve_rewrite(&mut scope, file) {
                    outM7_resolve_rewrite::Done(tree) => resolved.push(tree),
                    outM7_resolve_rewrite::errM6_parser_ParseError(e) => {
                        return Err(source.error(e))
                    }
                }
            }
            if let Some(alias) = fM7_resolve_unused(scope.clone()).optional() {
                let (pos, _) = unit
                    .imports
                    .iter()
                    .find(|(_, path)| path.rsplit('.').next() == Some(alias.as_str()))
                    .expect("unknown import returned by resolver");
                return Err(pos.issue("E0601", format!("unused import '{alias}'")));
            }
            Ok(resolved)
        };
        let resolved = if let Some(cache) = cache {
            // The entire direct import surface is part of the key, including
            // newly exported names. Private bodies never cross this boundary.
            let mut key = vec![];
            for bytes in std::iter::once(prefix.as_bytes())
                .chain(images.iter().map(|tree| tree.m_data.bytes()))
                .chain(unit.imports.iter().map(|(_, name)| self.1[name].bytes()))
            {
                key.extend_from_slice(&bytes.len().to_le_bytes());
                key.extend_from_slice(bytes);
            }
            if let Some(name) = prefix.strip_suffix('.') {
                self.1
                    .insert(name.into(), fM7_resolve_surface(images[0].m_file.clone()));
            }
            cache.resolve(&sources[0].0, prefix, &key, images, rewrite)?
        } else {
            let files = images.into_iter().map(|image| image.m_file).collect();
            rewrite(files)?.into_iter().map(fM5_trees_plain).collect()
        };
        program.files.extend(sources.into_iter().zip(resolved));
        if prefix.is_empty() {
            program.module = unit.module;
            program.imports = unit.imports;
        }
        self.0 = fM7_resolve_finish(scope);
        Ok(())
    }
}

#[cfg(test)]
pub fn parse(program: &mut Program, file: &str, text: &str, tests: bool) -> Result<()> {
    let mut unit = Unit {
        module: program.module.clone(),
        ..Unit::default()
    };
    read(&mut unit, file, text, tests)?;
    program.module = unit.module;
    program.imports.extend(unit.imports);
    for (source, tree) in unit.files {
        source.append(program, &tree.m_file);
    }
    Ok(())
}

pub fn format(file: &str, text: &str, tests: bool) -> Result<String> {
    match f_format(Str::owned(text.as_bytes().to_vec()), tests) {
        out_format::Done(formatted) => Ok(formatted.text().to_owned()),
        out_format::errM6_parser_ParseError(e) => Err(Source(file.into()).error(e)),
        out_format::errM3_fmt_ChangedTokens(_) => {
            Err(format!("{file}: formatting changed tokens").into())
        }
    }
}

#[cfg(test)]
#[path = "../../tests/grammar/mod.rs"]
mod grammar;
