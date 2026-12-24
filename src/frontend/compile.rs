//! Host driver for whole-function checks, cache reuse and native units.
use super::*;
use crate::ast::{Errors, Function, Program, Result};
use cache::{Cache, Plan, TestPlan};
use effects::Effects;
use std::fmt::Write;
use std::path::Path;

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
    if tests.is_some_and(|t| t.cached(index)) {
        return;
    }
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

fn entry(program: &Program) -> Option<&Function> {
    program
        .functions
        .iter()
        .find(|f| !f.test && f.name == "main")
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Rust,
    Llvm,
}

// Daemon translations are Rust fragments. LLVM needs the checked bodies
// together, including the callee graph and the module's type declarations.
pub fn llvm(program: &crate::parser::Resolved, suite: bool) -> Result<String> {
    program
        .expand(None, suite)
        .and_then(|(expanded, context, _)| {
            if suite && !expanded.functions.iter().any(|f| f.test) {
                return Err("no tests found".into());
            }
            check_instances(&expanded, &context, Backend::Llvm, None, None)
        })
        .map_err(Errors::source_names)
}

pub fn compile(program: &crate::parser::Resolved, executable: bool) -> Result<String> {
    program
        .expand(None, false)
        .and_then(|(expanded, context, _)| {
            let mut code = check_instances(&expanded, &context, Backend::Rust, None, None)?;
            if executable {
                let main = entry(&expanded).ok_or("expected fn main() with an integer result")?;
                code.push_str(fM4_rust_executable(main.asynchronous).text());
            }
            Ok(render(&code, None))
        })
        .map_err(Errors::source_names)
}

pub fn compile_tests(
    program: &crate::parser::Resolved,
    cache: Option<Cache>,
) -> Result<(String, Option<TestPlan>)> {
    program
        .expand(None, true)
        .and_then(|(expanded, context, _)| {
            let tests = cache.map(|c| c.tests(&context));
            let code = check_instances(&expanded, &context, Backend::Rust, tests.as_ref(), None)?;
            Ok((render(&code, None), tests))
        })
        .map_err(Errors::source_names)
}

// Only in-memory daemon summaries can supply code. Disk proofs never do.
struct Analysis<'a> {
    plan: Option<Plan<'a>>,
    emit: bool,
    entries: Vec<(usize, String)>,
    bindings: Vec<query::Bindings>,
}

// Publish a queryable program only after every local and global check passes.
pub fn analyze(
    program: &crate::parser::Resolved,
    cache: Option<&mut Cache>,
    tests: bool,
) -> Result<query::Checked> {
    let emit = cache.as_ref().is_some_and(|c| c.emit);
    program
        .expand(cache, tests)
        .and_then(|(expanded, context, plan)| {
            let mut analysis = Analysis {
                plan,
                emit,
                entries: vec![],
                bindings: vec![query::Bindings::default(); expanded.functions.len()],
            };
            let mut code = check_instances(
                &expanded,
                &context,
                Backend::Rust,
                None,
                Some(&mut analysis),
            )?;
            let main = entry(&expanded);
            if let Some(f) = main.filter(|_| emit && !tests) {
                code.push_str(fM4_rust_executable(f.asynchronous).text());
            }
            if let Some(plan) = analysis.plan {
                plan.publish();
            }
            Ok(query::Checked::new(
                program,
                context,
                main.is_some(),
                analysis.bindings,
                code,
                analysis.entries,
            ))
        })
        .map_err(Errors::source_names)
}

