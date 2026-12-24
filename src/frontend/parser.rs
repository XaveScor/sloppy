use super::*;
use crate::ast::*;
use crate::integer::IntKind;

fn integer(n: &sM3_ast_Integer) -> crate::integer::Int {
    crate::integer::Int::new(n.m_negative, n.m_magnitude.text().parse().unwrap())
}

#[derive(Clone)]
struct Source(Rc<str>, Rc<std::collections::BTreeMap<String, Type>>);
impl Source {
    fn named(&self, n: &sM3_ast_Named) -> Type {
        let name = n.m_name.text().to_owned();
        if name == "$tuple" {
            Type::Tuple(n.m_arguments_list.iter().map(|t| self.ty(t)).collect())
        } else if n.m_parameter {
            Type::Param(name)
        } else if n.m_arguments_list.is_empty() {
            self.1.get(&name).cloned().unwrap_or(Type::Record(name))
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
                "bytes" => Type::bytes(),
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
                false,
            ))),
            V2(n) => self.named(n),
            V3(loan) => Type::Borrow(Box::new(self.ty(&loan.m_target))),
        }
    }

    fn refined(
        &self,
        base: Type,
        name: &str,
        binder: &str,
        items: &[sM3_ast_Expr],
        local: bool,
    ) -> Type {
        if items.is_empty() {
            return base;
        }
        Type::Refined(Rc::new(Refinement {
            name: name.into(),
            binder: binder.into(),
            base,
            local,
            conditions: items.iter().map(|e| self.expr(e)).collect(),
        }))
    }
}
fn literal(lit: &sM3_ast_Literal) -> Expression {
    use sM3_ast_Literal::*;
    match lit {
        V0(n) => Expression::Int(integer(n)),
        V1(b) => Expression::Bool(*b),
        V2(s) => Expression::Str(s.to_vec()),
        V3(b) => Expression::Bytes(b.to_vec()),
        V4(b) => Expression::Byte(*b),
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
                pos: self.pos(&b.m_at),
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
        use sM3_ast_Expression::*;
        use Expression as E;
        let boxed = |v| Box::new(self.expr(v));
        let kind = match &e.m_kind {
            V0(lit) => literal(lit),
            V13(c) => E::Constant(
                IntKind::parse(c.m_base.text()).unwrap(),
                integer(&c.m_value),
            ),
            V1(v) => E::Var(v.m_name.text().into()),
            V2(items) => E::List(items.iter().map(|item| self.expr(item)).collect()),
            V3(m) => E::Move(boxed(&m.m_value)),
            V4(b) => E::Borrow(boxed(&b.m_value)),
            V5(n) => E::New(
                self.ty(&n.m_ty),
                n.m_fields
                    .iter()
                    .map(|f| (f.m_label.text().into(), self.expr(&f.m_value)))
                    .collect(),
            ),
            V6(c) => E::Call(
                c.m_name.text().into(),
                c.m_arguments_list
                    .iter()
                    .map(|a| Arg {
                        label: a.m_label.optional(),
                        value: self.expr(&a.m_value),
                    })
                    .collect(),
                CallMode {
                    propagate: c.m_propagate,
                    awaited: c.m_awaited,
                },
            ),
            V7(f) => E::Field(boxed(&f.m_base), f.m_name.text().into()),
            V8(i) => E::Index(boxed(&i.m_base), boxed(&i.m_index)),
            V9(u) => E::Unary(u.m_op.text().into(), boxed(&u.m_value)),
            V10(b) => E::Binary(b.m_op.text().into(), boxed(&b.m_left), boxed(&b.m_right)),
            V11(s) => E::Slice(
                boxed(&s.m_base),
                self.optional_expr(&s.m_start).map(Box::new),
                self.optional_expr(&s.m_end).map(Box::new),
                s.m_inclusive,
            ),
            V12(c) => E::Choice(
                boxed(&c.m_value),
                self.cases(&c.m_cases, |case| match &case.m_action {
                    sM3_ast_Consequence::V0(e) => {
                        let action = self.expr(e);
                        if matches!(&action.kind,E::Call(name,..) if name=="panic") {
                            let pos = action.pos.clone();
                            Expr {
                                tree: None,
                                pos: pos.clone(),
                                kind: E::Block(vec![Stmt {
                                    pos,
                                    kind: Statement::Call(action),
                                }]),
                            }
                        } else {
                            action
                        }
                    }
                    sM3_ast_Consequence::V1(body) => Expr {
                        tree: None,
                        pos: self.pos(&case.m_at),
                        kind: E::Block(self.block(body)),
                    },
                }),
            ),
        };
        Expr {
            tree: Some(Rc::new(facts::Tree(e.clone()))),
            pos: self.pos(&e.m_at),
            kind,
        }
    }

    fn optional_expr(&self, value: &sM3_ast_OptionalExpr) -> Option<Expr> {
        match value {
            sM3_ast_OptionalExpr::V0(_) => None,
            sM3_ast_OptionalExpr::V1(e) => Some(self.expr(e)),
        }
    }

    fn selector(&self, selector: &sM3_ast_Selector) -> Selector {
        match selector {
            sM3_ast_Selector::V2(p) => {
                Selector::Product(p.m_items.iter().map(|e| self.selector(e)).collect())
            }
            sM3_ast_Selector::V1(items)
                if items.len() == 1
                    && matches!(items[0].m_end, sM3_ast_OptionalExpr::V0(_))
                    && matches!(items[0].m_start.m_kind, sM3_ast_Expression::V1(_)) =>
            {
                let sM3_ast_Expression::V1(v) = &items[0].m_start.m_kind else {
                    unreachable!()
                };
                Selector::Capture(v.m_name.text().into())
            }
            sM3_ast_Selector::V0(b) => Selector::Variant(b.m_name.text().into(), self.ty(&b.m_ty)),
            sM3_ast_Selector::V1(items) if items.is_empty() => Selector::Else,
            sM3_ast_Selector::V1(items) => Selector::Values(
                items
                    .iter()
                    .map(|p| Pattern {
                        start: self.expr(&p.m_start),
                        end: self.optional_expr(&p.m_end),
                        inclusive: p.m_inclusive,
                    })
                    .collect(),
            ),
        }
    }
    fn cases<T>(
        &self,
        cases: &[sM3_ast_Case],
        action: impl Fn(&sM3_ast_Case) -> T,
    ) -> Vec<Case<T>> {
        cases
            .iter()
            .map(|case| Case {
                pos: self.pos(&case.m_at),
                selector: self.selector(&case.m_selector),
                action: action(case),
            })
            .collect()
    }

    fn block(&self, body: &[sM3_ast_Stmt]) -> Block {
        use sM3_ast_Statement::*;
        use Statement as S;
        body.iter()
            .map(|s| {
                let kind = match &s.m_kind {
                    V0(t) => S::ReturnError(self.expr(&t.m_value)),
                    V15(b) => S::Bind(true, b.m_name.text().into(), None, self.expr(&b.m_value)),
                    V14(b) if b.m_names.len() == 1 => S::Bind(
                        false,
                        b.m_names[0].text().into(),
                        None,
                        self.expr(&b.m_value),
                    ),
                    V14(b) => S::Unpack(
                        b.m_names.iter().map(|s| s.text().into()).collect(),
                        self.expr(&b.m_value),
                    ),
                    V1(b) => S::Bind(
                        b.m_mutable,
                        b.m_name.text().into(),
                        Some(self.refined(
                            self.ty(&b.m_ty),
                            "<local>",
                            b.m_name.text(),
                            &b.m_conditions,
                            true,
                        )),
                        self.expr(&b.m_value),
                    ),
                    V2(a) => S::Assign(
                        self.expr(&a.m_target),
                        match a.m_op.text() {
                            "=" => Assignment::Set,
                            "+=" => Assignment::Add,
                            "-=" => Assignment::Subtract,
                            _ => unreachable!(),
                        },
                        self.expr(&a.m_value),
                    ),
                    V3(p) => S::Assign(
                        self.expr(&p.m_target),
                        Assignment::Push,
                        self.expr(&p.m_item),
                    ),
                    V4(c) => S::Call(self.expr(&c.m_value)),
                    V5(i) => S::If(
                        self.expr(&i.m_condition),
                        self.block(&i.m_yes),
                        self.block(&i.m_no),
                    ),
                    V6(w) => S::While(
                        self.expr(&w.m_condition),
                        self.block(&w.m_body),
                        facts::Statements(w.m_body.clone()),
                    ),
                    V7(f) => S::For(
                        f.m_index.optional(),
                        f.m_name.text().into(),
                        self.expr(&f.m_value),
                        self.optional_expr(&f.m_end),
                        f.m_inclusive,
                        self.block(&f.m_body),
                        facts::Statements(f.m_body.clone()),
                    ),
                    V8(r) => S::Return(self.optional_expr(&r.m_value)),
                    V9(sM3_ast_Break {}) => S::Break,
                    V10(sM3_ast_Continue {}) => S::Continue,
                    V11(i) => S::IfLet(
                        self.expr(&i.m_value),
                        Arm {
                            pos: self.pos(&i.m_yes.m_at),
                            name: i.m_yes.m_name.text().into(),
                            ty: self.ty(&i.m_yes.m_ty),
                            body: self.block(&i.m_yes.m_body),
                        },
                        self.block(&i.m_no),
                    ),
                    V12(g) => S::Guard(
                        g.m_binding.m_name.text().into(),
                        self.refined(
                            self.ty(&g.m_binding.m_ty),
                            "<local>",
                            g.m_binding.m_name.text(),
                            &g.m_conditions,
                            true,
                        ),
                        self.expr(&g.m_value),
                        self.block(&g.m_failure),
                    ),
                    V13(c) => S::Select(
                        self.expr(&c.m_value),
                        self.cases(&c.m_cases, |case| match &case.m_action {
                            sM3_ast_Consequence::V1(body) => self.block(body),
                            sM3_ast_Consequence::V0(e) => vec![Stmt {
                                pos: self.pos(&e.m_at),
                                kind: S::Call(self.expr(e)),
                            }],
                        }),
                    ),
                };
                Stmt {
                    pos: self.pos(&s.m_at),
                    kind,
                }
            })
            .collect()
    }

    fn nominal(&self, n: &sM3_ast_Nominal) -> Nominal {
        Nominal {
            refinement: (!n.m_conditions.is_empty()).then(|| {
                self.refined(
                    self.ty(&n.m_variants[0]),
                    n.m_name.text(),
                    n.m_binder.text(),
                    &n.m_conditions,
                    false,
                )
            }),
            public: n.m_public,
            name: n.m_name.text().into(),
            generics: self.generics(&n.m_generics),
            variants: n
                .m_variants
                .iter()
                .map(|t| Variant {
                    ty: self.ty(t),
                    indirect: false,
                })
                .collect(),
        }
    }

    fn record(&self, r: &sM3_ast_Record) -> Record {
        Record {
            public: r.m_public,
            name: r.m_name.text().into(),
            generics: self.generics(&r.m_generics),
            resource: r.m_linear,
            cleanup: r.m_cleanup_fn.optional(),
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
            body: vec![],
        }
    }

    fn append(&self, program: &mut Program, unit: &sM3_ast_File, bodies: bool) {
        program
            .constants
            .extend(unit.m_constants.iter().map(|c| Constant {
                public: c.m_public,
                name: c.m_name.text().into(),
                kind: IntKind::parse(c.m_base.text()).unwrap(),
                value: integer(&c.m_value),
            }));
        program
            .nominal
            .extend(unit.m_nominal.iter().map(|n| self.nominal(n)));
        program
            .records
            .extend(unit.m_records.iter().map(|r| self.record(r)));
        program
            .functions
            .extend(unit.m_functions.iter().map(|f| Function {
                body: if bodies {
                    self.block(&f.m_body)
                } else {
                    vec![]
                },
                ..self.signature(f)
            }));
    }
}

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
    let source = Source(file.into(), Default::default());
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
            source.append(&mut out, &tree.m_file, false);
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
        // Generic expansion emits dependencies before their users.
        let mut refinements = Rc::new(std::collections::BTreeMap::new());
        for v in expanded.m_nominal.iter() {
            let n = Source(source(v.m_file).0.clone(), refinements.clone()).nominal(&v.m_item);
            if let Some(t) = &n.refinement {
                Rc::make_mut(&mut refinements).insert(n.name.clone(), t.clone());
            }
            out.nominal.push(n);
        }
        let source =
            |index: u64| Source(self.files[index as usize].0 .0.clone(), refinements.clone());
        for edge in checked.m_indirect.iter() {
            out.nominal[edge.m_nominal as usize].variants[edge.m_variant as usize].indirect = true;
        }
        for v in expanded.m_records.iter() {
            out.records.push(source(v.m_file).record(&v.m_item));
        }
        for cb in expanded.m_callbacks.iter() {
            let p = &cb.m_proto;
            out.callbacks.insert(
                cb.m_name.text().into(),
                source(p.m_file).prototype(&p.m_item),
            );
        }
        let contracts = contracts::prepare(
            &expanded,
            list(self.files.iter().map(|(s, _)| s.0.as_ref().into())),
        )?;
        let mut context = effects::Context(output.m_context, expanded, output.m_bodies, contracts);
        let mut plan = cache.map(|cache| {
            cache.plan(
                &context,
                tests,
                self.files.iter().map(|(src, _)| Str::from(src.0.as_ref())),
            )
        });
        for index in 0..context.1.m_functions.len() {
            let v = &context.1.m_functions[index];
            let src = source(v.m_file);
            let mut f = src.signature(&v.m_item);
            // Pure definitions are also proof templates for other functions.
            let hit = plan
                .as_mut()
                .is_some_and(|p| p.prepare(&context, &f, index));
            if f.pure || !hit {
                if let Some(p) = &mut plan {
                    let item = &mut Rc::make_mut(&mut context.1.m_functions)[index].m_item;
                    p.restore_body(&context.2[index], item)?;
                }
                f.body = src.block(&context.1.m_functions[index].m_item.m_body);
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
        source.append(program, &tree.m_file, true);
    }
    Ok(())
}

pub fn format(file: &str, text: &str, tests: bool) -> Result<String> {
    match f_format(Str::owned(text.as_bytes().to_vec()), tests) {
        out_format::Done(formatted) => Ok(formatted.text().to_owned()),
        out_format::errM6_parser_ParseError(e) => {
            Err(Source(file.into(), Default::default()).error(e))
        }
        out_format::errM3_fmt_ChangedTokens(_) => {
            Err(format!("{file}: formatting changed tokens").into())
        }
    }
}

#[cfg(test)]
#[path = "../../tests/grammar/mod.rs"]
mod grammar;

// Only values, operators and calls can appear in a predicate. Their types
// are resolved by the host expression checker in the declaration's scope.
pub(super) fn predicate(file: &Rc<str>, tree: &sM3_ast_Expr) -> Expr {
    Source(file.clone(), Default::default()).expr(tree)
}
