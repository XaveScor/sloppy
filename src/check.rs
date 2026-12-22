use crate::ast::*;
use crate::facts::{self, key, length, number, Facts, Key};
use crate::types::{rust_id, Types};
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
    effects: BTreeMap<&'static str, Vec<String>>,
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
    effects: BTreeMap<&'static str, (Pos, Vec<String>)>,
    facts: Facts,
    escapes: Option<Pos>,
    loops: Vec<LoopEdges>,
}

impl Checker<'_> {
    fn effect(&mut self, pos: &Pos, effect: &'static str) {
        self.trace(pos, effect, &[]);
    }

    fn trace(&mut self, pos: &Pos, effect: &'static str, tail: &[String]) {
        if self
            .effects
            .get(effect)
            .is_none_or(|(_, old)| old.len() > tail.len() + 1)
        {
            let chain = std::iter::once(self.f.name.clone())
                .chain(tail.iter().cloned())
                .collect();
            self.effects.insert(effect, (pos.clone(), chain));
        }
    }

    fn typed(&mut self, env: &Env, expr: &Expr, ty: &Type) -> Result<Value> {
        let value = self.expr(env, expr, Some(ty))?;
        value.expect(&expr.pos, ty)?;
        Ok(value)
    }

    fn index_value(&mut self, env: &Env, expr: &Expr) -> Result<Value> {
        let v = self.expr(env, expr, None)?;
        if !matches!(v.ty, Type::Int | Type::Size) {
            return Err(expr.pos.error("index requires int or size"));
        }
        Ok(v)
    }

    fn require_bound(&mut self, pos: &Pos, a: Option<Key>, op: &str, b: Option<Key>) -> Result<()> {
        match self.facts.compare(a, op, b) {
            Some(false) => Err(pos.issue("E0101", "index out of bounds")),
            None => {
                self.effect(pos, "panic");
                Ok(())
            }
            Some(true) => Ok(()),
        }
    }

    fn index(&mut self, env: &Env, pos: &Pos, base: &Expr, idx: &Expr) -> Result<String> {
        let i = self.index_value(env, idx)?;
        if i.ty != Type::Size {
            self.require_bound(pos, key(idx), ">=", Some(Key::Num(0)))?;
        }
        self.require_bound(pos, key(idx), "<", length(base))?;
        Ok(i.code)
    }

    fn expr(&mut self, env: &Env, expr: &Expr, expected: Option<&Type>) -> Result<Value> {
        use Type::*;
        let pos = &expr.pos;
        Ok(match &expr.kind {
            E::Int(n) => {
                let ty = expected.filter(|t| t.numeric()).cloned().unwrap_or(Int);
                let (min, max) = ty.bounds();
                if *n < min || *n > max {
                    return Err(pos.issue("E0101", format!("literal out of range for {ty}")));
                }
                Value::scalar(format!("{n}i64"), ty)
            }
            E::Byte(n) => Value::scalar(format!("{n}i64"), Byte),
            E::Bool(b) => Value::scalar(b.to_string(), Bool),
            E::Str(s) | E::Bytes(s) => Value {
                code: format!("Str::literal(&{s:?})"),
                ty: if matches!(expr.kind, E::Bytes(_)) || expected == Some(&Bytes) {
                    Bytes
                } else {
                    Str
                },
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
                self.effect(pos, "allocate");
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
            E::New(name, branch, fields) => {
                let ty = Record(name.clone());
                self.types.validate(pos, &ty)?;
                let Some(decl) = self.types.records.get(name) else {
                    return Err(pos.error("use an explicit conversion for nominal types"));
                };
                if branch.is_some() != self.types.is_result(&ty) {
                    return Err(pos.issue(
                        "E0301",
                        "result construction requires exactly one .success or .failure branch",
                    ));
                }
                let mut seen = BTreeSet::new();
                let mut flow = vec![Origins::new(); self.types.width(&ty)];
                let mut code = format!("{} {{", rust_id("s", name));
                for (key, expr) in fields {
                    if !seen.insert(key) {
                        return Err(expr.pos.error(format!("duplicate field '{key}'")));
                    }
                    let (field, offset) = self.types.field(&expr.pos, &ty, key)?;
                    if *branch != self.types.branch(&ty, key) {
                        return Err(expr.pos.issue(
                            "E0301",
                            format!("field '{key}' does not belong to this result branch"),
                        ));
                    }
                    let v = self.typed(env, expr, &field)?;
                    flow[offset..offset + v.flow.len()].clone_from_slice(&v.flow);
                    if branch.is_some() {
                        write!(code, "m_{key}: Some({}),", v.code).unwrap();
                    } else {
                        write!(code, "m_{key}: {},", v.code).unwrap();
                    }
                }
                for (key, _) in decl {
                    if *branch == self.types.branch(&ty, key) && !seen.contains(key) {
                        return Err(pos.error(format!("missing field '{key}'")));
                    }
                }
                if let Some(ok) = branch {
                    write!(code, "m_ok: {ok}, ..Default::default()").unwrap();
                }
                code.push('}');
                Value { code, ty, flow }
            }
            E::Field(base, name) => {
                let v = self.expr(env, base, None)?;
                let (ty, offset) = self.types.field(pos, &v.ty, name)?;
                let branch = self.types.branch(&v.ty, name);
                if let Some(ok) = branch {
                    let state = facts::path(base).map(|p| Key::Path(format!("{p}.ok")));
                    if self.facts.compare(state, "==", Some(Key::Num(ok as i64))) != Some(true) {
                        return Err(pos.issue(
                            "E0301",
                            format!("unchecked result field '{name}', prove ok == {ok} first"),
                        ));
                    }
                }
                let flow = v.flow[offset..offset + self.types.width(&ty)].to_vec();
                Value {
                    code: if branch.is_some() {
                        format!("({}).m_{name}.expect(\"invalid result branch\")", v.code)
                    } else {
                        format!("({}).m_{name}", v.code)
                    },
                    ty,
                    flow,
                }
            }
            E::Index(base, idx) => {
                let v = self.expr(env, base, None)?;
                let i = self.index(env, pos, base, idx)?;
                let error = pos.site("index out of bounds");
                match v.ty {
                    Str | Bytes => Value::scalar(
                        format!(
                            "(({}).bytes().get(({i}) as usize).copied().expect({error:?}) as i64)",
                            v.code
                        ),
                        Byte,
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
            E::Unary(op, arg) if op == "!" => {
                let v = self.typed(env, arg, &Bool)?;
                Value::scalar(format!("(!({}))", v.code), Bool)
            }
            E::Unary(_, arg) => {
                let v = self.typed(env, arg, &Int)?;
                self.require_range(pos, arg, &Int, i64::MIN + 1, i64::MAX)?;
                Value::scalar(
                    format!(
                        "({}).checked_neg().expect({:?})",
                        v.code,
                        pos.site("integer overflow")
                    ),
                    Int,
                )
            }
            E::Binary(op, lhs, rhs) => {
                let arith = matches!(op.as_str(), "+" | "-" | "*" | "/" | "%");
                let (a, b) = if matches!(lhs.kind, E::Int(_) | E::Str(_))
                    && !matches!(rhs.kind, E::Int(_) | E::Str(_))
                {
                    let b = self.expr(env, rhs, if arith { expected } else { None })?;
                    let a = self.typed(env, lhs, &b.ty)?;
                    (a, b)
                } else {
                    let a = self.expr(env, lhs, if arith { expected } else { None })?;
                    let old = self.facts.clone();
                    if op == "&&" || op == "||" {
                        self.facts.assume(lhs, op == "&&");
                    }
                    let b = self.expr(env, rhs, Some(&a.ty))?;
                    // Signed offsets and lengths share the same exact representation.
                    if arith || !matches!((&a.ty, &b.ty), (Int, Size) | (Size, Int)) {
                        b.expect(&rhs.pos, &a.ty)?;
                    }
                    self.facts = old;
                    (a, b)
                };
                match op.as_str() {
                    "+" if a.ty.string() => {
                        self.effect(pos, "allocate");
                        Value {
                            code: format!("concat({}, {})", a.code, b.code),
                            ty: a.ty,
                            flow: vec![Origins::from([FRESH])],
                        }
                    }
                    _ if arith && a.ty.numeric() => self.arithmetic(pos, op, lhs, rhs, a, b)?,
                    "<" | "<=" | ">" | ">=" if a.ty.numeric() => {
                        Value::scalar(format!("(({}) {op} ({}))", a.code, b.code), Bool)
                    }
                    "==" | "!="
                        if a.ty.numeric()
                            || a.ty.string()
                            || a.ty == Bool
                            || matches!(&a.ty, Record(n) if self.types.nominal.contains_key(n)) =>
                    {
                        Value::scalar(format!("(({}) {op} ({}))", a.code, b.code), Bool)
                    }
                    "&&" | "||" if a.ty == Bool => {
                        Value::scalar(format!("(({}) {op} ({}))", a.code, b.code), Bool)
                    }
                    _ => {
                        return Err(
                            pos.error(format!("operator '{op}' is not defined for {}", a.ty))
                        )
                    }
                }
            }
            E::Call(name, args) => self.call(env, pos, name, args)?,
        })
    }

    fn interval(&self, e: &Expr, ty: &Type) -> (i64, i64) {
        let (min, max) = ty.bounds();
        if let Some(k) = key(e) {
            let (l, h) = self.facts.bounds(&k);
            (min.max(l), max.min(h))
        } else {
            (min, max)
        }
    }

    fn require_range(&mut self, pos: &Pos, e: &Expr, ty: &Type, min: i64, max: i64) -> Result<()> {
        let (lo, hi) = self.interval(e, ty);
        if lo > max || hi < min {
            return Err(pos.issue("E0101", "integer out of range"));
        }
        if lo < min || hi > max {
            self.effect(pos, "panic");
        }
        Ok(())
    }

    fn arithmetic(
        &mut self,
        pos: &Pos,
        op: &str,
        lhs: &Expr,
        rhs: &Expr,
        a: Value,
        b: Value,
    ) -> Result<Value> {
        let (l, h) = self.interval(lhs, &a.ty);
        let (r, s) = self.interval(rhs, &a.ty);
        let (min, max) = a.ty.bounds();
        let (method, safe) = match op {
            "/" | "%" => {
                if r == 0 && s == 0 {
                    return Err(pos.issue("E0101", "division by zero"));
                }
                if l == i64::MIN && h == l && r == -1 && s == r {
                    return Err(pos.issue("E0101", "integer overflow"));
                }
                let nonzero = r > 0
                    || s < 0
                    || self.facts.compare(key(rhs), "!=", Some(Key::Num(0))) == Some(true);
                (
                    if op == "/" {
                        "checked_div"
                    } else {
                        "checked_rem"
                    },
                    nonzero && !(l == i64::MIN && r <= -1 && s >= -1),
                )
            }
            _ => {
                let (x, y, z, w) = (l as i128, h as i128, r as i128, s as i128);
                let (method, lo, hi) = match op {
                    "+" => ("checked_add", x + z, y + w),
                    "-" => ("checked_sub", x - w, y - z),
                    _ => {
                        let ends = [x * z, x * w, y * z, y * w];
                        (
                            "checked_mul",
                            *ends.iter().min().unwrap(),
                            *ends.iter().max().unwrap(),
                        )
                    }
                };
                if lo > max as i128 || hi < min as i128 {
                    return Err(pos.issue("E0101", "integer overflow"));
                }
                (method, lo >= min as i128 && hi <= max as i128)
            }
        };
        if !safe {
            self.effect(pos, "panic");
        }
        let error = if op == "/" || op == "%" {
            "division by zero or integer overflow"
        } else {
            "integer overflow"
        };
        let mut code = format!(
            "({}).{method}({}).expect({:?})",
            a.code,
            b.code,
            pos.site(error)
        );
        if a.ty != Type::Int {
            code = format!("bounded({code},{max},{:?})", pos.to_string());
        }
        Ok(Value::scalar(code, a.ty))
    }

    fn call(&mut self, env: &Env, pos: &Pos, name: &str, args: &[Arg]) -> Result<Value> {
        use Type::*;
        let arity = |n| {
            if args.len() != n {
                return Err(pos.issue(
                    "E0102",
                    format!("'{name}' takes {n} arguments, got {}", args.len()),
                ));
            }
            if args.iter().any(|a| a.label.is_some()) {
                return Err(pos.issue("E0102", "built-in arguments are positional"));
            }
            Ok(())
        };
        let site = pos.to_string();
        let conversion = match name {
            "int" => Some(Int),
            "size" => Some(Size),
            "byte" => Some(Byte),
            "bytes" => Some(Bytes),
            "str" => Some(Str),
            "bool" => Some(Bool),
            _ if self.types.nominal.contains_key(name) => Some(Record(name.into())),
            _ => None,
        };
        if let Some(target) = conversion {
            arity(1)?;
            let e = &args[0].value;
            let mut v = self.expr(env, e, None)?;
            if target.numeric() && v.ty.numeric() {
                let (min, max) = target.bounds();
                self.require_range(pos, e, &v.ty, min, max)?;
                if target != Int {
                    v.code = format!("bounded({},{max},{site:?})", v.code);
                }
            } else if !(v.ty == Str && target == Bytes
                || matches!(&target,Record(n) if self.types.nominal.get(n)==Some(&v.ty))
                || matches!(&v.ty,Record(n) if self.types.nominal.get(n)==Some(&target)))
            {
                return Err(pos.error(format!("invalid conversion from {} to {target}", v.ty)));
            }
            v.ty = target;
            return Ok(v);
        }
        if matches!(
            name,
            "len"
                | "lower"
                | "slice"
                | "find_byte"
                | "contains_byte"
                | "print"
                | "eprint"
                | "panic"
        ) {
            arity(match name {
                "slice" | "find_byte" => 3,
                "contains_byte" => 2,
                _ => 1,
            })?;
            let base = &args[0].value;
            let v = self.expr(env, base, None)?;
            if name == "len" && (v.ty.string() || matches!(v.ty, List(_))) {
                return Ok(Value::scalar(format!("(({}).len() as i64)", v.code), Size));
            }
            if !v.ty.string() {
                return Err(pos.error(format!("'{name}' requires str or bytes")));
            }
            return Ok(match name {
                "print" | "eprint" => {
                    self.effect(pos, "io");
                    self.effect(pos, "panic");
                    Value::scalar(format!("f_{name}({}, {site:?})", v.code), Void)
                }
                "panic" => {
                    self.effect(pos, "panic");
                    Value::scalar(format!("panic!(\"{{}}: {{}}\", {site:?}, String::from_utf8_lossy(({}).bytes()))",v.code),Void)
                }
                "lower" => {
                    self.effect(pos, "allocate");
                    Value {
                        code: format!("f_lower({})", v.code),
                        ty: v.ty,
                        flow: vec![Origins::from([FRESH])],
                    }
                }
                "slice" => {
                    let (start, end) = (&args[1].value, &args[2].value);
                    let a = self.index_value(env, start)?;
                    let b = self.index_value(env, end)?;
                    if a.ty != Size {
                        self.require_bound(pos, key(start), ">=", Some(Key::Num(0)))?;
                    }
                    self.require_bound(pos, key(start), "<=", key(end))?;
                    self.require_bound(pos, key(end), "<=", length(base))?;
                    Value {
                        code: format!("f_slice({}, {}, {}, {site:?})", v.code, a.code, b.code),
                        ty: Bytes,
                        flow: v.flow,
                    }
                }
                "find_byte" | "contains_byte" => {
                    let byte = self.typed(env, &args[1].value, &Byte)?.code;
                    if name == "contains_byte" {
                        Value::scalar(
                            format!("({}).bytes().contains(&(({byte}) as u8))", v.code),
                            Bool,
                        )
                    } else {
                        let start = &args[2].value;
                        let i = self.index_value(env, start)?;
                        if i.ty != Size {
                            self.require_bound(pos, key(start), ">=", Some(Key::Num(0)))?;
                        }
                        if number(start) != Some(0) {
                            self.require_bound(pos, key(start), "<=", length(base))?;
                        }
                        Value::scalar(
                            format!("f_find_byte({}, {byte}, {}, {site:?})", v.code, i.code),
                            Int,
                        )
                    }
                }
                _ => unreachable!(),
            });
        }
        let sig = self
            .types
            .signatures
            .get(name)
            .ok_or_else(|| pos.error(format!("unknown function '{name}'")))?;
        let order = argument_order(pos, name, args, sig)?;
        let mut values = Vec::new();
        let mut bindings = BTreeMap::new();
        let mut temporaries = vec![String::new(); args.len()];
        let mut inputs = vec![Origins::from([FRESH])];
        for (i, &j) in order.iter().enumerate() {
            let e = &args[j].value;
            let v = self.expr(env, e, Some(&sig.params[i]))?;
            if !(matches!(name, "read" | "list_dir" | "info") && v.ty == Str) {
                v.expect(&e.pos, &sig.params[i])?;
            }
            inputs.extend(v.flow);
            if args.len() > 1 {
                temporaries[j] = format!("let arg_{j} = {};", v.code);
                values.push(format!("arg_{j}"));
            } else {
                values.push(v.code);
            }
            if let Some(label) = sig.labels.get(i) {
                bindings.insert(label.clone(), e);
            }
        }
        for pre in &sig.requires {
            let condition = facts::substitute(pre, &bindings)?;
            match self.facts.truth(&condition) {
                Some(false) => {
                    return Err(pos.issue(
                        "E0501",
                        format!("precondition of '{name}' is false ({})", pre.pos),
                    ))
                }
                None => self.effect(pos, "panic"),
                Some(true) => {}
            }
        }
        let flow = if let Some(summary) = self.summaries.get(name) {
            for (effect, chain) in &summary.effects {
                self.trace(pos, effect, chain);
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
            if name == "utf8" {
                vec![inputs[1].clone(), Origins::new()]
            } else {
                vec![Origins::from([FRESH]); self.types.width(&sig.result)]
            }
        };
        let mut code = if name == "assert" {
            format!(
                "assert!({}, \"{{}}\", {:?})",
                values[0],
                pos.site("assertion failed")
            )
        } else {
            format!("{}({})", rust_id("f", name), values.join(", "))
        };
        if args.len() > 1 {
            code = format!("{{ {} {code} }}", temporaries.join(" "));
        }
        Ok(Value {
            code,
            ty: sig.result.clone(),
            flow,
        })
    }

    fn bind_facts(&mut self, name: &str, ty: &Type, e: &Expr) -> Result<()> {
        self.facts.bind(name, ty, e);
        if let E::Call(n, args) = &e.kind {
            if let Some(sig) = self.types.signatures.get(n) {
                if !sig.ensures.is_empty() {
                    let order = argument_order(&e.pos, n, args, sig)?;
                    let mut bindings: BTreeMap<_, _> = sig
                        .labels
                        .iter()
                        .cloned()
                        .zip(order.iter().map(|&i| &args[i].value))
                        .collect();
                    let value = Expr {
                        pos: e.pos.clone(),
                        kind: E::Var(name.into()),
                    };
                    bindings.insert("result".into(), &value);
                    for post in &sig.ensures {
                        self.facts
                            .assume(&facts::substitute(post, &bindings)?, true);
                    }
                }
            }
        }
        Ok(())
    }

    fn assign(&mut self, env: &mut Env, lhs: &Expr, rhs: &Expr, push: bool) -> Result<String> {
        let pos = &lhs.pos;
        let mut projections = vec![];
        let mut base = lhs;
        let name = loop {
            match &base.kind {
                E::Var(n) => break n,
                E::Field(x, _) | E::Index(x, _) => {
                    projections.push(base);
                    base = x;
                }
                _ => return Err(pos.error("assignment requires a mutable local")),
            }
        };
        let local = writable(env, pos, name)?;
        let mut ty = local.ty.clone();
        let mut offset = 0;
        let mut indexed = false;
        let mut target = format!("&mut v_{name}");
        let mut setup = String::new();
        for (k, e) in projections.iter().rev().enumerate() {
            match &e.kind {
                E::Field(_, field) => {
                    let (member, delta) = self.types.field(&e.pos, &ty, field)?;
                    target = format!("&mut (*({target})).m_{field}");
                    ty = member;
                    offset += delta;
                }
                E::Index(base, index) => {
                    let Type::List(item) = ty else {
                        return Err(e.pos.error("index assignment requires a list"));
                    };
                    let i = self.index(env, &e.pos, base, index)?;
                    write!(setup, "let idx_{k} = ({i}) as usize;").unwrap();
                    target = format!(
                        "Rc::make_mut({target}).get_mut(idx_{k}).expect({:?})",
                        e.pos.site("index out of bounds")
                    );
                    writable(env, pos, name)?.flow[offset].insert(FRESH);
                    self.effect(&e.pos, "allocate");
                    indexed = true;
                    offset += 1;
                    ty = *item;
                }
                _ => unreachable!(),
            }
        }
        if push {
            let Type::List(item) = ty else {
                return Err(pos.error("push requires a mutable list"));
            };
            writable(env, pos, name)?.flow[offset].insert(FRESH);
            self.effect(pos, "allocate");
            indexed = true;
            offset += 1;
            ty = *item;
        }
        let v = self.typed(env, rhs, &ty)?;
        let flow = &mut writable(env, pos, name)?.flow[offset..offset + v.flow.len()];
        if indexed {
            merge(flow, &v.flow);
        } else {
            flow.clone_from_slice(&v.flow);
        }
        self.facts.write(lhs);
        self.facts.declare(name, &writable(env, pos, name)?.ty);
        if projections.is_empty()
            && !push
            && (number(rhs).is_some() || matches!(rhs.kind, E::List(_) | E::Str(_) | E::Bytes(_)))
        {
            self.facts.bind(name, &ty, rhs);
        }
        let update = if push {
            format!("Rc::make_mut({target}).push(val);")
        } else {
            format!("*({target}) = val;")
        };
        Ok(format!(
            "{{ {setup} let val: {} = {}; {update} }}",
            ty.rust(),
            v.code
        ))
    }

    fn postconditions(&mut self, env: &Env, value: Option<&Expr>) -> Result<String> {
        let mut checks = String::new();
        if self.f.ensures.is_empty() {
            return Ok(checks);
        }
        let mut params = env[..self.f.params.len()].to_vec();
        let saved = self.facts.clone();
        if let Some(e) = value {
            define(
                &mut params,
                &e.pos,
                "result",
                self.f.result.clone(),
                false,
                vec![Origins::new(); self.types.width(&self.f.result)],
            )?;
            self.facts.bind("result", &self.f.result, e);
        }
        for post in &self.f.ensures {
            let condition = self.typed(&params, post, &Type::Bool)?;
            let mut vars = BTreeMap::new();
            if let Some(e) = value {
                vars.insert("result".into(), e);
            }
            let actual = facts::substitute(post, &vars)?;
            match self.facts.truth(&actual).or_else(|| self.facts.truth(post)) {
                Some(false) => return Err(post.pos.issue("E0501", "postcondition is false")),
                None => self.effect(&post.pos, "panic"),
                Some(true) => {}
            }
            self.facts.assume(post, true);
            writeln!(
                checks,
                "assert!({}, \"{{}}\", {:?});",
                condition.code,
                post.pos.site("postcondition failed")
            )
            .unwrap();
        }
        self.facts = saved;
        Ok(checks)
    }

    fn condition(&mut self, env: &Env, e: &Expr) -> Result<String> {
        let value = self.typed(env, e, &Type::Bool)?;
        if self.facts.truth(e) == Some(false) {
            return Err(e.pos.issue("E0402", "condition is always false"));
        }
        Ok(value.code)
    }

    fn block(&mut self, env: &mut Env, block: &Block) -> Result<(String, bool)> {
        let size = env.len();
        let mut code = String::from("{\n");
        let mut falls = true;
        for stmt in block {
            let pos = &stmt.pos;
            if !falls {
                return Err(pos.issue("E0402", "unreachable statement"));
            }
            match &stmt.kind {
                S::Bind(mutable, name, ty, init) => {
                    self.types.validate(pos, ty)?;
                    if *mutable && self.types.is_result(ty) {
                        return Err(pos.issue("E0301", "result bindings must be immutable"));
                    }
                    if name == "result" && !self.f.ensures.is_empty() {
                        return Err(pos.issue("E0501", "result is reserved in postconditions"));
                    }
                    let value = self.typed(env, init, ty)?;
                    define(env, pos, name, ty.clone(), *mutable, value.flow)?;
                    self.bind_facts(name, ty, init)?;
                    let qualifier = if *mutable { "mut " } else { "" };
                    writeln!(
                        code,
                        "let {qualifier}v_{name}: {} = {};",
                        ty.rust(),
                        value.code
                    )
                    .unwrap();
                }
                S::Assign(lhs, rhs) | S::Push(lhs, rhs) => writeln!(
                    code,
                    "{}",
                    self.assign(env, lhs, rhs, matches!(stmt.kind, S::Push(..)))?
                )
                .unwrap(),
                S::Call(expr) => {
                    let E::Call(name, args) = &expr.kind else {
                        return Err(pos.error("expected a call or assignment"));
                    };
                    let v = self.typed(env, expr, &Type::Void)?;
                    falls = name != "panic";
                    if name == "assert" {
                        self.facts.assume(&args[0].value, true);
                    }
                    writeln!(code, "{};", v.code).unwrap();
                }
                S::Return(expr) => {
                    match expr {
                        None if self.f.result == Type::Void => {
                            code.push_str(&self.postconditions(env, None)?);
                            code.push_str("return;\n");
                        }
                        Some(e) if self.f.result != Type::Void => {
                            let v = self.typed(env, e, &self.f.result)?;
                            if self.f.name == "main" {
                                self.require_range(pos, e, &Type::Int, 0, 255)
                                    .map_err(|_| {
                                        pos.issue("E0101", "exit code must be in 0..255")
                                    })?;
                            }
                            if v.flow.iter().any(|o| o.contains(&FRESH)) {
                                self.escapes.get_or_insert_with(|| pos.clone());
                            }
                            merge(&mut self.result, &v.flow);
                            let checks = self.postconditions(env, Some(e))?;
                            let exit = if self.f.name == "main" {
                                format!("bounded(v_result,255,{:?})", pos.to_string())
                            } else {
                                "v_result".into()
                            };
                            writeln!(
                                code,
                                "{{ let v_result: {} = {}; {checks} return {exit}; }}",
                                v.ty.rust(),
                                v.code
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
                    let mut other = env.clone();
                    let initial = self.facts.clone();
                    self.facts.assume(cond, true);
                    let (yes, yes_falls) = self.block(env, yes)?;
                    let yes_facts = std::mem::replace(&mut self.facts, initial);
                    self.facts.assume(cond, false);
                    let (no, no_falls) = self.block(&mut other, no)?;
                    if !yes_falls {
                        *env = other;
                    } else if no_falls {
                        join(env, &other);
                        self.facts.intersect(&yes_facts);
                    } else {
                        self.facts = yes_facts;
                    }
                    falls = yes_falls || no_falls;
                    writeln!(code, "if ({condition}) {yes} else {no}").unwrap();
                }
                S::While(cond, body) => {
                    if self.facts.truth(cond) == Some(false) {
                        return Err(cond
                            .pos
                            .issue("E0402", "condition is always false on loop entry"));
                    }
                    self.facts.forget_writes(body);
                    let condition = self.condition(env, cond)?;
                    let after = self.facts.clone();
                    self.facts.assume(cond, true);
                    let body = self.loop_body(env, body, &[])?;
                    self.facts = after;
                    writeln!(code, "while ({condition}) {body}").unwrap();
                }
                S::For(index, item, start, end, body) => {
                    if !self.f.ensures.is_empty()
                        && (item == "result" || index.as_deref() == Some("result"))
                    {
                        return Err(pos.issue("E0501", "result is reserved in postconditions"));
                    }
                    let mut scope = env.clone();
                    let mut inner = self.facts.clone();
                    let header = if let Some(end) = end {
                        if index.is_some() {
                            return Err(pos.error("range loops take exactly one binding"));
                        }
                        let (a, b) =
                            if matches!(end.kind, E::Int(_)) && !matches!(start.kind, E::Int(_)) {
                                let a = self.index_value(env, start)?;
                                let b = self.typed(env, end, &a.ty)?;
                                (a, b)
                            } else {
                                let b = self.index_value(env, end)?;
                                let a = self.typed(env, start, &b.ty)?;
                                (a, b)
                            };
                        define(&mut scope, pos, item, b.ty.clone(), false, vec![])?;
                        inner.declare(item, &b.ty);
                        if let Some(lo) = key(start) {
                            inner.add(Key::Path(item.clone()), ">=", lo);
                        }
                        if let Some(hi) = key(end) {
                            inner.add(Key::Path(item.clone()), "<", hi);
                        }
                        format!("v_{item} in ({})..({})", a.code, b.code)
                    } else {
                        let list = self.expr(env, start, None)?;
                        let (ty, iter, flow) = match list.ty {
                            Type::List(t) => (
                                *t,
                                format!("({}).iter().cloned()", list.code),
                                list.flow[1..].to_vec(),
                            ),
                            Type::Bytes | Type::Str => (
                                Type::Byte,
                                format!("({}).bytes().iter().copied().map(i64::from)", list.code),
                                vec![],
                            ),
                            _ => return Err(pos.error("for requires a list, bytes, str or range")),
                        };
                        inner.declare(item, &ty);
                        define(&mut scope, pos, item, ty, false, flow)?;
                        if let Some(i) = index {
                            define(&mut scope, pos, i, Type::Size, false, vec![])?;
                            inner.declare(i, &Type::Size);
                            if let Some(hi) = length(start) {
                                inner.add(Key::Path(i.clone()), "<", hi);
                            }
                            format!("(v_{i}, v_{item}) in (0i64..).zip({iter})")
                        } else {
                            format!("v_{item} in {iter}")
                        }
                    };
                    inner.forget_writes(body);
                    self.facts.forget_writes(body);
                    let after = std::mem::replace(&mut self.facts, inner);
                    let body = self.loop_body(env, body, &scope[env.len()..])?;
                    self.facts = after;
                    writeln!(code, "for {header} {body}").unwrap();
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
        for local in env.drain(size..) {
            self.facts.forget(&local.name);
        }
        code.push_str("}\n");
        Ok((code, falls))
    }

    fn loop_body(&mut self, env: &mut Env, body: &Block, items: &[Local]) -> Result<String> {
        let entry = self.facts.clone();
        loop {
            self.facts = entry.clone();
            let mut next = env.clone();
            next.extend_from_slice(items);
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
        let mut env = vec![];
        let mut next = 1;
        let mut code = String::new();
        if f.test {
            code.push_str("#[test]\n");
        }
        write!(code, "fn {}(", rust_id("f", &f.name)).unwrap();
        for p in &f.params {
            let end = next + self.types.width(&p.ty);
            let flow = (next..end).map(|n| Origins::from([n])).collect();
            next = end;
            define(&mut env, &p.pos, &p.name, p.ty.clone(), false, flow)?;
            self.facts.declare(&p.name, &p.ty);
            write!(code, "v_{}: {},", p.name, p.ty.rust()).unwrap();
        }
        writeln!(code, ") -> {} {{", f.result.rust()).unwrap();
        for e in f.requires.iter().chain(&f.ensures) {
            facts::substitute(e, &BTreeMap::new())?;
        }
        for pre in &f.requires {
            let cond = self.typed(&env, pre, &Type::Bool)?;
            if self.facts.truth(pre) == Some(false) {
                return Err(pre.pos.issue("E0501", "precondition is false"));
            }
            self.facts.assume(pre, true);
            writeln!(
                code,
                "assert!({}, \"{{}}\", {:?});",
                cond.code,
                pre.pos.site("precondition failed")
            )
            .unwrap();
        }
        if f.name == "main" && !f.requires.is_empty() {
            return Err(f.pos.issue("E0501", "main cannot have preconditions"));
        }
        let mut post_env = env.clone();
        if f.result != Type::Void && !f.ensures.is_empty() {
            define(
                &mut post_env,
                &f.pos,
                "result",
                f.result.clone(),
                false,
                vec![Origins::new(); self.types.width(&f.result)],
            )?;
        }
        let entry = self.facts.clone();
        for post in &f.ensures {
            self.typed(&post_env, post, &Type::Bool)?;
            self.facts.assume(post, true);
        }
        self.facts = entry;
        let (body, falls) = self.block(&mut env, &f.body)?;
        if falls && f.result != Type::Void {
            return Err(f.pos.error(format!("'{}' can end without return", f.name)));
        }
        code.push_str(&body);
        if falls {
            code.push_str(&self.postconditions(&env, None)?);
        }
        code.push_str("}\n");
        Ok(code)
    }

    fn check_effects(&self) -> Vec<Errors> {
        let mut errors = vec![];
        let mut required = self.effects.clone();
        if let Some(pos) = &self.escapes {
            required.insert("escape", (pos.clone(), vec![self.f.name.clone()]));
        }
        for (pos, name) in &self.f.effects {
            if required.remove(name.as_str()).is_none() {
                errors.push(pos.issue(
                    "E0202",
                    format!("unused effect '{name}' in '{}'", self.f.name),
                ));
            }
        }
        for (effect, (pos, chain)) in required {
            errors.push(
                pos.issue(
                    "E0201",
                    format!("missing effect '{effect}' in '{}'", self.f.name),
                )
                .via(chain),
            );
        }
        errors
    }
}

fn argument_order(
    pos: &Pos,
    name: &str,
    args: &[Arg],
    sig: &crate::types::Signature,
) -> Result<Vec<usize>> {
    if args.len() != sig.params.len() {
        return Err(pos.issue(
            "E0102",
            format!(
                "'{name}' takes {} arguments, got {}",
                sig.params.len(),
                args.len()
            ),
        ));
    }
    if sig.labels.is_empty() {
        if args.iter().any(|a| a.label.is_some()) {
            return Err(pos.issue("E0102", "built-in arguments are positional"));
        }
        return Ok((0..args.len()).collect());
    }
    if args.len() == 1 && args[0].label.is_none() {
        return Ok(vec![0]);
    }
    let mut order = vec![usize::MAX; args.len()];
    for (j, arg) in args.iter().enumerate() {
        let Some(label) = &arg.label else {
            return Err(arg
                .value
                .pos
                .issue("E0102", format!("named arguments required for '{name}'")));
        };
        let i = sig.labels.iter().position(|l| l == label).ok_or_else(|| {
            arg.value
                .pos
                .issue("E0102", format!("unknown argument '{label}' for '{name}'"))
        })?;
        if order[i] != usize::MAX {
            return Err(arg
                .value
                .pos
                .issue("E0102", format!("duplicate argument '{label}'")));
        }
        order[i] = j;
    }
    Ok(order)
}

pub struct Output {
    pub code: String,
    pub origins: BTreeMap<String, BTreeMap<String, Vec<String>>>,
}

fn buffers(types: &Types, ty: &Type, path: &str, names: &mut Vec<String>) {
    match ty {
        Type::Str | Type::Bytes => names.push(path.into()),
        Type::List(t) => {
            names.push(path.into());
            buffers(types, t, &format!("{path}[]"), names);
        }
        Type::Record(n) => {
            if let Some(base) = types.nominal.get(n) {
                buffers(types, base, path, names);
            } else {
                for (key, field) in &types.records[n] {
                    buffers(types, field, &format!("{path}.{key}"), names);
                }
            }
        }
        _ => {}
    }
}

pub fn analyze(program: &Program, executable: bool) -> Result<Output> {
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
                effects: BTreeMap::new(),
            },
        );
    }
    // Solve calls and recursive origins using inferred summaries, never declarations.
    loop {
        let mut changed = false;
        let mut code = String::from("#![allow(warnings)]\n");
        code.push_str(include_str!("runtime.rs"));
        types.emit_records(&mut code);
        let mut errors = vec![];
        let mut valid = vec![];
        let mut effects = vec![];
        for f in &program.functions {
            let mut checker = Checker {
                types: &types,
                f,
                summaries: &summaries,
                result: vec![Origins::new(); types.width(&f.result)],
                effects: BTreeMap::new(),
                facts: Facts::default(),
                escapes: None,
                loops: vec![],
            };
            match checker.function() {
                Ok(body) => code.push_str(&body),
                Err(e) => {
                    errors.push(e.in_function(&f.name));
                    continue;
                }
            }
            valid.push(f);
            effects.extend(
                checker
                    .check_effects()
                    .into_iter()
                    .map(|e| e.in_function(&f.name)),
            );
            let summary = Summary {
                result: checker.result,
                effects: checker
                    .effects
                    .into_iter()
                    .map(|(n, (_, chain))| (n, chain))
                    .collect(),
            };
            if summaries[&f.name] != summary {
                summaries.insert(f.name.clone(), summary);
                changed = true;
            }
        }
        if changed {
            continue;
        }
        for f in valid {
            effects.extend(
                crate::lint::check(f, &types)
                    .into_iter()
                    .map(|e| e.in_function(&f.name)),
            );
        }
        errors.extend(effects);
        if !errors.is_empty() {
            return Err(Errors::collect(errors));
        }
        if executable {
            code.push_str(
                "fn main() { install_panic_reporter(); std::process::exit(f_main() as i32); }\n",
            );
        }
        let mut origins = BTreeMap::new();
        for f in &program.functions {
            let mut inputs = vec!["fresh".to_string()];
            let mut outputs = vec![];
            for p in &f.params {
                buffers(&types, &p.ty, &p.name, &mut inputs);
            }
            buffers(&types, &f.result, "result", &mut outputs);
            let fields = outputs
                .into_iter()
                .zip(&summaries[&f.name].result)
                .map(|(field, flow)| (field, flow.iter().map(|&i| inputs[i].clone()).collect()))
                .collect();
            origins.insert(f.name.clone(), fields);
        }
        return Ok(Output { code, origins });
    }
}

pub fn compile(program: &Program, executable: bool) -> Result<String> {
    Ok(analyze(program, executable)?.code)
}

#[cfg(test)]
#[path = "check_tests.rs"]
mod tests;
