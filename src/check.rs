mod constraints;
mod pattern;
pub(crate) mod product;
mod result;

use crate::ast::*;
use crate::frontend::{
    contracts,
    facts::{self, Facts},
};
use crate::integer::{Int, Interval};
use crate::types::{rust_id, Types};
use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::Path;

use Statement as S;

use crate::effects::{self, Effects};
use crate::frontend::cache::{Cache, Plan, TestPlan};
use crate::frontend::query;

// A body may serve clients in different directories. The path is the only
// relocatable part of a runtime diagnostic. Generated string literals escape
// NUL, and paths cannot contain it, so user data cannot introduce a site.
pub(crate) fn runtime_site(pos: &Pos, message: &str) -> String {
    let suffix = if message.is_empty() {
        String::new()
    } else {
        format!(": {message}")
    };
    format!("\0{}\0:{}:{}{suffix}\0", pos.file, pos.line, pos.column)
}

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

// A rendered expression at a statement boundary. Semantic decisions
// and runtime checks have already been recorded in the typed tree.
pub(crate) struct Value {
    pub code: String,
    pub ty: Type,
    pub range: Option<Interval>,
}

impl Value {
    fn bounds(&self) -> Interval {
        self.range.expect("integer value")
    }
}

#[derive(Clone)]
pub(crate) struct Local {
    pub name: String,
    pub ty: Type,
    pub mutable: bool,
}

pub(crate) type Env = Vec<Local>;

fn define(env: &mut Env, pos: &Pos, name: &str, ty: Type, mutable: bool) -> Result<()> {
    if env.iter().any(|v| v.name == name) {
        return Err(pos.error(format!("duplicate binding '{name}'")));
    }
    env.push(Local {
        name: name.into(),
        ty,
        mutable,
    });
    Ok(())
}

fn lookup<'a>(env: &'a Env, pos: &Pos, name: &str) -> Result<&'a Local> {
    env.iter()
        .find(|v| v.name == name)
        .ok_or_else(|| pos.error(format!("unknown variable '{name}'")))
}

pub(crate) struct Place {
    pub setup: String,
    pub target: String,
    pub ty: Type,
}

fn arm_binding(arm: &Arm) -> String {
    if arm.name == "_" {
        "_".into()
    } else {
        format!("v_{}", arm.name)
    }
}

pub(crate) struct Checker<'a> {
    pub(crate) emit: bool,
    pub(crate) types: &'a Types,
    pub(crate) f: &'a Function,
    pub(crate) effects: Effects,
    pub(crate) in_attempt: bool,
    pub(crate) in_group: bool,
    pub(crate) checking_constraint: bool,
    pub(crate) depth: usize,
    pub(crate) facts: Facts,
    pub(crate) bindings: Option<&'a mut query::Bindings>,
}

