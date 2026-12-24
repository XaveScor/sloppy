use super::*;
use crate::ast::*;

#[derive(Clone)]
struct Source(Rc<str>);
pub(super) fn position(file: &str, at: &sM5_lexer_Cursor) -> Pos {
    Source(file.into()).pos(at)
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
}

// Keep the parsed trees in Sloppy until the loader has visited dependencies.
// A source and its adjacent suite share a scope but have distinct positions.
#[derive(Clone, Default)]
pub struct Unit {
    module: bool,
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
    let has_module = unit.module;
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
    unit.module |= matches!(tree.m_header, sM3_ast_Module::V1(_));
    unit.has_tests |= tree.m_functions.iter().any(|f| f.m_testing);
    unit.files.push((source, image));
    Ok(())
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

    pub(super) fn expand<'a>(
        &self,
        mut cache: Option<&'a mut cache::Cache>,
        tests: bool,
    ) -> Result<(sM8_pipeline_Input, Option<cache::Plan<'a>>)> {
        let source = |index: u64| &self.files[index as usize].0;
        let prior = cache
            .as_deref_mut()
            .map_or_else(|| "".into(), |c| c.expansion(tests));
        let output = match f_expand(
            list(self.files.iter().map(|(_, tree)| tree.clone())),
            cache.is_some(),
            prior,
            list(self.files.iter().map(|(s, _)| Str::from(s.0.as_ref()))),
        ) {
            out_expand::errM9_predicate_Problem(e) => return Err(contracts::problem("", e)),
            out_expand::Done(output) => output,
            out_expand::errM5_cache_Invalid(_) => return Err(cache.unwrap().malformed()),
            out_expand::errM8_generics_Failure(e) => return Err(source(e.m_file).error(e.m_error)),
        };
        if let Some(c) = cache.as_deref_mut() {
            c.expanded(tests, self.files.len(), &output);
        }
        let mut context = output.m_input;
        let mut plan = cache.map(|cache| {
            cache.plan(
                &context,
                tests,
                self.files.iter().map(|(src, _)| Str::from(src.0.as_ref())),
            )
        });
        if let Some(p) = &mut plan {
            p.prepare(&mut context)?;
        }
        Ok((context, plan))
    }
}

// The loader owns the graph and resolution order. The host only carries
// out requested filesystem operations and reads or writes cache slots.
pub fn load(
    root: Unit,
    path: &std::path::Path,
    mut cache: Option<&mut cache::Cache>,
    inputs: &mut crate::modules::Inputs,
) -> Result<Resolved> {
    use std::path::Path;
    let source = Str::path(path);
    let mut state = f_new_loader(
        source.clone(),
        inputs
            .standard
            .as_deref()
            .map_or_else(|| "".into(), Str::path),
        cache.is_some(),
    );
    let mut output = Resolved::default();
    let mut pending = Some((
        fM6_loader_root(source),
        path.canonicalize().unwrap_or_else(|_| path.to_owned()),
        root,
    ));
    let source = Source("".into());
    loop {
        if let Some((need, canonical, unit)) = pending.take() {
            let at = match fM6_loader_enter(
                &mut state,
                need,
                Str::path(&canonical),
                list(unit.files.iter().map(|(src, _)| Str::from(src.0.as_ref()))),
                list(unit.files.into_iter().map(|(_, tree)| tree)),
            ) {
                outM6_loader_enter::Done(v) => v,
                outM6_loader_enter::errM6_parser_ParseError(e) => return Err(source.error(e)),
            };
            if at.m_file.len() != 0 {
                if let Some(file) = inputs.adapter(source.pos(&at), canonical)? {
                    output.adapters.push(file);
                }
            }
        }
        let step = match fM6_loader_next(&mut state) {
            outM6_loader_next::Done(v) => v,
            outM6_loader_next::errM6_parser_ParseError(e) => return Err(source.error(e)),
        };
        match step {
            sM6_loader_Step::V0(need) => {
                let file = Path::new(need.m_source.os());
                let problem = |e| {
                    source.pos(&need.m_at).issue(
                        "E0601",
                        format!("cannot import '{}': {e}", need.m_name.text()),
                    )
                };
                let canonical = file.canonicalize().map_err(problem)?;
                if let outM6_loader_check_target::errM6_parser_ParseError(e) =
                    fM6_loader_check_target(state.clone(), need.clone(), Str::path(&canonical))
                {
                    return Err(source.error(e));
                }
                let text = inputs
                    .read(file, canonical.clone(), need.m_standard)
                    .map_err(problem)?;
                let mut dep = Unit::default();
                read_with_cache(
                    &mut dep,
                    &file.to_string_lossy(),
                    text,
                    false,
                    cache.as_deref_mut(),
                )?;
                pending = Some((need, canonical, dep));
            }
            sM6_loader_Step::V1(ready) => {
                let rewrite = |files: Vec<sM3_ast_File>| match fM6_loader_rewrite(
                    ready.clone(),
                    Rc::new(files),
                ) {
                    outM6_loader_rewrite::Done(v) => Ok(Rc::unwrap_or_clone(v)),
                    outM6_loader_rewrite::errM6_parser_ParseError(e) => Err(source.error(e)),
                };
                let resolved = if let Some(c) = cache.as_deref_mut() {
                    c.resolve(
                        ready.m_paths[0].text(),
                        ready.m_prefix.text(),
                        ready.m_key.bytes(),
                        ready.m_images.as_ref().clone(),
                        rewrite,
                    )?
                } else {
                    let files = ready
                        .m_images
                        .iter()
                        .map(|image| image.m_file.clone())
                        .collect();
                    rewrite(files)?.into_iter().map(fM5_trees_plain).collect()
                };
                if ready.m_prefix.len() == 0 {
                    output.root = output.files.len();
                }
                output.files.extend(
                    ready
                        .m_paths
                        .iter()
                        .map(|s| Source(s.text().into()))
                        .zip(resolved),
                );
            }
            sM6_loader_Step::V2(_) => return Ok(output),
        }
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
