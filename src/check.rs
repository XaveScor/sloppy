use crate::ast::*;
use crate::types::Types;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use Expression as E;
use Statement as S;

// Each component of the result may originate from a fresh allocation (0)
// or from one or more components of the arguments (1..). Calls substitute
// the caller's actual origins for those argument numbers.
const FRESH: usize = 0;
type Origins = BTreeSet<usize>;
type Flow = Vec<Origins>;

fn merge(target: &mut [Origins], extra: &[Origins]) {
    debug_assert_eq!(target.len(), extra.len());
    for (a, b) in target.iter_mut().zip(extra) {
        a.extend(b);
    }
}

#[derive(PartialEq, Eq)]
struct Summary {
    result: Flow,
    effects: BTreeSet<&'static str>,
}

struct Value {
    code: String,
    ty: Type,
    flow: Flow,
}

impl Value {
    fn scalar(code: String, ty: Type) -> Self {
        Self {
            code,
            ty,
            flow: vec![],
        }
    }
    fn expect(&self, pos: &Pos, ty: &Type) -> Result<()> {
        if &self.ty != ty {
            Err(pos.error(format!("expected {ty}, got {}", self.ty)))
        } else {
            Ok(())
        }
    }
}

#[derive(Clone, PartialEq)]
struct Local {
    name: String,
    ty: Type,
    mutable: bool,
    flow: Flow,
}

type Env = Vec<Local>;

fn define(env: &mut Env, pos: &Pos, name: &str, ty: Type, mutable: bool, flow: Flow) -> Result<()> {
    if env.iter().any(|v| v.name == name) {
        return Err(pos.error(format!("duplicate binding '{name}'")));
    }
    env.push(Local {
        name: name.into(),
        ty,
        mutable,
        flow,
    });
    Ok(())
}

fn writable<'a>(env: &'a mut Env, pos: &Pos, name: &str) -> Result<&'a mut Local> {
    let local = env
        .iter_mut()
        .find(|v| v.name == name)
        .ok_or_else(|| pos.error(format!("unknown variable '{name}'")))?;
    if !local.mutable {
        return Err(pos.error(format!("cannot modify immutable '{name}'")));
    }
    Ok(local)
}

fn join(target: &mut Env, extra: &[Local]) {
    for (v, other) in target.iter_mut().zip(extra) {
        merge(&mut v.flow, &other.flow);
    }
}

struct LoopEdges {
    repeat: Env,
    exit: Env,
}

struct Checker<'a> {
    types: &'a Types,
    f: &'a Function,
    summaries: &'a BTreeMap<String, Summary>,
    result: Flow,
    effects: BTreeMap<&'static str, Pos>,
    escapes: Option<Pos>,
    loops: Vec<LoopEdges>,
}