impl Checker<'_> {
    fn validate_local(&self, pos: &Pos, ty: &Type, mutable: bool) -> Result<()> {
        self.types.validate_local_type(pos, ty)?;
        if mutable && self.types.resource(ty) {
            return Err(pos.issue("E0705", "linear bindings require let"));
        }
        Ok(())
    }

    fn assign(&mut self, env: &Env, lhs: &Expr, rhs: &Expr, op: Assignment) -> Result<String> {
        let push = op == Assignment::Push;
        let pos = &lhs.pos;
        let Place {
            setup,
            target,
            mut ty,
        } = self.destination(env, lhs)?;
        // We evaluate the subscripts first, but only perform the write
        // after the RHS has run. It must not invalidate the checked place.
        if !facts::local(lhs) && facts::changes(rhs, lhs) {
            return Err(pos.issue("E0103", "assignment may invalidate the indexed destination"));
        }
        let root = facts::root(lhs);
        let name = root.as_str();
        let whole = lhs.is_variable();
        if push {
            let Type::List(item) = ty else {
                return Err(pos.error("push requires a mutable list"));
            };
            ty = *item;
        }
        let compound = matches!(op, Assignment::Add | Assignment::Subtract);
        // Indexed destinations must still be bounds-checked before the RHS.
        // If the RHS can overwrite the destination, keep the original snapshot.
        let append =
            op == Assignment::Add && ty.string() && facts::local(lhs) && !facts::changes(rhs, lhs);
        let v = if compound && !append {
            self.update(
                env,
                lhs,
                if op == Assignment::Add { "+" } else { "-" },
                rhs,
                &ty,
            )?
        } else {
            self.typed(env, rhs, &ty)?
        };
        if push {
            self.facts.append(lhs);
        } else {
            self.facts.write(lhs);
        }
        self.facts.declare(name, &lookup(env, pos, name)?.ty);
        if !push {
            if let (Some(bounds), Some(path)) = (v.range, facts::path(lhs)) {
                self.facts.restrict(&path, bounds);
            }
        }
        if whole && !push {
            self.assume_binding(&ty, name, pos)?;
        }
        if whole && op == Assignment::Set {
            self.facts.rebind(name, &ty, rhs);
        }
        let update = if append {
            format!("Str::append({target}, val);")
        } else if push && ty == Type::BYTE {
            format!("Str::push({target}, val);")
        } else if push {
            format!("Rc::make_mut({target}).push(val);")
        } else {
            format!("*({target}) = val;")
        };
        let read = if compound && !append {
            format!("let old = (*({target})).clone();")
        } else {
            String::new()
        };
        Ok(format!(
            "{{ {setup} {read} let val: {} = {}; {update} }}",
            ty.rust(),
            v.code
        ))
    }

    fn condition(&mut self, env: &Env, e: &Expr) -> Result<String> {
        let value = self.typed(env, e, &Type::Bool)?;
        if self.facts.truth(e) == Some(false) {
            return Err(e.pos.issue("E0402", "condition is always false"));
        }
        Ok(value.code)
    }

    fn inferred(&mut self, name: &str, ty: &Type) {
        if let Some(bindings) = &mut self.bindings {
            bindings.record(name, ty, self.types.resource(ty));
        }
    }

    pub(crate) fn bind_pattern(
        &mut self,
        env: &mut Env,
        pos: &Pos,
        name: &str,
        ty: &Type,
    ) -> Result<()> {
        if name != "_" {
            define(env, pos, name, ty.clone(), false)?;
            self.inferred(name, ty);
            self.facts.declare(name, ty);
            self.assume_binding(ty, name, pos)?;
        }
        Ok(())
    }

    fn arm(
        &mut self,
        env: &mut Env,
        arm: &Arm,
        depth: usize,
        after: &mut Option<Facts>,
    ) -> Result<(String, bool)> {
        self.bind_pattern(env, &arm.pos, &arm.name, &arm.ty)?;
        let (body, continues) = self.block(env, &arm.body, depth)?;
        if arm.name != "_" {
            env.pop();
            self.facts.forget(&arm.name);
        }
        if continues {
            self.join_facts(after);
        }
        Ok((body, continues))
    }

    fn join_facts(&self, after: &mut Option<Facts>) {
        if let Some(join) = after {
            join.intersect(&self.facts);
        } else {
            *after = Some(self.facts.clone());
        }
    }

    pub(crate) fn block(
        &mut self,
        env: &mut Env,
        block: &Block,
        depth: usize,
    ) -> Result<(String, bool)> {
        let previous = std::mem::replace(&mut self.depth, depth);
        let size = env.len();
        let mut code = String::from("{\n");
        let mut falls = true;
        for stmt in block {
            let pos = &stmt.pos;
            if self.in_group
                && matches!(
                    stmt.kind,
                    S::Return(_) | S::ReturnError(_) | S::Break | S::Continue
                )
            {
                return Err(pos.issue(
                    "E0202",
                    "cannot exit during grouped try argument evaluation",
                ));
            }
            if !falls {
                return Err(pos.issue("E0402", "unreachable statement"));
            }
            match &stmt.kind {
                S::Unpack(names, expr) => code.push_str(&self.unpack(env, pos, names, expr)?),
                S::Bind(mutable, name, annotation, init) => {
                    let value = if let Some(ty) = annotation {
                        self.validate_local(pos, ty, *mutable)?;
                        self.validate_refinement(env, ty)?;
                        self.typed(env, init, ty)?
                    } else {
                        let inferred = self.inferred_value(env, init)?;
                        self.validate_local(pos, &inferred.ty, *mutable)?;
                        self.inferred(name, &inferred.ty);
                        self.effects
                            .routes
                            .unpacked
                            .insert(pos.clone(), vec![inferred.ty.clone()]);
                        inferred
                    };
                    let ty = &value.ty;
                    define(env, pos, name, ty.clone(), *mutable)?;
                    self.facts.bind(name, ty, init);
                    self.assume_binding(ty, name, pos)?;
                    self.types.contracts.after(
                        &mut self.facts,
                        init,
                        std::slice::from_ref(name),
                    )?;
                    if let Some(bounds) = value.range {
                        self.facts.restrict(name, bounds);
                    }
                    let qualifier = if *mutable || self.types.resource(ty) {
                        "mut "
                    } else {
                        ""
                    };
                    writeln!(
                        code,
                        "let {qualifier}v_{name}: {} = {};",
                        ty.rust(),
                        value.code
                    )
                    .unwrap();
                }
                S::Assign(lhs, op, rhs) => {
                    writeln!(code, "{}", self.assign(env, lhs, rhs, *op)?).unwrap()
                }
                S::Call(expr) => {
                    let call = self.discard(env, expr)?;
                    falls = !expr.calls("panic");
                    writeln!(code, "{call};").unwrap();
                }
                S::ReturnError(e) => {
                    let v = self.expr(env, e)?;
                    let jump = self
                        .effects
                        .return_error(self.types, self.f, pos, &v.ty, &v.code)?;
                    writeln!(code, "{jump};").unwrap();
                    falls = false;
                }
                S::Select(subject, cases) => {
                    let (body, continues) = self.select(env, pos, subject, cases, depth)?;
                    code.push_str(&body);
                    falls = continues;
                }
                S::Guard(name, ty @ Type::Refined(_), expr, failure) => {
                    self.validate_refinement(env, ty)?;
                    let v = self.guarded_value(env, pos, expr, ty)?;
                    let success = self.facts.clone();
                    let (body, continues) = self.block(env, failure, depth)?;
                    if continues {
                        return Err(pos.issue("E0402", "let else must exit the current block"));
                    }
                    self.facts = success;
                    define(env, pos, name, ty.clone(), false)?;
                    let init = if v.ty.base() != ty.base() {
                        format!(
                            "match {}::try_from({}) {{ Ok(n)=>n, Err(_)=>{body} }}",
                            ty.rust(),
                            v.code
                        )
                    } else {
                        v.code
                    };
                    writeln!(code, "let v_{name}: {} = {init};", ty.rust()).unwrap();
                    let mut scope = env.clone();
                    scope.last_mut().unwrap().ty = ty.storage().clone();
                    let actual = contracts::variable(pos, name);
                    for check in self.types.contracts.guards(ty, &actual)? {
                        let test = self.typed(&scope, &check.original, &Type::Bool)?;
                        writeln!(code, "if !({}) {body}", test.code).unwrap();
                        check.accept(&mut self.facts)?;
                    }
                }
                S::Guard(name, ty, expr, failure) => {
                    let value = self.expr(env, expr)?;
                    let (pattern, payload) = self.checked_pattern(pos, &value.ty, ty)?;
                    let success = self.facts.clone();
                    let (body, continues) = self.block(env, failure, depth)?;
                    if continues {
                        return Err(pos.issue("E0402", "let else must exit the current block"));
                    }
                    self.facts = success;
                    self.bind_pattern(env, pos, name, ty)?;
                    writeln!(
                        code,
                        "let v_{name} = match {} {{ {pattern} => {payload}, _ => {body} }};",
                        value.code
                    )
                    .unwrap();
                }
                S::IfLet(expr, arm, other) => {
                    let value = self.expr(env, expr)?;
                    let (pattern, payload) = self.checked_pattern(&arm.pos, &value.ty, &arm.ty)?;
                    let initial = self.facts.clone();
                    let mut after = None;
                    let (yes, _) = self.arm(env, arm, depth, &mut after)?;
                    self.facts = initial;
                    let (no, continues) = self.block(env, other, depth)?;
                    if continues {
                        self.join_facts(&mut after);
                    }
                    falls = after.is_some();
                    self.facts = after.unwrap_or_default();
                    writeln!(
                        code,
                        "match {} {{ {pattern} => {{ let {} = {payload}; {yes} }}, _ => {no} }}",
                        value.code,
                        arm_binding(arm)
                    )
                    .unwrap();
                }
                S::Return(expr) => {
                    match expr {
                        None if self.f.result == Type::Void => {
                            writeln!(code, "return {};", self.success("()")).unwrap();
                        }
                        Some(e) if self.f.result != Type::Void => {
                            let v = if self.f.name == "main" {
                                self.exit_value(env, pos, e)?
                            } else {
                                self.typed(env, e, &self.f.result)?
                            };
                            self.types
                                .contracts
                                .returned(&self.facts, self.f, e, v.range)?;
                            writeln!(
                                code,
                                "{{ let v_result: {} = {}; return {}; }}",
                                v.ty.rust(),
                                v.code,
                                self.success("v_result")
                            )
                            .unwrap();
                        }
                        _ => {
                            return Err(pos.error(format!("expected return type {}", self.f.result)))
                        }
                    }
                    falls = false;
                }
                S::If(cond, yes, no) => {
                    let condition = self.condition(env, cond)?;
                    let initial = self.facts.clone();
                    self.assume_condition(cond, true)?;
                    let (yes, yes_falls) = self.block(env, yes, depth)?;
                    let yes_facts = std::mem::replace(&mut self.facts, initial);
                    self.assume_condition(cond, false)?;
                    let (no, no_falls) = self.block(env, no, depth)?;
                    if yes_falls && no_falls {
                        self.facts.intersect(&yes_facts);
                    } else if yes_falls {
                        self.facts = yes_facts;
                    }
                    falls = yes_falls || no_falls;
                    writeln!(code, "if ({condition}) {yes} else {no}").unwrap();
                }
                S::While(cond, body, tree) => {
                    // A call on the left of && or || can change a later test
                    // even on the very first evaluation of the condition.
                    self.facts.forget_borrows(cond);
                    if self.facts.truth(cond) == Some(false) {
                        return Err(cond
                            .pos
                            .issue("E0402", "condition is always false on loop entry"));
                    }
                    let exits = self.facts.forget_writes(tree);
                    let condition = self.condition(env, cond)?;
                    let after = self.facts.clone();
                    self.assume_condition(cond, true)?;
                    let (body_code, _) = self.block(env, body, depth + 1)?;
                    self.facts = after;
                    if !exits {
                        self.assume_condition(cond, false)?;
                    }
                    writeln!(
                        code,
                        "'lp{next}: while ({condition}) {body_code}",
                        next = depth + 1
                    )
                    .unwrap();
                }
                S::For(index, item, start, end, inclusive, body, tree) => {
                    let outer = env.len();
                    self.facts.forget_borrows(start);
                    if let Some(end) = end {
                        self.facts.forget_borrows(end);
                    }
                    let mut inner = self.facts.clone();
                    let header = if let Some(end) = end {
                        if index.is_some() {
                            return Err(pos.error("range loops take exactly one binding"));
                        }
                        let (a, b) = if matches!(end.literal(), Some(Literal::Int(_)))
                            && !matches!(start.literal(), Some(Literal::Int(_)))
                        {
                            let a = self.integer_value(env, start)?;
                            let b = self.typed(env, end, &a.ty.base())?;
                            (a, b)
                        } else {
                            let b = self.integer_value(env, end)?;
                            let a = self.typed(env, start, &b.ty.base())?;
                            (a, b)
                        };
                        define(env, pos, item, b.ty.base(), false)?;
                        self.inferred(item, &b.ty.base());
                        inner.declare(item, &b.ty.base());
                        inner.loop_range(
                            item,
                            start,
                            end,
                            *inclusive,
                            a.bounds().lo,
                            b.bounds().hi,
                        );
                        format!(
                            "v_{item} in ({}){}({})",
                            a.code,
                            if *inclusive { "..=" } else { ".." },
                            b.code
                        )
                    } else {
                        let list = self.expr(env, start)?;
                        let (ty, iter) = match list.ty {
                            ref t if t.string() => (
                                Type::BYTE,
                                format!("({}).bytes().iter().copied()", list.code),
                            ),
                            Type::List(t) => (*t, format!("({}).iter().cloned()", list.code)),
                            _ => return Err(pos.error("for requires a list, bytes, str or range")),
                        };
                        self.inferred(item, &ty);
                        inner.declare(item, &ty);
                        define(env, pos, item, ty, false)?;
                        if let Some(i) = index {
                            define(env, pos, i, Type::UINT64, false)?;
                            self.inferred(i, &Type::UINT64);
                            inner.declare(i, &Type::UINT64);
                            inner.loop_index(i, start);
                            format!("(v_{i}, v_{item}) in (0u64..).zip({iter})")
                        } else {
                            format!("v_{item} in {iter}")
                        }
                    };
                    inner.forget_writes(tree);
                    self.facts.forget_writes(tree);
                    let after = std::mem::replace(&mut self.facts, inner);
                    let (body, _) = self.block(env, body, depth + 1)?;
                    env.truncate(outer);
                    self.facts = after;
                    writeln!(code, "'lp{next}: for {header} {body}", next = depth + 1).unwrap();
                }
                S::Break | S::Continue => {
                    if depth == 0 {
                        return Err(pos.error("break or continue outside a loop"));
                    }
                    if matches!(stmt.kind, S::Break) {
                        writeln!(code, "break 'lp{depth};").unwrap();
                    } else {
                        writeln!(code, "continue 'lp{depth};").unwrap();
                    }
                    falls = false;
                }
            }
        }
        for local in env.drain(size..) {
            self.facts.forget(&local.name);
        }
        code.push_str("}\n");
        self.depth = previous;
        Ok((code, falls))
    }

    fn success(&self, value: &str) -> String {
        if self.f.failures.is_empty() {
            value.into()
        } else {
            format!("{}::Done({value})", rust_id("out", &self.f.name))
        }
    }

    fn function(&mut self) -> Result<String> {
        let f = self.f;
        let mut env = vec![];
        let mut code = String::new();
        if f.asynchronous {
            code.push_str("async ");
        }
        write!(code, "fn {}(", rust_id("f", &f.name)).unwrap();
        if f.asynchronous {
            code.push_str("events: &Events,");
        }
        for p in &f.params {
            let mutable = matches!(&p.ty, Type::Borrow(t) if self.types.aggregate(t));
            define(&mut env, &p.pos, &p.name, p.ty.clone(), mutable)?;
            self.facts.declare(&p.name, &p.ty);
            if self.types.resource(&p.ty) {
                code.push_str("mut ");
            }
            write!(code, "v_{}: {},", p.name, p.ty.rust()).unwrap();
        }
        let output = if f.failures.is_empty() {
            f.result.rust()
        } else {
            rust_id("out", &f.name)
        };
        writeln!(code, ") -> {output} {{").unwrap();
        for p in &f.params {
            self.assume_binding(&p.ty, &p.name, &p.pos)?;
        }
        self.strict_signature(&env)?;
        let (body, falls) = self.block(&mut env, &f.body, 0)?;
        if falls && f.result != Type::Void {
            return Err(f.pos.error(format!("'{}' can end without return", f.name)));
        }
        code.push_str(&body);
        if falls {
            code.push_str(&self.success("()"));
        }
        code.push_str("}\n");
        Ok(code)
    }
}