fn check_instances(
    program: &Program,
    context: &effects::Context,
    backend: Backend,
    tests: Option<&TestPlan>,
    mut analysis: Option<&mut Analysis<'_>>,
) -> Result<String> {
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
    let emit = backend == Backend::Rust && analysis.as_ref().is_none_or(|a| a.emit);
    let mut functions = Vec::new();
    let mut externals = Vec::new();
    let mut code = String::new();
    if emit {
        code.push_str("#![allow(warnings)]\n");
        code.push_str(include_str!("../runtime.rs"));
        if program.functions.iter().any(|f| f.asynchronous) {
            code.push_str(include_str!("../async_runtime.rs"));
        }
        code.push_str(fM4_rust_declarations(table.clone()).text());
    }
    let mut errors = vec![];
    let mut valid = vec![];
    let mut flow = vec![];
    for (index, f) in program.functions.iter().enumerate() {
        if f.external {
            if backend == Backend::Llvm {
                externals.push(f.name.as_str().into());
            } else if emit {
                code.push_str(fM4_rust_foreign(table.clone(), f.name.as_str().into()).text());
            }
            continue;
        }
        if emit && f.test {
            let item = &context.program.m_functions[index].m_item;
            let failures = fM7_symbols_errors(item.m_failures.clone());
            code.push_str(
                fM4_rust_outcome(
                    item.m_name.clone(),
                    fM2_ir_primitive("void".into()),
                    failures.clone(),
                )
                .text(),
            );
            let call = fM4_rust_test_call(item.m_name.clone(), f.asynchronous, failures)
                .text()
                .to_owned();
            if let Some(a) = &mut analysis {
                a.entries.push((index, call));
            } else {
                test_entry(&mut code, index, &call, tests);
            }
        }
        if let Some(a) = &mut analysis {
            if let Some((effects, inferred)) = a.plan.as_mut().and_then(|p| p.reuse(index)) {
                if emit {
                    code.push_str(&inferred.code);
                }
                a.bindings[index] = inferred;
                valid.push((f, effects));
                continue;
            }
        }
        let mut effects = Effects::new(context, f, index);
        let checked = match f_check_function(
            table.clone(),
            context.contracts.clone(),
            effects.flow.clone(),
            f.pos.file.as_ref().into(),
            context.program.m_functions[index].m_item.clone(),
        ) {
            out_check_function::Done(checked) => checked,
            out_check_function::errM9_predicate_Problem(e) => {
                errors.push(contracts::problem(&f.pos.file, e).in_function(&f.name));
                continue;
            }
        };
        effects.flow = checked.m_routes;
        effects.unpacked = checked.m_unpacked;
        effects.exits = checked.m_exits;
        let mut bindings = query::Bindings {
            inferred: checked.m_inferred,
            code: String::new(),
        };
        if backend == Backend::Llvm && !symbolic(&f.name) {
            functions.push(checked.m_function);
        } else if emit && !symbolic(&f.name) {
            bindings.code = f_emit_function(checked.m_function).text().to_owned();
            code.push_str(&bindings.code);
        }
        if let Some(a) = &mut analysis {
            a.bindings[index] = bindings;
        }
        flow.push(valid.len());
        valid.push((f, effects));
    }
    if errors.is_empty() {
        let plan = analysis.as_mut().and_then(|a| a.plan.as_mut());
        errors.extend(effects::validate(context, &valid, plan));
    }
    for index in flow {
        let (f, effects) = &valid[index];
        errors.extend(
            flow::check(context, f, effects)
                .into_iter()
                .map(|e| e.in_function(&f.name)),
        );
        if let Some(Analysis {
            plan: Some(p),
            bindings,
            ..
        }) = analysis.as_deref_mut()
        {
            p.record(effects, bindings);
        }
    }
    if !errors.is_empty() {
        return Err(Errors::collect(errors));
    }
    if backend == Backend::Llvm {
        let names: Vec<Str> = program
            .functions
            .iter()
            .filter(|f| f.test)
            .map(|f| f.name.as_str().into())
            .collect();
        if names.is_empty() {
            entry(program).ok_or("expected fn main() with an integer result")?;
        }
        return match f_emit_llvm(
            table,
            Rc::new(functions),
            Rc::new(externals),
            Rc::new(names),
            include_str!("../runtime.ll").into(),
            include_str!("../async_runtime.ll").into(),
        ) {
            out_emit_llvm::Done(module) => Ok(module.text().to_owned()),
            out_emit_llvm::errM4_llvm_Unsupported(e) => Err(e.m_message.text().into()),
        };
    }
    Ok(code)
}
