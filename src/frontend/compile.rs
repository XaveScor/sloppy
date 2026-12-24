//! Host driver for whole-function checks, cache reuse and native units.
use super::*;
use crate::ast::{Errors, Result};
use cache::{Cache, Plan, TestPlan};
use effects::Effects;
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

// The daemon retains checked IR across queries. Lower only on demand and
// keep at most one translation per backend for the current revision.
pub struct Module {
    table: sM7_symbols_Table,
    functions: Rc<Vec<sM2_ir_Function>>,
    externals: Rc<Vec<Str>>,
    paths: Rc<Vec<Str>>,
    tests: Vec<(usize, usize)>,
    main: Option<bool>,
    has_async: bool,
    rust: Option<Generated>,
    llvm: Option<(PathBuf, Generated)>,
}

impl Module {
    fn rust(&self, executable: bool) -> Generated {
        let mut code = String::from("#![allow(warnings)]\n");
        code.push_str(include_str!("../runtime.rs"));
        if self.has_async {
            code.push_str(include_str!("../async_runtime.rs"));
        }
        code.push_str(fM4_rust_declarations(self.table.clone()).text());
        for name in self.externals.iter() {
            code.push_str(fM4_rust_foreign(self.table.clone(), name.clone()).text());
        }
        let mut entries = vec![];
        for &(index, pos) in &self.tests {
            let f = &self.functions[pos];
            code.push_str(
                fM4_rust_outcome(
                    f.m_name.clone(),
                    fM2_ir_primitive("void".into()),
                    f.m_failures.clone(),
                )
                .text(),
            );
            let call = fM4_rust_test_call(f.m_name.clone(), f.m_asynchronous, f.m_failures.clone());
            entries.push((index, call.text().to_owned()));
        }
        for f in self.functions.iter() {
            code.push_str(f_emit_function(f.clone()).text());
        }
        if executable {
            code.push_str(fM4_rust_executable(self.main.unwrap()).text());
        }
        Generated { code, entries }
    }

    fn llvm(&self, paths: Option<(&Path, &Path)>) -> Result<Generated> {
        let names = list(
            self.tests
                .iter()
                .map(|&(_, pos)| self.functions[pos].m_name.clone()),
        );
        let shown = list(self.paths.iter().map(|file| {
            paths
                .and_then(|(base, shown)| {
                    let suffix = Path::new(file.text()).strip_prefix(base).ok()?;
                    Some(Str::from(shown.join(suffix).to_string_lossy().as_ref()))
                })
                .unwrap_or_else(|| file.clone())
        }));
        let code = match f_emit_llvm(
            self.table.clone(),
            self.functions.clone(),
            self.externals.clone(),
            names.clone(),
            include_str!("../runtime.ll").into(),
            include_str!("../async_runtime.ll").into(),
            self.paths.clone(),
            shown,
        ) {
            out_emit_llvm::Done(module) => module.text().to_owned(),
            out_emit_llvm::errM4_llvm_Unsupported(e) => return Err(e.m_message.text().into()),
        };
        let entries = self
            .tests
            .iter()
            .zip(names.iter())
            .map(|(&(index, _), name)| (index, name.text().to_owned()))
            .collect();
        Ok(Generated { code, entries })
    }

    fn validate_entry(&self, suite: bool) -> Result<()> {
        if suite && self.tests.is_empty() {
            return Err("no tests found".into());
        }
        if !suite && self.main.is_none() {
            return Err("expected fn main() with an integer result".into());
        }
        Ok(())
    }

