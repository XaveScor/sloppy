//! File-backed host for the checked Sloppy session. Each session owns one
//! entry point (a source or a suite) and at most one current result.
use crate::ast::Result;
use crate::frontend::{cache::Cache, parser, query::Checked};
use crate::{check, modules, source_pair};
use std::path::{Path, PathBuf};

#[cfg(all(unix, not(sloppy_bootstrap)))]
mod project;
#[cfg(all(unix, not(sloppy_bootstrap)))]
pub use project::Project;

#[derive(Clone, Copy)]
pub enum Request<'a> {
    Check,
    Type {
        symbol: &'a str,
        locals: bool,
        json: bool,
    },
    Inspect,
    #[cfg(all(unix, not(sloppy_bootstrap)))]
    Translate {
        backend: check::Backend,
        tests: bool,
        shown: &'a Path,
    },
}

impl<'a> Request<'a> {
    pub fn parse(line: &'a str, json: bool) -> Result<Self> {
        let mut words = line.split_whitespace();
        match (words.next(), words.next(), words.next(), words.next()) {
            (Some("check"), None, None, None) => Ok(Self::Check),
            (Some("inspect"), None, None, None) => Ok(Self::Inspect),
            (Some("type"), Some(symbol), flag @ (None | Some("--locals")), None) => {
                Ok(Self::Type {
                    symbol,
                    locals: flag.is_some(),
                    json,
                })
            }
            _ => Err("expected check, type SYMBOL [--locals] or inspect".into()),
        }
    }
}

pub struct Session {
    path: PathBuf,
    tests: bool,
    cache: Option<Cache>,
    current: Option<(modules::Inputs, Result<Checked>)>,
    pub analyses: usize,
    pub hits: usize,
}

impl Session {
    pub fn stats(&self) -> String {
        format!("session: analyses {}, hits {}", self.analyses, self.hits)
    }

    pub fn line(&mut self, line: &str, json: bool) -> Result<String> {
        self.request(Request::parse(line, json)?)
    }

    pub fn new(path: &Path, cache: Option<Cache>) -> Result<Self> {
        let (_, suite) = source_pair(path)?;
        Ok(Self {
            path: path.to_owned(),
            tests: path == suite,
            cache,
            current: None,
            analyses: 0,
            hits: 0,
        })
    }

    pub fn request(&mut self, request: Request<'_>) -> Result<String> {
        self.request_in(request, None, &[])
    }

    fn request_in(
        &mut self,
        request: Request<'_>,
        root: Option<&Path>,
        peers: &[Session],
    ) -> Result<String> {
        let result = self.answer(request, root, peers);
        if self.cache.as_ref().is_some_and(|c| c.invalid) {
            // A deferred body can first be decoded by a later type query.
            self.current = None;
            self.cache = self
                .cache
                .as_ref()
                .filter(|c| c.emit)
                .map(|_| Cache::daemon(&self.path, false));
            return self.answer(request, root, peers);
        }
        result
    }

    fn answer(
        &mut self,
        request: Request<'_>,
        root: Option<&Path>,
        peers: &[Session],
    ) -> Result<String> {
        if self
            .current
            .as_ref()
            .is_some_and(|(inputs, _)| inputs.current())
        {
            self.hits += 1;
        } else {
            self.current = None;
            self.analyses += 1;
            let mut inputs = modules::Inputs::in_project(root);
            if let (Some(_), Some(cache)) = (root, &mut self.cache) {
                cache.borrow_from(peers.iter().filter_map(|p| p.cache.as_ref()));
            }
            // Loading can fail before the input set is known. Never remember
            // that failure, e.g. when an import is about to be created.
            let result = load(&self.path, self.tests, self.cache.as_mut(), &mut inputs)
                .map(|resolved| check::analyze(&resolved, self.cache.as_mut(), self.tests));
            if let Some(cache) = &mut self.cache {
                cache.finish(matches!(result, Ok(Ok(_))));
            }
            self.current = Some((inputs, result?));
        }
        let (_, result) = self.current.as_mut().unwrap();
        let checked = result.as_mut().map_err(|e| e.clone())?;
        match request {
            #[cfg(all(unix, not(sloppy_bootstrap)))]
            Request::Translate {
                backend,
                tests,
                shown,
            } => {
                if tests != self.tests {
                    return Err("wrong source for translation".into());
                }
                crate::daemon::unit::encode(checked, backend, tests, &self.path, shown)
            }
            Request::Check => Ok("[]".into()),
            Request::Inspect => Ok(checked.inspect()),
            Request::Type {
                symbol,
                locals,
                json,
            } => checked.type_query(symbol, locals, json, self.cache.as_mut()),
        }
    }
}

fn read(
    unit: &mut parser::Unit,
    path: &Path,
    tests: bool,
    cache: Option<&mut Cache>,
    inputs: &mut modules::Inputs,
) -> Result<()> {
    let source = path
        .canonicalize()
        .and_then(|resolved| inputs.read(path, resolved, false))
        .map_err(|e| crate::ast::Errors::input(path, e))?;
    parser::read_with_cache(unit, &path.to_string_lossy(), source, tests, cache)
}

fn load(
    path: &Path,
    tests: bool,
    mut cache: Option<&mut Cache>,
    inputs: &mut modules::Inputs,
) -> Result<parser::Resolved> {
    let (src, suite) = source_pair(path)?;
    let mut unit = parser::Unit::default();
    read(&mut unit, &src, false, cache.as_deref_mut(), inputs)?;
    if tests {
        // Resolve the unmodified unit separately so tests can't hide errors in the source.
        let resolved =
            modules::resolve_with_cache(unit.clone(), &src, cache.as_deref_mut(), inputs)?;
        check::analyze(&resolved, cache.as_deref_mut(), false)?;
        modules::check_suite(&src, &suite)?;
        read(&mut unit, &suite, true, cache.as_deref_mut(), inputs)?;
        if !unit.has_tests {
            return Err(crate::ast::Errors::input(&suite, "no test declarations"));
        }
    }
    modules::resolve_with_cache(unit, &src, cache, inputs)
}

// Local builds (including the bootstrap compiler) start from source.
pub fn program(path: &Path, tests: bool) -> Result<parser::Resolved> {
    load(path, tests, None, &mut modules::Inputs::new())
}