impl Checker<'_> {
    fn effect(&mut self, pos: &Pos, effect: &'static str) {
        self.effects.entry(effect).or_insert_with(|| pos.clone());
    }

    fn typed(&mut self, env: &Env, expr: &Expr, ty: &Type) -> Result<Value> {
        let value = self.expr(env, expr, Some(ty))?;
        value.expect(&expr.pos, ty)?;
        Ok(value)
    }

    fn expr(&mut self, env: &Env, expr: &Expr, expected: Option<&Type>) -> Result<Value> {
        use Type::*;
        let pos = &expr.pos;
        Ok(match &expr.kind {
            E::Int(n) => Value::scalar(format!("{n}i64"), Int),
            E::Bool(b) => Value::scalar(b.to_string(), Bool),
            E::Str(s) => Value {
                code: format!("Str::literal(&{s:?})"),
                ty: Str,
                flow: vec![Origins::new()],
            },
            E::Var(name) => {
                let l = env
                    .iter()
                    .find(|v| v.name == *name)
                    .ok_or_else(|| pos.error(format!("unknown variable '{name}'")))?;
                Value {
                    code: format!("v_{name}.clone()"),
                    ty: l.ty.clone(),
                    flow: l.flow.clone(),
                }
            }
            E::List(items) => {
                let Some(List(item)) = expected else {
                    return Err(pos.error("list literal requires an explicit list type"));
                };
                let mut flow = vec![Origins::new(); 1 + self.types.width(item)];
                flow[0].insert(FRESH);
                let mut code = String::from("Rc::new(vec![");
                for expr in items {
                    let value = self.typed(env, expr, item)?;
                    merge(&mut flow[1..], &value.flow);
                    write!(code, "{},", value.code).unwrap();
                }
                code.push_str("])");
                Value {
                    code,
                    ty: List(item.clone()),
                    flow,
                }
            }
            E::New(name, fields) => {
                let ty = Record(name.clone());
                self.types.validate(pos, &ty)?;
                let mut seen = BTreeSet::new();
                let mut flow = vec![Origins::new(); self.types.width(&ty)];
                let mut code = format!("s_{name} {{");
                for (key, expr) in fields {
                    if !seen.insert(key) {
                        return Err(expr.pos.error(format!("duplicate field '{key}'")));
                    }
                    let (field, offset) = self.types.field(&expr.pos, &ty, key)?;
                    let v = self.typed(env, expr, &field)?;
                    flow[offset..offset + v.flow.len()].clone_from_slice(&v.flow);
                    write!(code, "m_{key}: {},", v.code).unwrap();
                }
                for (key, _) in &self.types.records[name] {
                    if !seen.contains(key) {
                        return Err(pos.error(format!("missing field '{key}'")));
                    }
                }
                code.push('}');
                Value { code, ty, flow }
            }
            E::Field(base, name) => {
                let v = self.expr(env, base, None)?;
                let (ty, offset) = self.types.field(pos, &v.ty, name)?;
                let flow = v.flow[offset..offset + self.types.width(&ty)].to_vec();
                Value {
                    code: format!("({}).m_{name}", v.code),
                    ty,
                    flow,
                }
            }
            E::Index(base, idx) => {
                let v = self.expr(env, base, None)?;
                let i = self.typed(env, idx, &Int)?.code;
                self.effect(pos, "panic");
                let error = pos.error("index out of bounds");
                match v.ty {
                    Str => Value::scalar(
                        format!(
                            "(({}).bytes().get(({i}) as usize).copied().expect({error:?}) as i64)",
                            v.code
                        ),
                        Int,
                    ),
                    List(inner) => Value {
                        code: format!(
                            "({}).get(({i}) as usize).cloned().expect({error:?})",
                            v.code
                        ),
                        ty: *inner,
                        flow: v.flow[1..].to_vec(),
                    },
                    _ => return Err(pos.error("only lists and strings can be indexed")),
                }
            }
            E::Unary(op, arg) => {
                if op == "!" {
                    let v = self.typed(env, arg, &Bool)?;
                    Value::scalar(format!("(!({}))", v.code), Bool)
                } else {
                    self.effect(pos, "panic");
                    let v = self.typed(env, arg, &Int)?;
                    Value::scalar(
                        format!(
                            "({}).checked_neg().expect({:?})",
                            v.code,
                            pos.error("integer overflow")
                        ),
                        Int,
                    )
                }
            }
            E::Binary(op, lhs, rhs) => {
                let a = self.expr(env, lhs, None)?;
                let b = self.typed(env, rhs, &a.ty)?;
                let ty = match (op.as_str(), &a.ty) {
                    ("+" | "-" | "*" | "/" | "%", Int) => {
                        self.effect(pos, "panic");
                        let method = match op.as_str() {
                            "+" => "checked_add",
                            "-" => "checked_sub",
                            "*" => "checked_mul",
                            "/" => "checked_div",
                            _ => "checked_rem",
                        };
                        let error = pos.error(if op == "/" || op == "%" {
                            "division by zero or integer overflow"
                        } else {
                            "integer overflow"
                        });
                        return Ok(Value::scalar(
                            format!("({}).{method}({}).expect({error:?})", a.code, b.code),
                            Int,
                        ));
                    }
                    ("+", Str) => {
                        return Ok(Value {
                            code: format!("concat({}, {})", a.code, b.code),
                            ty: Str,
                            flow: vec![Origins::from([FRESH])],
                        })
                    }
                    ("<" | "<=" | ">" | ">=", Int)
                    | ("==" | "!=", Int | Bool | Str)
                    | ("&&" | "||", Bool) => Bool,
                    _ => {
                        return Err(
                            pos.error(format!("operator '{op}' is not defined for {}", a.ty))
                        )
                    }
                };
                Value::scalar(format!("(({}) {op} ({}))", a.code, b.code), ty)
            }
            E::Call(name, args) => self.call(env, pos, name, args)?,
        })
    }

    fn call(&mut self, env: &Env, pos: &Pos, name: &str, args: &[Expr]) -> Result<Value> {
        if name == "len" {
            if args.len() != 1 {
                return Err(pos.error("len requires one argument"));
            }
            let v = self.expr(env, &args[0], None)?;
            if !matches!(v.ty, Type::Str | Type::List(_)) {
                return Err(pos.error("len requires a string or list"));
            }
            return Ok(Value::scalar(
                format!("(({}).len() as i64)", v.code),
                Type::Int,
            ));
        }
        let sig = self
            .types
            .signatures
            .get(name)
            .ok_or_else(|| pos.error(format!("unknown function '{name}'")))?;
        if args.len() != sig.params.len() {
            return Err(pos.error(format!(
                "'{name}' takes {} arguments, got {}",
                sig.params.len(),
                args.len()
            )));
        }
        let mut inputs = vec![Origins::from([FRESH])];
        let mut code = Vec::new();
        for (expr, ty) in args.iter().zip(&sig.params) {
            let arg = self.typed(env, expr, ty)?;
            code.push(arg.code);
            inputs.extend(arg.flow);
        }
        let flow = if let Some(summary) = self.summaries.get(name) {
            for effect in &summary.effects {
                self.effect(pos, effect);
            }
            summary
                .result
                .iter()
                .map(|origins| {
                    origins
                        .iter()
                        .flat_map(|&i| inputs[i].iter().copied())
                        .collect()
                })
                .collect()
        } else {
            for effect in &sig.effects {
                self.effect(pos, effect);
            }
            if name == "slice" {
                vec![inputs[1].clone()]
            } else {
                vec![Origins::from([FRESH]); self.types.width(&sig.result)]
            }
        };
        let code = match name {
            "assert" => format!(
                "assert!({}, \"{{}}\", {:?})",
                code[0],
                pos.error("assertion failed")
            ),
            "panic" => format!(
                "panic!(\"{{}}: {{}}\", {:?}, String::from_utf8_lossy(({}).bytes()))",
                pos.to_string(),
                code[0]
            ),
            "find_byte" | "slice" | "print" | "eprint" => {
                format!("f_{name}({}, {:?})", code.join(", "), pos.to_string())
            }
            _ => format!("f_{name}({})", code.join(", ")),
        };
        Ok(Value {
            code,
            ty: sig.result.clone(),
            flow,
        })
    }

    fn assign(&mut self, env: &mut Env, lhs: &Expr, rhs: &Expr) -> Result<String> {
        let pos = &lhs.pos;
        let name = match &lhs.kind {
            E::Field(base, _) | E::Index(base, _) => &base.kind,
            other => other,
        };
        let E::Var(name) = name else {
            return Err(
                pos.error("assignment requires a mutable local, its field or its list element")
            );
        };
        let ty = writable(env, pos, name)?.ty.clone();
        match &lhs.kind {
            E::Var(_) => {
                let v = self.typed(env, rhs, &ty)?;
                writable(env, pos, name)?.flow = v.flow;
                Ok(format!("v_{name} = {};", v.code))
            }
            E::Field(_, field) => {
                let (t, offset) = self.types.field(pos, &ty, field)?;
                let v = self.typed(env, rhs, &t)?;
                writable(env, pos, name)?.flow[offset..offset + v.flow.len()]
                    .clone_from_slice(&v.flow);
                Ok(format!("v_{name}.m_{field} = {};", v.code))
            }
            E::Index(_, index) => {
                let Type::List(t) = ty else {
                    return Err(pos.error("index assignment requires a list"));
                };
                let i = self.typed(env, index, &Type::Int)?.code;
                let v = self.typed(env, rhs, &t)?;
                self.effect(pos, "panic");
                let flow = &mut writable(env, pos, name)?.flow;
                flow[0].insert(FRESH);
                merge(&mut flow[1..], &v.flow);
                let error = pos.error("index out of bounds");
                Ok(format!("{{ let i = ({i}) as usize; let val = {}; *Rc::make_mut(&mut v_{name}).get_mut(i).expect({error:?}) = val; }}", v.code))
            }
            _ => unreachable!(),
        }
    }

    // Return the emitted block and whether execution can reach its end.
    fn block(&mut self, env: &mut Env, block: &Block) -> Result<(String, bool)> {
        let size = env.len();
        let mut code = String::from("{\n");
        let mut falls = true;
        for stmt in block {
            let pos = &stmt.pos;
            if !falls {
                return Err(pos.error("unreachable statement"));
            }
            match &stmt.kind {
                S::Bind(mutable, name, ty, init) => {
                    self.types.validate(pos, ty)?;
                    let value = self.typed(env, init, ty)?;
                    define(env, pos, name, ty.clone(), *mutable, value.flow)?;
                    let qualifier = if *mutable { "mut " } else { "" };
                    writeln!(
                        code,
                        "let {qualifier}v_{name}: {} = {};",
                        ty.rust(),
                        value.code
                    )
                    .unwrap();
                }
                S::Assign(lhs, rhs) => writeln!(code, "{}", self.assign(env, lhs, rhs)?).unwrap(),
                S::Push(name, expr) => {
                    let Type::List(t) = writable(env, pos, name)?.ty.clone() else {
                        return Err(pos.error("push requires a mutable list"));
                    };
                    let v = self.typed(env, expr, &t)?;
                    let flow = &mut writable(env, pos, name)?.flow;
                    flow[0].insert(FRESH);
                    merge(&mut flow[1..], &v.flow);
                    writeln!(
                        code,
                        "{{ let val = {}; Rc::make_mut(&mut v_{name}).push(val); }}",
                        v.code
                    )
                    .unwrap();
                }
                S::Call(expr) => {
                    if !matches!(expr.kind, E::Call(..)) {
                        return Err(pos.error("expected a call or assignment"));
                    }
                    let v = self.typed(env, expr, &Type::Void)?;
                    falls = !matches!(&expr.kind, E::Call(name, _) if name == "panic");
                    writeln!(code, "{};", v.code).unwrap();
                }
                S::Return(expr) => {
                    match expr {
                        None if self.f.result == Type::Void => code.push_str("return;\n"),
                        Some(e) if self.f.result != Type::Void => {
                            let value = self.typed(env, e, &self.f.result)?;
                            if value.flow.iter().any(|o| o.contains(&FRESH)) {
                                self.escapes.get_or_insert_with(|| pos.clone());
                            }
                            merge(&mut self.result, &value.flow);
                            writeln!(code, "return {};", value.code).unwrap();
                        }
                        _ => {
                            return Err(pos.error(format!("expected return type {}", self.f.result)))
                        }
                    }
                    falls = false;
                }
                S::If(cond, yes, no) => {
                    let cond = self.typed(env, cond, &Type::Bool)?;
                    let mut other = env.clone();
                    let (yes, yes_falls) = self.block(env, yes)?;
                    let (no, no_falls) = self.block(&mut other, no)?;
                    if !yes_falls {
                        *env = other;
                    } else if no_falls {
                        join(env, &other);
                    }
                    falls = yes_falls || no_falls;
                    writeln!(code, "if ({}) {yes} else {no}", cond.code).unwrap();
                }
                S::While(cond, body) => {
                    let cond = self.typed(env, cond, &Type::Bool)?;
                    let body = self.loop_body(env, body, None)?;
                    writeln!(code, "while ({}) {body}", cond.code).unwrap();
                }
                S::For(name, list, body) => {
                    let v = self.expr(env, list, None)?;
                    let Type::List(item) = v.ty else {
                        return Err(pos.error("for requires a list"));
                    };
                    let mut scope = env.clone();
                    define(&mut scope, pos, name, *item, false, v.flow[1..].to_vec())?;
                    let body = self.loop_body(env, body, scope.pop())?;
                    writeln!(code, "for v_{name} in ({}).iter().cloned() {body}", v.code).unwrap();
                }
                S::Break | S::Continue => {
                    let edges = self
                        .loops
                        .last_mut()
                        .ok_or_else(|| pos.error("break or continue outside a loop"))?;
                    if matches!(stmt.kind, S::Break) {
                        join(&mut edges.exit, env);
                        code.push_str("break;\n");
                    } else {
                        join(&mut edges.repeat, env);
                        code.push_str("continue;\n");
                    }
                    falls = false;
                }
            }
        }
        env.truncate(size);
        code.push_str("}\n");
        Ok((code, falls))
    }

    fn loop_body(&mut self, env: &mut Env, body: &Block, item: Option<Local>) -> Result<String> {
        // Include zero iterations and propagate assignments around the back edge.
        loop {
            let mut next = env.clone();
            next.extend(item.clone());
            self.loops.push(LoopEdges {
                repeat: env.clone(),
                exit: env.clone(),
            });
            let (code, falls) = self.block(&mut next, body)?;
            let LoopEdges { mut repeat, exit } = self.loops.pop().unwrap();
            if falls {
                join(&mut repeat, &next);
            }
            if &repeat == env {
                *env = exit;
                return Ok(code);
            }
            *env = repeat;
        }
    }

    fn function(&mut self) -> Result<String> {
        let f = self.f;
        let mut env = Vec::new();
        let mut next = 1;
        let mut code = String::new();
        if f.test {
            code.push_str("#[test]\n");
        }
        write!(code, "fn f_{}(", f.name).unwrap();
        for p in &f.params {
            let end = next + self.types.width(&p.ty);
            let flow = (next..end).map(|n| Origins::from([n])).collect();
            next = end;
            define(&mut env, &p.pos, &p.name, p.ty.clone(), false, flow)?;
            write!(code, "v_{}: {},", p.name, p.ty.rust()).unwrap();
        }
        let (body, falls) = self.block(&mut env, &f.body)?;
        if falls && f.result != Type::Void {
            return Err(f.pos.error(format!("'{}' can end without return", f.name)));
        }
        writeln!(code, ") -> {} {body}", f.result.rust()).unwrap();
        Ok(code)
    }

    fn check_effects(&self) -> Result<()> {
        let mut required = self.effects.clone();
        if let Some(pos) = &self.escapes {
            required.insert("allocate", pos.clone());
        }
        for (pos, name) in &self.f.effects {
            if required.remove(name.as_str()).is_none() {
                return Err(pos.error(format!("unused effect '{name}' in '{}'", self.f.name)));
            }
        }
        if let Some((effect, pos)) = required.first_key_value() {
            return Err(pos.error(format!("missing effect '{effect}' in '{}'", self.f.name)));
        }
        Ok(())
    }
}