fn entry_call(name: &str, asynchronous: bool) -> String {
    let function = rust_id("f", name);
    if asynchronous {
        format!("drive({function})")
    } else {
        format!("{function}()")
    }
}

// Generate the call independently of each client's successful test markers.
fn test_call(f: &Function) -> String {
    let mut code = String::new();
    writeln!(code, "#[test]\nfn test_{}() {{", f.name).unwrap();
    let entry = entry_call(&f.name, f.asynchronous);
    if !f.failures.is_empty() {
        let out = rust_id("out", &f.name);
        writeln!(code, "match {entry} {{ {out}::Done(()) => (),").unwrap();
        for (_, ty) in &f.failures {
            writeln!(
                code,
                "{out}::{}(_) => panic!(\"uncaught {ty}\"),",
                rust_id("err", &ty.to_string())
            )
            .unwrap();
        }
        code.push_str("}\n");
    } else {
        writeln!(code, "{entry};").unwrap();
    }
    code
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

pub fn compile(program: &crate::parser::Resolved, executable: bool) -> Result<String> {
    program
        .expand(None, false)
        .and_then(|(expanded, context, _)| {
            check_instances(&expanded, &context, executable, None, None)
        })
        .map(|(code, _)| render(&code, None))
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
            let (code, _) = check_instances(&expanded, &context, false, tests.as_ref(), None)?;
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
            let (mut code, types) =
                check_instances(&expanded, &context, false, None, Some(&mut analysis))?;
            if emit && !tests && types.signatures.contains_key("main") {
                emit_main(&mut code, &types);
            }
            if let Some(plan) = analysis.plan {
                plan.publish();
            }
            Ok(query::Checked::new(
                program,
                context,
                &types,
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
    executable: bool,
    tests: Option<&TestPlan>,
    mut analysis: Option<&mut Analysis<'_>>,
) -> Result<(String, Types)> {
    let types = Types::collect(program, context.3.clone());
    constraints::validate_declarations(program, &types, context)?;
    let emit = analysis.as_ref().is_none_or(|a| a.emit);
    let mut code = String::new();
    if emit {
        code.push_str("#![allow(warnings)]\n");
        code.push_str(include_str!("runtime.rs"));
        if program.functions.iter().any(|f| f.asynchronous) {
            code.push_str(include_str!("async_runtime.rs"));
        }
        types.emit_records(&mut code);
        for (name, sig) in &types.signatures {
            if !crate::frontend::symbolic(name) {
                effects::emit(&mut code, name, &sig.result, &sig.failures);
            }
        }
    }
    let mut errors = vec![];
    let mut valid = vec![];
    let mut flow = vec![];
    for (index, f) in program.functions.iter().enumerate() {
        if f.external {
            if emit {
                crate::ffi::emit(f, &mut code);
            }
            continue;
        }
        if emit && f.test {
            let failures = f
                .failures
                .iter()
                .map(|(_, n)| n.to_string())
                .collect::<Vec<_>>();
            effects::emit(&mut code, &f.name, &f.result, &failures);
            let call = test_call(f);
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
        let mut checker = Checker {
            emit,
            types: &types,
            f,
            effects: Effects::new(context, f, index),
            in_attempt: false,
            in_group: false,
            checking_constraint: false,
            depth: 0,
            facts: Facts::default(),
            bindings: analysis.as_mut().map(|a| &mut a.bindings[index]),
        };
        for binding in &f.params {
            checker.validate_refinement(&vec![], &binding.ty)?;
        }
        checker.validate_refinement(&vec![], &f.result)?;
        match checker.function() {
            Ok(body) if emit && !crate::frontend::symbolic(&f.name) => {
                code.push_str(&body);
                if let Some(bindings) = checker.bindings {
                    bindings.code = body;
                }
            }
            Ok(_) => (),
            Err(e) => {
                errors.push(e.in_function(&f.name));
                continue;
            }
        }
        flow.push(valid.len());
        valid.push((f, checker.effects));
    }
    if errors.is_empty() {
        let plan = analysis.as_mut().and_then(|a| a.plan.as_mut());
        errors.extend(effects::validate(context, &valid, plan));
    }
    for index in flow {
        let (f, effects) = &valid[index];
        errors.extend(
            crate::frontend::flow::check(context, f, &types, effects)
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
    if executable {
        if !types.signatures.contains_key("main") {
            return Err("expected fn main() with an integer result".into());
        }
        emit_main(&mut code, &types);
    }
    Ok((code, types))
}

fn emit_main(code: &mut String, types: &Types) {
    let entry = entry_call("main", types.signatures["main"].asynchronous);
    writeln!(
        code,
        "fn main() {{ install_panic_reporter(); std::process::exit({entry} as i32); }}"
    )
    .unwrap();
}