    pub fn generate(
        &mut self,
        backend: Backend,
        suite: bool,
        paths: Option<(&Path, &Path)>,
    ) -> Result<&Generated> {
        self.validate_entry(suite)?;
        match backend {
            Backend::Rust => {
                if self.rust.is_none() {
                    self.rust = Some(self.rust(!suite));
                }
                Ok(self.rust.as_ref().unwrap())
            }
            Backend::Llvm => {
                // Only the client directory can vary within a daemon entry.
                let shown = paths.map_or(Path::new(""), |(_, shown)| shown);
                if self.llvm.as_ref().is_none_or(|(last, _)| last != shown) {
                    self.llvm = Some((shown.to_owned(), self.llvm(paths)?));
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
            let (_, module) = check_instances(&context, None, true)?;
            let module = module.unwrap();
            module.validate_entry(suite)?;
            let plan = cache.map(|c| c.tests(&context, backend));
            let unit = match backend {
                Backend::Llvm => module.llvm(None)?,
                Backend::Rust => {
                    let mut unit = module.rust(!suite);
                    unit.code = render(&unit.code, None);
                    unit
                }
            };
            Ok((unit, plan))
        })
        .map_err(Errors::source_names)
}

#[cfg(test)]
pub fn rust_library(program: &parser::Resolved) -> Result<String> {
    let (context, _) = program.expand(None, false)?;
    let (_, module) = check_instances(&context, None, true)?;
    Ok(render(&module.unwrap().rust(false).code, None))
}

// Publish a queryable program only after every local and global check passes.
pub fn analyze(
    program: &parser::Resolved,
    cache: Option<&mut Cache>,
    tests: bool,
) -> Result<query::Checked> {
    let keep = cache.as_ref().is_some_and(|c| c.emit);
    program
        .expand(cache, tests)
        .and_then(|(context, plan)| {
            let (bindings, module) = check_instances(&context, plan, keep)?;
            Ok(query::Checked::new(program, context, bindings, module))
        })
        .map_err(Errors::source_names)
}

fn check_instances(
    context: &effects::Context,
    mut plan: Option<Plan<'_>>,
    keep: bool,
) -> Result<(Vec<query::Bindings>, Option<Module>)> {
    let table = match fM7_checker_declarations(
        context.contracts.clone(),
        context.graph.clone(),
        context.program.clone(),
        context.indirect.clone(),
        context.paths.clone(),
    ) {
        outM7_checker_declarations::Done(table) => table,
        outM7_checker_declarations::errM9_predicate_Problem(e) => {
            return Err(contracts::problem("", e))
        }
    };
    let declarations = &context.program.m_functions;
    let mut bindings = vec![query::Bindings::default(); declarations.len()];
    let mut errors = vec![];
    let mut valid = vec![];
    let mut flow = vec![];
    for (index, def) in declarations.iter().enumerate() {
        let f = &def.m_item;
        if f.m_external {
            continue;
        }
        if let Some((effects, inferred)) = plan.as_mut().and_then(|p| p.reuse(index)) {
            bindings[index] = inferred;
            valid.push(effects);
            continue;
        }
        let mut effects = Effects::new(context, index);
        let file = &context.paths[def.m_file as usize];
        let checked = match f_check_function(
            table.clone(),
            context.contracts.clone(),
            effects.flow.clone(),
            file.clone(),
            f.clone(),
        ) {
            out_check_function::Done(checked) => checked,
            out_check_function::errM9_predicate_Problem(e) => {
                errors.push(contracts::problem(file.text(), e).in_function(f.m_name.text()));
                continue;
            }
        };
        effects.flow = checked.m_routes;
        effects.unpacked = checked.m_unpacked;
        effects.exits = checked.m_exits;
        bindings[index] = query::Bindings {
            inferred: checked.m_inferred,
            body: (keep && !fM8_generics_symbolic(f.m_name.clone())).then_some(checked.m_function),
        };
        flow.push(valid.len());
        valid.push(effects);
    }
    if errors.is_empty() {
        errors.extend(effects::validate(context, &valid, plan.as_mut()));
    }
    for index in flow {
        let effects = &valid[index];
        let f = &declarations[effects.index].m_item;
        errors.extend(
            flow::check(context, effects)
                .into_iter()
                .map(|e| e.in_function(f.m_name.text())),
        );
        if let Some(p) = &mut plan {
            p.record(effects, &bindings[effects.index]);
        }
    }
    if !errors.is_empty() {
        return Err(Errors::collect(errors));
    }
    if let Some(plan) = plan {
        plan.publish();
    }
    let module = keep.then(|| {
        let mut functions = vec![];
        let mut tests = vec![];
        for (index, (f, b)) in declarations.iter().zip(&mut bindings).enumerate() {
            if let Some(body) = b.body.take() {
                if f.m_item.m_testing {
                    tests.push((index, functions.len()));
                }
                functions.push(body);
            }
        }
        Module {
            table,
            functions: Rc::new(functions),
            paths: context.paths.clone(),
            externals: list(
                declarations
                    .iter()
                    .filter(|d| d.m_item.m_external)
                    .map(|d| d.m_item.m_name.clone()),
            ),
            tests,
            main: declarations
                .iter()
                .find(|d| !d.m_item.m_testing && d.m_item.m_name.bytes() == b"main")
                .map(|d| d.m_item.m_asynchronous),
            has_async: declarations.iter().any(|d| d.m_item.m_asynchronous),
            rust: None,
            llvm: None,
        }
    });
    Ok((bindings, module))
}
