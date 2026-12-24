use super::*;
use crate::ast::*;

#[derive(Clone)]
struct Source(Rc<str>);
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
    pub(super) root: usize,
    pub adapters: Vec<std::path::PathBuf>,
}

impl Resolved {
    pub(super) fn files(&self) -> Rc<Vec<sM3_ast_File>> {
        list(self.files.iter().map(|(_, tree)| tree.m_file.clone()))
    }

    pub fn expand<'a>(
        &self,
        mut cache: Option<&'a mut cache::Cache>,
        tests: bool,
    ) -> Result<(effects::Context, Option<cache::Plan<'a>>)> {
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
        if let Some(p) = &mut plan {
            for index in 0..context.program.m_functions.len() {
                // Pure definitions are also proof templates for other functions.
                if !p.prepare(&context, index)
                    || context.program.m_functions[index].m_item.m_is_pure
                {
                    let item = &mut Rc::make_mut(&mut context.program.m_functions)[index].m_item;
                    p.restore_body(&context.bodies[index], item)?;
                }
            }
        }
        Ok((context, plan))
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
        if prefix.is_empty() {
            program.root = program.files.len();
        }
        program.files.extend(sources.into_iter().zip(resolved));
        self.0 = fM7_resolve_finish(scope);
        Ok(())
    }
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
