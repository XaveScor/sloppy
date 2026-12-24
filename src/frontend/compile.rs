//! Host driver for whole-function checks, cache reuse and native units.
use super::*;
use crate::ast::{Errors, Result};
use cache::{Cache, Plan, TestPlan};
use std::fmt::Write;
use std::path::{Path, PathBuf};

pub fn render(code: &str, paths: Option<(&Path, &Path)>) -> String {
    let mut parts = code.split('\0');
    let mut out = String::with_capacity(code.len());
    while let Some(text) = parts.next() {
        out.push_str(text);
        let Some(file) = parts.next() else { break };
        let suffix = parts.next().unwrap();
        let path = paths.and_then(|(base, shown)| {
            Path::new(file)
                .strip_prefix(base)
                .ok()
                .map(|p| shown.join(p))
        });
        let file = path.as_deref().unwrap_or(Path::new(file)).to_string_lossy();
        write!(out, "{:?}", format!("{file}{suffix}")).unwrap();
    }
    out
}

pub fn test_entry(code: &mut String, index: usize, call: &str, tests: Option<&TestPlan>) {
    code.push_str(call);
    if let Some(name) = tests.and_then(|t| t.marker(index)) {
        writeln!(
            code,
            "if let Ok(exe) = std::env::current_exe() {{
                    let _ = std::fs::File::create_new(exe.with_file_name({name:?}));
                }}"
        )
        .unwrap();
    }
    code.push_str("}\n");
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Backend {
    Llvm,
    Rust,
}

impl Backend {
    pub fn tag(self) -> &'static str {
        match self {
            Self::Llvm => "llvm",
            Self::Rust => "rust",
        }
    }
}

pub struct Generated {
    pub code: String,
    // LLVM selectors or Rust wrappers, indexed by the expanded test graph.
    pub entries: Vec<(usize, String)>,
}

// Host-owned translations are cached per backend and displayed path.
pub struct Module {
    unit: sM8_pipeline_Unit,
    rust: Option<Generated>,
    llvm: Option<(PathBuf, Generated)>,
}

impl Module {
    fn lower(
        &self,
        backend: Backend,
        suite: bool,
        library: bool,
        paths: Option<(&Path, &Path)>,
    ) -> Result<Generated> {
        let shown = list(self.unit.m_paths.iter().map(|file| {
            paths
                .and_then(|(base, shown)| {
                    let suffix = Path::new(file.text()).strip_prefix(base).ok()?;
                    Some(Str::from(shown.join(suffix).to_string_lossy().as_ref()))
                })
                .unwrap_or_else(|| file.clone())
        }));
        let (runtime, driver) = match backend {
            Backend::Llvm => (
                include_str!("../runtime.ll"),
                include_str!("../async_runtime.ll"),
            ),
            Backend::Rust => (
                include_str!("../runtime.rs"),
                include_str!("../async_runtime.rs"),
            ),
        };
        match fM8_pipeline_generate(
            self.unit.clone(),
            backend.tag().into(),
            suite,
            library,
            runtime.into(),
            driver.into(),
            shown,
        ) {
            outM8_pipeline_generate::Done(out) => Ok(Generated {
                code: out.m_code.text().to_owned(),
                entries: out
                    .m_entries
                    .iter()
                    .map(|e| (e.m_index as usize, e.m_name.text().to_owned()))
                    .collect(),
            }),
            outM8_pipeline_generate::errM4_llvm_Unsupported(e) => Err(e.m_message.text().into()),
        }
    }

    pub fn generate(
        &mut self,
        backend: Backend,
        suite: bool,
        paths: Option<(&Path, &Path)>,
    ) -> Result<&Generated> {
        match backend {
            Backend::Rust => {
                if self.rust.is_none() {
                    self.rust = Some(self.lower(backend, suite, false, None)?);
                }
                Ok(self.rust.as_ref().unwrap())
            }
            Backend::Llvm => {
                let shown = paths.map_or(Path::new(""), |(_, shown)| shown);
                if self.llvm.as_ref().is_none_or(|(last, _)| last != shown) {
                    self.llvm = Some((shown.to_owned(), self.lower(backend, suite, false, paths)?));
                }
                Ok(&self.llvm.as_ref().unwrap().1)
            }
        }
    }
}

pub fn local(
    program: &parser::Resolved,
    backend: Backend,
    suite: bool,
    cache: Option<Cache>,
) -> Result<(Generated, Option<TestPlan>)> {
    program
        .expand(None, suite)
        .and_then(|(context, _)| {
            let (_, module) = analyze_input(&context, None, true)?;
            let mut unit = module.unwrap().lower(backend, suite, false, None)?;
            if backend == Backend::Rust {
                unit.code = render(&unit.code, None);
            }
            Ok((unit, cache.map(|c| c.tests(&context, backend))))
        })
        .map_err(Errors::source_names)
}

#[cfg(test)]
pub fn rust_library(program: &parser::Resolved) -> Result<String> {
    let (context, _) = program.expand(None, false)?;
    let (_, module) = analyze_input(&context, None, true)?;
    Ok(render(
        &module
            .unwrap()
            .lower(Backend::Rust, false, true, None)?
            .code,
        None,
    ))
}

pub fn analyze(
    program: &parser::Resolved,
    cache: Option<&mut Cache>,
    tests: bool,
) -> Result<query::Checked> {
    let keep = cache.as_ref().is_some_and(|c| c.emit);
    program
        .expand(cache, tests)
        .and_then(|(context, plan)| {
            let (inferred, module) = analyze_input(&context, plan, keep)?;
            Ok(query::Checked::new(program, context, inferred, module))
        })
        .map_err(Errors::source_names)
}

type Inferred = Rc<Vec<Rc<Vec<sM5_query_Inferred>>>>;

fn analyze_input(
    context: &sM8_pipeline_Input,
    mut plan: Option<Plan<'_>>,
    keep: bool,
) -> Result<(Inferred, Option<Module>)> {
    let (prior, graph) = plan
        .as_mut()
        .map_or_else(|| (Rc::default(), "".into()), Plan::inputs);
    let analysis = match fM8_pipeline_analyze(context.clone(), prior, plan.is_some(), graph, keep) {
        outM8_pipeline_analyze::Done(a) => a,
        outM8_pipeline_analyze::errM9_predicate_Problem(e) => {
            return Err(contracts::problem("", e))
        }
    };
    if let Some(p) = plan {
        p.finish(&analysis);
    }
    if !analysis.m_errors.is_empty() {
        let errors = analysis
            .m_errors
            .iter()
            .map(|issue| {
                let def = &context.m_program.m_functions[issue.m_index as usize];
                let file = context.m_paths[def.m_file as usize].text();
                let mut error = contracts::problem(file, issue.m_problem.clone());
                for site in issue.m_related.iter() {
                    error = error.related(
                        site.m_label.clone().diagnostic_literal(),
                        &parser::position(file, &site.m_at),
                    );
                }
                error.in_function(def.m_item.m_name.text())
            })
            .collect();
        return Err(Errors::collect(errors));
    }
    Ok((
        analysis.m_inferred,
        keep.then(|| Module {
            unit: analysis.m_unit,
            rust: None,
            llvm: None,
        }),
    ))
}