pub fn compile(program: &Program, executable: bool) -> Result<String> {
    let types = Types::collect(program)?;
    if executable && !types.signatures.contains_key("main") {
        return Err("expected fn main() -> int".into());
    }
    let mut summaries = BTreeMap::new();
    for f in &program.functions {
        summaries.insert(
            f.name.clone(),
            Summary {
                result: vec![Origins::new(); types.width(&f.result)],
                effects: BTreeSet::new(),
            },
        );
    }

    // Least fixed point across calls (including mutually recursive functions).
    // Never trust a callee's declared effects when inferring its caller's effects.
    loop {
        let mut changed = false;
        let mut code = String::from("#![allow(warnings)]\n");
        code.push_str(include_str!("runtime.rs"));
        types.emit_records(&mut code);
        let mut effect_error = None;
        for f in &program.functions {
            let mut checker = Checker {
                types: &types,
                f,
                summaries: &summaries,
                result: vec![Origins::new(); types.width(&f.result)],
                effects: BTreeMap::new(),
                escapes: None,
                loops: vec![],
            };
            code.push_str(&checker.function()?);
            if effect_error.is_none() {
                effect_error = checker.check_effects().err();
            }
            let summary = Summary {
                result: checker.result,
                effects: checker.effects.into_keys().collect(),
            };
            if summaries[&f.name] != summary {
                summaries.insert(f.name.clone(), summary);
                changed = true;
            }
        }
        if !changed {
            if let Some(err) = effect_error {
                return Err(err);
            }
            if executable {
                code.push_str("fn main() { install_panic_reporter(); std::process::exit(f_main() as i32); }\n");
            }
            return Ok(code);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser;

    fn check(src: &str) -> Result<String> {
        let mut program = Program::default();
        parser::parse(&mut program, "case.sloppy", src, false)?;
        compile(&program, false)
    }

    fn rejects(src: &str, message: &str) {
        let error = check(src).unwrap_err();
        assert!(
            error.starts_with("case.sloppy:") && error.contains(message),
            "{error}"
        );
    }

    #[test]
    fn no_escaping_allocation_for_local_buffers_or_views() {
        check(
            r#"
            struct Pair { first: str, second: str }
            fn pick(p: Pair) -> str { return p.first; }
            fn wrap(s: str) -> str effects(allocate) { return "[" + s + "]"; }
            fn view(s: str) -> str effects(panic) {
                let tmp: str = wrap(s);
                let pair: Pair = new Pair { second: tmp, first: slice(s, 0, 1) };
                return pick(pair);
            }
            fn overwrite() -> str {
                var s: str = wrap("tmp");
                s = "static";
                return s;
            }
            fn break_once(b: bool) -> str {
                var x: str = "before";
                var y: str = "before";
                while b { x = y; y = wrap("after"); break; }
                return x;
            }
            fn size() -> int { return len(wrap("x")); }
        "#,
        )
        .unwrap();
        rejects(
            r#"fn f() -> int effects(allocate) { return len(text(1)); }"#,
            "unused effect 'allocate'",
        );
    }

    #[test]
    fn escaping_allocations_through_calls_and_aggregates() {
        for src in [
            r#"fn f() -> str { return "a" + "b"; }"#,
            r#"fn id(s: str) -> str { return s; }
               fn f() -> str { return id(text(1)); }"#,
            r#"fn f() -> str effects(panic) { return slice(text(1), 0, 1); }"#,
            r#"struct S { x: [str] }
               fn f() -> S { return new S { x: [] }; }"#,
            r#"fn f(xs: [str]) -> [str] { var ys: [str] = xs; push(ys, "x"); return ys; }"#,
            r#"fn f() -> str effects(panic) { let xs: [str] = [text(1)]; return xs[0]; }"#,
            r#"fn f(s: str, b: bool) -> str {
                    var t: str = s;
                    if b { t = text(2); }
                    return t;
                }"#,
            r#"fn f(b: bool) -> str {
                    var x: str = "";
                    var y: str = "";
                    while b { x = y; y = text(1); continue; }
                    return x;
                }"#,
            r#"fn f(b: bool) -> str { var x: str = ""; while b { x = text(1); break; } return x; }"#,
            r#"fn f(path: str) -> str effects(fs) { return read(path).data; }"#,
        ] {
            rejects(src, "missing effect 'allocate'");
        }
    }

    #[test]
    fn effects_propagate_across_recursive_calls() {
        rejects(
            r#"
            fn first(s: str) -> int { return second(s); }
            fn second(s: str) -> int effects(panic) {
                if len(s) == 0 { return first("a"); }
                return s[0];
            }"#,
            "missing effect 'panic' in 'first'",
        );
        rejects(
            r#"
            fn f() -> str { return a(text(1), true); }
            fn a(v: str, b: bool) -> str { return c(v, b); }
            fn c(v: str, b: bool) -> str { if b { return v; } return a(v, true); }"#,
            "missing effect 'allocate' in 'f'",
        );
        rejects("fn f() -> void effects(io) { f(); }", "unused effect 'io'");
    }

    #[test]
    fn every_effect_is_checked() {
        for (source, msg) in [
            ("fn f() -> int { return 2 / 0; }", "missing effect 'panic'"),
            (
                "fn f() -> int { panic(\"stop\"); }",
                "missing effect 'panic'",
            ),
            (
                "fn f() -> int { return len(args()); }",
                "missing effect 'args'",
            ),
            (
                "fn f() -> bool { return stdin().ok; }",
                "missing effect 'io'",
            ),
            (
                "fn f() -> bool { return info(\".\").dir; }",
                "missing effect 'fs'",
            ),
            (
                "fn f() -> void effects(panic) { print(\"hi\"); }",
                "missing effect 'io'",
            ),
            ("fn f() -> void effects(io, io) {}", "duplicate effect 'io'"),
            (
                "fn f() -> void effects(network) {}",
                "unknown effect 'network'",
            ),
        ] {
            rejects(source, msg);
        }
    }

    #[test]
    fn type_and_control_flow_errors() {
        for (source, msg) in [
            ("fn f() -> int { return true; }", "expected int, got bool"),
            ("fn f() -> int { if true { return 1; } }", "without return"),
            ("fn f() -> void { if 1 {} }", "expected bool"),
            ("fn f(a: int, a: int) -> void {}", "duplicate binding"),
            ("fn f(a: int) -> void { a = 1; }", "immutable"),
            (
                "fn f() -> void { let a: [int] = []; push(a, 1); }",
                "immutable",
            ),
            (
                "fn f() -> void { var x: int = 0; x = true; }",
                "expected int",
            ),
            ("fn f() -> void { let a: [int] = [false]; }", "expected int"),
            ("fn f() -> void { let a: void = f(); }", "void is only"),
            ("fn f() -> void { return; f(); }", "unreachable"),
            ("fn f() -> void { continue; }", "outside a loop"),
            ("fn f() -> void { unknown(); }", "unknown function"),
            ("fn f() -> void { text(1); }", "expected void"),
            ("fn main() -> void {}", "expected fn main"),
            ("struct S { s: [S] }", "recursive"),
            (
                "struct S { n: int } fn f() -> S { return new S {}; }",
                "missing field",
            ),
            (
                "struct S { n: int } fn f(s: S) -> int { return s.x; }",
                "no field",
            ),
            ("fn f(s: Typo) -> int { return 1; }", "unknown type"),
            ("fn f() -> int { return 'ab'; }", "one byte"),
            ("fn f() -> str { return \"abc; }", "unterminated"),
            ("fn f() -> int { return 1 }", "expected ';'"),
            ("test test_in_source {}", "adjacent .test.sloppy"),
        ] {
            rejects(source, msg);
        }
    }
}
