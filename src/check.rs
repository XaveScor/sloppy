mod constraints;
mod pattern;
mod product;
mod result;

use crate::ast::*;
use crate::facts::{self, key, length, number, Facts, IndexFact, Key};
use crate::integer::{Int, IntKind, Interval};
use crate::types::{rust_id, Types};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use Expression as E;
use Statement as S;

use crate::effects::{self, Effects};

struct Value {
    refinement: Option<Type>,
    code: String,
    ty: Type,
    range: Option<Interval>,
    // Keep a returned index tied to the actual collection in the caller.
    index: Option<IndexFact>,
}

impl Value {
    fn new(code: String, ty: Type) -> Self {
        Self {
            code,
            refinement: None,
            range: ty.bounds(),
            index: None,
            ty,
        }
    }

    fn bounds(&self) -> Interval {
        self.range.expect("integer value")
    }

    fn bound(&self, expr: &Expr) -> Bound {
        Bound {
            key: key(expr).or_else(|| {
                let index = self.index.as_ref()?;
                (index.kind == IndexKind::LastIndex).then(|| index.length.last_index())
            }),
            range: self.bounds(),
            index: self.index.clone(),
        }
    }

    fn expect_base(&self, pos: &Pos, ty: &Type) -> Result<()> {
        if self.ty.base() != ty.base() {
            Err(pos.error(format!("expected {ty}, got {}", self.ty)))
        } else {
            Ok(())
        }
    }
}

// A computed index always has bounds. Only stable expressions also have
// a key for relational proofs such as i < len(xs).
struct Bound {
    key: Option<Key>,
    range: Interval,
    index: Option<IndexFact>,
}

impl Bound {
    fn indices(&self, kind: IndexKind) -> Interval {
        let lo = match kind {
            IndexKind::Index | IndexKind::Offset => Int::ZERO,
            IndexKind::LastIndex => self.range.lo.prev().max(Int::ZERO),
        };
        Interval {
            lo,
            hi: if kind == IndexKind::Offset {
                self.range.hi
            } else {
                self.range.hi.prev()
            },
        }
    }
}

#[derive(Clone)]
struct Local {
    name: String,
    ty: Type,
    mutable: bool,
}

type Env = Vec<Local>;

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

struct Place {
    setup: String,
    target: String,
    ty: Type,
}

// Only contextual expressions need a candidate type. Do not evaluate
// any branch or argument speculatively while selecting a constructor.
fn literal_fits(expr: &Expr, ty: &Type) -> Option<bool> {
    Some(match &expr.kind {
        E::Int(n) => ty.bounds().is_some_and(|r| r.includes(Interval::point(*n))),
        E::Str(_) => ty.string(),
        E::List(items) => {
            let Type::List(item) = ty else {
                return Some(false);
            };
            items.iter().all(|e| match &e.kind {
                E::Bool(_) => **item == Type::Bool,
                E::Bytes(_) => item.is_bytes(),
                E::Byte(_) => item.base() == Type::BYTE,
                E::New(t, _) => **item == *t,
                _ => literal_fits(e, item).unwrap_or(true),
            })
        }
        E::Choice(_, cases) => {
            let mut fits = true;
            for case in cases {
                fits &= literal_fits(&case.action, ty)?;
            }
            fits
        }
        E::Binary(op, a, b)
            if matches!(
                op.as_str(),
                "+" | "-" | "*" | "/" | "%" | "&" | "|" | "^" | "<<" | ">>"
            ) =>
        {
            literal_fits(a, &ty.base())? & literal_fits(b, &ty.base())?
        }
        _ => return None,
    })
}

fn arm_binding(arm: &Arm) -> String {
    if arm.name == "_" {
        "_".into()
    } else {
        format!("v_{}", arm.name)
    }
}

struct Checker<'a> {
    types: &'a Types,
    f: &'a Function,
    effects: Effects,
    in_attempt: bool,
    in_group: bool,
    checking_constraint: bool,
    depth: usize,
    facts: Facts,
}

impl Checker<'_> {
    fn typed(&mut self, env: &Env, expr: &Expr, ty: &Type) -> Result<Value> {
        // A union of the arm intervals could hide a statically impossible
        // assignment in one branch. Fit each result at its own source site.
        let value = if let E::Choice(subject, cases) = &expr.kind {
            self.choice(env, &expr.pos, subject, cases, Some(ty.storage()), true)?
        } else {
            self.expr(env, expr, Some(ty.storage()))?
        };
        self.fit(expr, value, ty, None)
    }

    // Every destination, including list elements and function arguments, uses
    // the same check. Only an explicit conversion can change the integer kind.
    fn fit(
        &mut self,
        expr: &Expr,
        mut value: Value,
        ty: &Type,
        len_arg: Option<Bound>,
    ) -> Result<Value> {
        let pos = &expr.pos;
        // An anonymous status can be consumed by a helper with the same
        // closed set of alternatives. Named sums remain nominal.
        if let (Type::Record(from), Type::Record(to)) = (&value.ty, ty) {
            if from.starts_with("$status<") && from != to {
                if let Some(target) = self.types.nominal.get(to) {
                    let variants = &self.types.nominal[from];
                    if variants.len() == target.len() {
                        let mut code = format!("match {} {{", value.code);
                        for (i, v) in variants.iter().enumerate() {
                            let j =
                                target
                                    .iter()
                                    .position(|alt| alt.ty == v.ty)
                                    .ok_or_else(|| {
                                        pos.error(format!("incompatible status type {ty}"))
                                    })?;
                            write!(
                                code,
                                "{}::V{i}(v)=>{}::V{j}(v),",
                                value.ty.rust(),
                                ty.rust()
                            )
                            .unwrap();
                        }
                        code.push('}');
                        value = Value::new(code, ty.clone());
                    }
                }
            }
        }
        value.expect_base(pos, ty)?;
        self.prove_type(ty, expr, &value)?;
        if let Type::Index(kind, name) = ty {
            let limit = len_arg.unwrap_or_else(|| self.length_bound(Some(Key::Len(name.clone()))));
            let proof = self.prove_index(*kind, &value.bound(expr), &limit);
            let allowed = limit.indices(*kind);
            let Some(valid) = value
                .bounds()
                .intersect(allowed)
                .filter(|_| proof != Some(false))
            else {
                return Err(pos.issue("E0101", format!("integer out of range for {ty}")));
            };
            if proof.is_none() || self.may_underflow(expr) {
                return Err(pos.issue(
                    "E0103",
                    format!("cannot prove bounds for {ty}, use if let or let else"),
                ));
            }
            value.range = Some(valid);
            value.index = limit.key.map(|length| IndexFact {
                kind: *kind,
                length,
            });
        } else if let Some(bounds) = ty.bounds() {
            self.restrict(pos, &mut value, bounds)?;
        }
        value.ty = ty.clone();
        Ok(value)
    }

    fn restrict(&mut self, pos: &Pos, value: &mut Value, bounds: Interval) -> Result<()> {
        let Interval { lo, hi } = bounds;
        let Some(valid) = value.bounds().intersect(bounds) else {
            return Err(pos.issue("E0101", format!("integer out of range {lo}..={hi}")));
        };
        if valid != value.bounds() {
            // Compare in the source type. The intersection fits even when the
            // destination has a different signedness or a wider domain.
            let message = pos.site(&format!("integer out of range {lo}..={hi}"));
            value.code = format!(
                "bounded({}, {}, {}, {message:?})",
                value.code, valid.lo, valid.hi
            );
            value.range = Some(valid);
        }
        Ok(())
    }

    fn integer_value(&mut self, env: &Env, expr: &Expr) -> Result<Value> {
        let v = self.expr(env, expr, None)?;
        if !v.ty.numeric() {
            return Err(expr.pos.error(format!("expected integer, got {}", v.ty)));
        }
        Ok(v)
    }

    // Checked subtraction can trap before an index is used. Do not prove
    // len(xs)-1 valid solely from the range of successful unsigned results.
    fn may_underflow(&self, e: &Expr) -> bool {
        matches!(key(e), Some(k @ Key::Offset(_, delta)) if delta < Int::ZERO && self.facts.bounds(&k).lo < Int::ZERO)
    }

    fn index_value(&mut self, env: &Env, expr: &Expr) -> Result<(String, Bound)> {
        let v = self.integer_value(env, expr)?;
        let range = v.bounds();
        if range.hi < Int::ZERO {
            return Err(expr.pos.issue("E0101", "index out of bounds"));
        }
        if range.lo < Int::ZERO || self.may_underflow(expr) {
            return Err(expr.pos.issue("E0103", "cannot prove index is nonnegative"));
        }
        let code = format!(
            "usize::try_from({}).expect({:?})",
            v.code,
            expr.pos.site("index out of bounds")
        );
        Ok((code, v.bound(expr)))
    }

    fn length_bound(&self, key: Option<Key>) -> Bound {
        let range = key
            .as_ref()
            .map_or_else(|| IntKind::U64.bounds(), |k| self.facts.bounds(k));
        Bound {
            key,
            range,
            index: None,
        }
    }

    // A call is not a stable key. Its contract may still guarantee a
    // length independently of argument identities or later mutations.
    fn collection_bound(&self, expr: &Expr, stable: bool) -> Bound {
        let key = length(expr).filter(|k| stable || matches!(k, Key::Num(_)));
        let mut bound = self.length_bound(key);
        if let E::Call(name, _, _) = &expr.kind {
            if let Some(sig) = self.types.signatures.get(name) {
                let mut post = Facts::default();
                for condition in &sig.ensures {
                    post.assume(condition, true);
                }
                let name = if sig.strict {
                    sig.outputs.first().map(String::as_str).unwrap_or("$unused")
                } else {
                    "result"
                };
                bound.range = post.bounds(&Key::Len(name.into()));
            }
        }
        bound
    }

    fn compare_bounds(&self, a: &Bound, op: &str, b: &Bound) -> Option<bool> {
        let fits = |x, y| if op == "<" { x < y } else { x <= y };
        if fits(a.range.hi, b.range.lo) {
            return Some(true);
        }
        if !fits(a.range.lo, b.range.hi) {
            return Some(false);
        }
        if let (Some(index), Some(limit)) = (&a.index, &b.key) {
            if (index.kind != IndexKind::Offset || op == "<=")
                && self.facts.ordered(&index.length, "<=", limit)
            {
                return Some(true);
            }
        }
        if let (Some(x), Some(y)) = (&a.key, &b.key) {
            if self.facts.ordered(x, op, y) {
                return Some(true);
            }
        }
        self.facts.compare(a.key.clone(), op, b.key.clone())
    }

    fn prove_index(&self, kind: IndexKind, value: &Bound, length: &Bound) -> Option<bool> {
        if kind == IndexKind::Offset {
            return self.compare_bounds(value, "<=", length);
        }
        let within = self.compare_bounds(value, "<", length);
        if kind == IndexKind::Index || within == Some(false) {
            return within;
        }
        // Only an exact length fixes the last index. A length in 0..1
        // does not prove that zero is valid.
        if length.range.lo == length.range.hi && value.range.lo == value.range.hi {
            return Some(value.range.lo == length.range.hi.prev());
        }
        self.facts.compare(
            value.key.clone(),
            "==",
            length.key.as_ref().map(Key::last_index),
        )
    }

    fn require_bound(&mut self, pos: &Pos, a: &Bound, op: &str, b: &Bound) -> Result<()> {
        match self.compare_bounds(a, op, b) {
            Some(false) => Err(pos.issue("E0101", "index out of bounds")),
            Some(true) => Ok(()),
            None => Err(pos.issue(
                "E0103",
                "cannot prove index bounds, use a guard or let else",
            )),
        }
    }

    fn index(&mut self, env: &Env, pos: &Pos, base: &Expr, idx: &Expr) -> Result<String> {
        let (code, i) = self.index_value(env, idx)?;
        let limit = self.collection_bound(base, !facts::changes(idx, base));
        self.require_bound(pos, &i, "<", &limit)?;
        Ok(code)
    }

    fn local_type(&self, name: &str) -> bool {
        fn module(name: &str) -> Option<&str> {
            name.split('<').next()?.rsplit_once('.').map(|(m, _)| m)
        }
        module(name) == module(&self.f.name)
    }

    fn field(&self, pos: &Pos, ty: &Type, name: &str) -> Result<Type> {
        if let Type::Record(n) = ty {
            if !self.local_type(n)
                && self
                    .types
                    .private
                    .get(n)
                    .is_some_and(|fields| fields.contains(name))
            {
                return Err(pos.issue("E0601", format!("private field '{n}.{name}'")));
            }
        }
        self.types.field(pos, ty, name)
    }

    fn move_resource(&self, env: &Env, place: &Expr) -> Result<Value> {
        let pos = &place.pos;
        let invalid = || pos.issue("E0703", "move requires a linear binding");
        let E::Var(name) = &place.kind else {
            return Err(invalid());
        };
        let ty = &lookup(env, pos, name)?.ty;
        if matches!(ty, Type::Borrow(_)) {
            return Err(pos.issue("E0704", format!("cannot move borrowed parameter '{name}'")));
        }
        if !self.types.resource(ty) {
            return Err(invalid());
        }
        Ok(Value::new(format!("v_{name}"), ty.clone()))
    }

    fn borrow(&mut self, env: &Env, place: &Expr) -> Result<Value> {
        let Place { setup, target, ty } = self.place(env, place, true)?;
        if !self.types.resource(&ty) && !self.types.aggregate(&ty) {
            return Err(place.pos.issue(
                "E0704",
                "borrow requires a resource, struct, list or aggregate nominal type",
            ));
        }
        Ok(Value::new(
            format!("{{ {setup} {target} }}"),
            Type::Borrow(Box::new(ty)),
        ))
    }

    fn expr(&mut self, env: &Env, expr: &Expr, expected: Option<&Type>) -> Result<Value> {
        self.expression(env, expr, expected, false)
    }

    // Only the outer operation can wrap. Operands re-enter through expr.
    fn expression(
        &mut self,
        env: &Env,
        expr: &Expr,
        expected: Option<&Type>,
        wrapping: bool,
    ) -> Result<Value> {
        use Type::*;
        let pos = &expr.pos;
        let mut value = match &expr.kind {
            E::Block(_) => return Err(pos.error("block outside match")),
            E::Call(name, args, _) if name == "$tuple" => {
                self.tuple(env, pos, args, expected, false)?
            }
            E::Int(n) => {
                let ty = expected
                    .filter(|t| t.numeric())
                    .map(Type::base)
                    .unwrap_or(Type::INT64);
                if !ty.bounds().unwrap().includes(Interval::point(*n)) {
                    return Err(pos.issue("E0101", format!("literal out of range for {ty}")));
                }
                Value::new(format!("{n}{}", ty.rust()), ty)
            }
            E::Constant(kind, n) => Value::new(format!("{n}{}", kind.rust()), kind.ty()),
            E::Byte(n) => Value::new(format!("{n}u8"), Type::BYTE),
            E::Bool(b) => Value::new(b.to_string(), Bool),
            E::Str(s) | E::Bytes(s) => Value::new(
                format!("Str::literal(&{s:?})"),
                if matches!(expr.kind, E::Bytes(_)) || expected.is_some_and(Type::is_bytes) {
                    Type::bytes()
                } else {
                    Str
                },
            ),
            E::Var(name) => {
                let l = lookup(env, pos, name)?;
                if let Borrow(inner) = &l.ty {
                    if self.types.aggregate(inner) {
                        // An ordinary read copies the value, never the loan.
                        return Ok(Value::new(format!("(*v_{name}).clone()"), *inner.clone()));
                    }
                }
                if self.types.resource(&l.ty) || matches!(l.ty, Borrow(_)) {
                    return Err(
                        pos.issue("E0703", format!("cannot copy '{name}', use move or borrow"))
                    );
                }
                Value::new(format!("v_{name}.clone()"), l.ty.clone())
            }
            E::Move(place) => self.move_resource(env, place)?,
            E::Borrow(_) => {
                return Err(pos.issue(
                    "E0704",
                    "borrow is only valid as an argument to a borrowing parameter",
                ))
            }
            E::List(items) => {
                let Some(List(item)) = expected else {
                    return Err(pos.error("list literal requires an explicit list type"));
                };
                let mut code = String::from(if **item == Type::BYTE {
                    "Str::owned(vec!["
                } else {
                    "Rc::new(vec!["
                });
                for expr in items {
                    let value = self.typed(env, expr, item)?;
                    write!(code, "{},", value.code).unwrap();
                }
                code.push_str("])");
                Value::new(code, List(item.clone()))
            }
            E::New(ty, fields) => {
                let Record(name) = ty else {
                    return Err(pos.issue(
                        "E0901",
                        format!("cannot construct generic parameter '{ty}'"),
                    ));
                };
                self.types.validate(pos, ty)?;
                let Some(decl) = self.types.records.get(name) else {
                    return Err(pos.error("use an explicit conversion for nominal types"));
                };
                if !self.local_type(name)
                    && (self.types.resource(ty) || self.types.private.contains_key(name))
                {
                    return Err(pos.issue(
                        "E0601",
                        format!("cannot construct opaque type '{name}' outside its module"),
                    ));
                }
                let mut seen = BTreeSet::new();
                let mut code = format!("{} {{", rust_id("s", name));
                for (key, expr) in fields {
                    if !seen.insert(key) {
                        return Err(expr.pos.error(format!("duplicate field '{key}'")));
                    }
                    let field = self.types.field(&expr.pos, ty, key)?;
                    let v = self.typed(env, expr, &field)?;
                    write!(code, "m_{key}: {},", v.code).unwrap();
                }
                for (key, _) in decl {
                    if !seen.contains(key) {
                        return Err(pos.error(format!("missing field '{key}'")));
                    }
                }
                code.push('}');
                Value::new(code, ty.clone())
            }
            E::Field(base, name) => {
                if let E::Var(n) = &base.kind {
                    let ty = &lookup(env, &base.pos, n)?.ty;
                    let ty = if let Borrow(inner) = ty { inner } else { ty };
                    let field = self.field(pos, ty, name)?;
                    Value::new(format!("v_{n}.m_{name}.clone()"), field)
                } else {
                    let v = self.expr(env, base, None)?;
                    if self.types.resource(&v.ty) {
                        return Err(
                            pos.issue("E0702", "bind the resource before accessing its fields")
                        );
                    }
                    let ty = self.field(pos, &v.ty, name)?;
                    Value::new(format!("({}).m_{name}", v.code), ty)
                }
            }
            E::Choice(subject, cases) => self.choice(env, pos, subject, cases, expected, false)?,
            E::Slice(base, start, end, inclusive) => {
                let mut operands = vec![("data", base.as_ref())];
                if let Some(start) = start {
                    operands.push(("start", start));
                }
                if let Some(end) = end {
                    operands.push(("end", end));
                }
                self.data_operation(env, pos, "slice", operands, *inclusive)?
            }
            E::Index(base, idx) => {
                let v = self.expr(env, base, None)?;
                if !v.ty.indexable() {
                    return Err(pos.error("only lists and strings can be indexed"));
                }
                let i = self.index(env, pos, base, idx)?;
                let error = pos.site("index out of bounds");
                match v.ty {
                    ref t if t.string() => Value::new(
                        format!("({}).bytes().get({i}).copied().expect({error:?})", v.code),
                        Type::BYTE,
                    ),
                    List(inner) => Value::new(
                        format!("({}).get({i}).cloned().expect({error:?})", v.code),
                        *inner,
                    ),
                    _ => unreachable!(),
                }
            }
            E::Unary(op, arg) if op == "!" => {
                let v = self.typed(env, arg, &Bool)?;
                Value::new(format!("(!({}))", v.code), Bool)
            }
            E::Unary(op, arg) if op == "~" => {
                let v = self.expr(env, arg, expected)?;
                if !v.ty.numeric() || matches!(v.ty, Index(..)) {
                    return Err(pos.error("bitwise complement requires a fixed-width integer"));
                }
                Value::new(format!("(!({}))", v.code), v.ty.base())
            }
            E::Unary(_, arg) => {
                let v = self.expr(env, arg, expected)?;
                let Number(kind, _) = v.ty.base() else {
                    return Err(pos.error("negation requires a signed integer"));
                };
                let min = kind.bounds().lo;
                if min >= Int::ZERO {
                    return Err(pos.error("negation requires a signed integer"));
                }
                let Interval { lo, hi } = v.bounds();
                if wrapping {
                    let range = if lo == hi {
                        Interval::point(kind.wrap(lo.bits().wrapping_neg()))
                    } else if lo == min {
                        kind.bounds()
                    } else {
                        Interval {
                            lo: hi.negated(),
                            hi: lo.negated(),
                        }
                    };
                    return Ok(Value {
                        refinement: None,
                        code: format!("({}).wrapping_neg()", v.code),
                        ty: kind.ty(),
                        range: Some(range),
                        index: None,
                    });
                }
                if hi == min {
                    return Err(pos.issue("E0101", "integer out of range after negation"));
                }
                Value {
                    refinement: None,
                    code: format!(
                        "({}).checked_neg().expect({:?})",
                        v.code,
                        pos.site("integer overflow")
                    ),
                    ty: kind.ty(),
                    index: None,
                    range: Some(Interval {
                        lo: hi.negated(),
                        hi: lo.max(min.next()).negated(),
                    }),
                }
            }
            E::Binary(op, lhs, rhs) if op == "satisfies" => self.test_type(env, lhs, rhs)?,
            E::Binary(op, lhs, rhs) => {
                let bitwise = matches!(op.as_str(), "&" | "|" | "^" | "<<" | ">>");
                let arith = bitwise || matches!(op.as_str(), "+" | "-" | "*" | "/" | "%");
                let (a, b) = if matches!(lhs.kind, E::Int(_) | E::Str(_))
                    && !matches!(rhs.kind, E::Int(_) | E::Str(_))
                {
                    let b = self.expr(env, rhs, if arith { expected } else { None })?;
                    let a = self.typed(env, lhs, &b.ty.base())?;
                    (a, b)
                } else {
                    let a = self.expr(env, lhs, if arith { expected } else { None })?;
                    let b = if op == "&&" || op == "||" {
                        let old = self.facts.clone();
                        self.assume_condition(lhs, op == "&&")?;
                        let b = self.expr(env, rhs, Some(&a.ty))?;
                        self.facts = old;
                        self.facts.forget_borrows(rhs);
                        b
                    } else {
                        self.expr(env, rhs, Some(&a.ty))?
                    };
                    b.expect_base(&rhs.pos, &a.ty)?;
                    (a, b)
                };
                if self.checking_constraint && a.ty.string() {
                    return Err(pos.issue("E0501", "unbounded string operation in satisfies"));
                }
                match op.as_str() {
                    "+" if a.ty.string() && !wrapping => {
                        Value::new(format!("concat({}, {})", a.code, b.code), a.ty)
                    }
                    _ if bitwise => {
                        if !a.ty.numeric() || matches!(a.ty, Index(..)) {
                            return Err(
                                pos.error("bitwise operations require fixed-width integers")
                            );
                        }
                        let mut b = b;
                        if matches!(op.as_str(), "<<" | ">>") {
                            let Type::Number(kind, _) = a.ty.base() else {
                                unreachable!()
                            };
                            let width = kind.width();
                            self.restrict(
                                &rhs.pos,
                                &mut b,
                                Interval {
                                    lo: Int::ZERO,
                                    hi: Int::from(u128::from(width - 1)),
                                },
                            )?;
                        }
                        Value::new(format!("(({}) {op} ({}))", a.code, b.code), a.ty.base())
                    }
                    _ if arith && a.ty.numeric() => self.arithmetic(pos, op, a, b, wrapping)?,
                    "<" | "<=" | ">" | ">=" if a.ty.numeric() => {
                        Value::new(format!("(({}) {op} ({}))", a.code, b.code), Bool)
                    }
                    "==" | "!="
                        if a.ty.numeric()
                            || a.ty.string()
                            || a.ty == Bool
                            || matches!(&a.ty, Record(n) if self.types.scalar_base(n).is_some()) =>
                    {
                        Value::new(format!("(({}) {op} ({}))", a.code, b.code), Bool)
                    }
                    "&&" | "||" if a.ty == Bool => {
                        Value::new(format!("(({}) {op} ({}))", a.code, b.code), Bool)
                    }
                    _ => {
                        return Err(
                            pos.error(format!("operator '{op}' is not defined for {}", a.ty))
                        )
                    }
                }
            }
            E::Call(name, args, mode) => {
                let sig = self.types.signatures.get(name);
                if self.f.pure
                    && !sig.is_some_and(|s| s.pure)
                    && IntKind::parse(name).is_none()
                    && !matches!(name.as_str(), "len" | "bool" | "bytes" | "number_overflow")
                {
                    return Err(pos.issue("E0501", format!("pure function cannot call '{name}'")));
                }
                let asynchronous = sig.is_some_and(|s| s.asynchronous);
                if mode.awaited && !self.f.asynchronous {
                    return Err(pos.issue("E0301", "await requires an async function or test"));
                }
                if asynchronous && !mode.awaited {
                    return Err(
                        pos.issue("E0301", format!("async call to '{name}' requires await"))
                    );
                }
                let mut v = if mode.propagate {
                    self.result_call(env, pos, name, args)?
                } else if name == "number_overflow" {
                    labelled_order(pos, name, args, &["operation"])?;
                    let operation = &args[0].value;
                    let arithmetic = match &operation.kind {
                        E::Unary(op, _) => op == "-",
                        E::Binary(op, _, _) => matches!(op.as_str(), "+" | "-" | "*" | "/" | "%"),
                        _ => false,
                    };
                    if !arithmetic {
                        return Err(
                            pos.error("number_overflow requires an integer arithmetic operation")
                        );
                    }
                    self.expression(env, operation, expected, true)?
                } else {
                    self.call(env, pos, name, args)?
                };
                if mode.awaited && !asynchronous {
                    return Err(pos.issue(
                        "E0301",
                        format!("cannot await synchronous call to '{name}'"),
                    ));
                }
                let failures = sig.map_or(&[][..], |sig| &sig.failures[..]);
                v.code = self
                    .effects
                    .call(self.f, pos, name, mode.propagate, failures, v.code)?;
                v
            }
        };
        if matches!(value.ty, Type::Refined(_)) {
            if facts::path(expr).is_some() {
                self.assume_type(&value.ty, expr)?;
            }
            if matches!(&value.ty,Type::Refined(r) if !r.local) {
                value.refinement = Some(value.ty.clone());
            }
            value.ty = value.ty.storage().clone();
        }
        // Facts about a checked offset such as x + 1 do not hold after wrapping.
        if wrapping {
            return Ok(value);
        }
        if let (Some(bounds), Some(k)) = (value.range, key(expr)) {
            // Path facts can be invalidated by assignments. The declared type
            // still holds at each read, including reads of nested fields.
            if let Key::Path(path) = &k {
                if matches!(expr.kind, E::Var(_) | E::Field(..)) {
                    self.facts.declare(path, &value.ty);
                    // Loop analysis forgets mutable indices. Every write was
                    // checked, so an immutable source still justifies the type.
                    if let Type::Index(_, source) = &value.ty {
                        if !lookup(env, pos, source)?.mutable {
                            self.facts.declare_index(path, &value.ty);
                        }
                        value.index = self.facts.index_fact(&k, source);
                    }
                }
            }
            if let Some(valid) = bounds.intersect(self.facts.bounds(&k)) {
                value.range = Some(valid);
            }
        }
        Ok(value)
    }

    fn arithmetic(&self, pos: &Pos, op: &str, a: Value, b: Value, wrapping: bool) -> Result<Value> {
        let Type::Number(kind, _) = a.ty.base() else {
            unreachable!()
        };
        let division = matches!(op, "/" | "%");
        let method = match op {
            "+" => "add",
            "-" => "sub",
            "*" => "mul",
            "/" => "div",
            "%" => "rem",
            _ => unreachable!(),
        };
        let x = a.bounds();
        let y = b.bounds();
        if self.checking_constraint {
            // A proof cannot silently assume successful checked arithmetic.
            if division && y.lo <= Int::ZERO && y.hi >= Int::ZERO {
                return Err(pos.issue("E0501", "possible division by zero in satisfies"));
            }
            for left in [x.lo, x.hi] {
                for right in [y.lo, y.hi] {
                    Interval::point(left).arithmetic(
                        pos,
                        op,
                        Interval::point(right),
                        kind,
                        false,
                    )?;
                }
            }
        }
        let range = x.arithmetic(pos, op, y, kind, wrapping)?;
        let mode = if wrapping { "wrapping" } else { "checked" };
        let rhs = if division && y.lo <= Int::ZERO && y.hi >= Int::ZERO {
            format!(
                "{{ let divisor = {}; assert!(divisor != 0, {:?}); divisor }}",
                b.code,
                pos.site("division by zero")
            )
        } else {
            b.code
        };
        let mut code = format!("({}).{mode}_{method}({rhs})", a.code);
        if !wrapping {
            write!(code, ".expect({:?})", pos.site("integer overflow")).unwrap();
        }
        Ok(Value {
            refinement: None,
            code,
            ty: kind.ty(),
            range: Some(range),
            index: None,
        })
    }

    // Bracket slices and named built-ins share byte offsets and source-order
    // evaluation. Save the collection before evaluating any subsequent bound.
    fn data_operation(
        &mut self,
        env: &Env,
        pos: &Pos,
        name: &str,
        operands: Vec<(&str, &Expr)>,
        inclusive: bool,
    ) -> Result<Value> {
        let mut setup = String::new();
        let mut ty = Type::Void;
        let mut start = None;
        let mut end = None;
        let mut len = None;
        let effects = operands.iter().any(|(_, e)| facts::has_borrow(e));
        for (label, expr) in operands {
            let code = match label {
                "data" => {
                    let v = self.expr(env, expr, None)?;
                    if !v.ty.string() && !(name == "slice" && matches!(v.ty, Type::List(_))) {
                        return Err(pos.error(format!("'{name}' requires str or bytes")));
                    }
                    ty = v.ty;
                    len = Some(self.collection_bound(expr, !effects));
                    v.code
                }
                "needle" => self.typed(env, expr, &Type::BYTE)?.code,
                "start" | "end" => {
                    let (code, mut bound) = self.index_value(env, expr)?;
                    if effects {
                        bound.key = None;
                        bound.index = None;
                    }
                    if label == "start" {
                        start = Some(bound);
                    } else {
                        end = Some(bound);
                    }
                    code
                }
                _ => unreachable!(),
            };
            write!(setup, "let part_{label} = {code};").unwrap();
        }
        let length = len.expect("validated data argument");
        let site = pos.to_string();
        if let Some(lo) = &start {
            self.require_bound(pos, lo, "<=", end.as_ref().unwrap_or(&length))?;
        }
        if let Some(hi) = &end {
            self.require_bound(pos, hi, if inclusive { "<" } else { "<=" }, &length)?;
        }
        let (result, code) = match name {
            "contains_byte" => (
                Type::Bool,
                "part_data.bytes().contains(&part_needle)".into(),
            ),
            "find_byte" => (
                Type::INT64,
                format!("f_find_byte(part_data, part_needle, part_start, {site:?})"),
            ),
            "slice" => {
                if start.is_none() {
                    setup.push_str("let part_start = 0;");
                }
                if end.is_none() {
                    setup.push_str("let part_end = part_data.len();");
                }
                if inclusive {
                    write!(setup, "assert!(part_start <= part_end && part_end < part_data.len(), {:?}); let part_end = part_end + 1;", pos.site("slice out of bounds")).unwrap();
                }
                if ty.string() {
                    (
                        Type::bytes(),
                        format!("f_slice(part_data, part_start, part_end, {site:?})"),
                    )
                } else {
                    (
                        ty,
                        format!(
                            "Rc::new(part_data.get(part_start..part_end).expect({:?}).to_vec())",
                            pos.site("slice out of bounds")
                        ),
                    )
                }
            }
            _ => unreachable!(),
        };
        Ok(Value::new(format!("{{ {setup} {code} }}"), result))
    }

    fn construct(
        &mut self,
        env: &Env,
        name: &str,
        variants: &[Variant],
        arg: &Arg,
    ) -> Result<Value> {
        let expr = &arg.value;
        let pos = &expr.pos;
        // Select the tag before checking a contextual literal. Defaulting
        // to str or int64 here would let a new variant silently change it.
        let selected = if let Some(label) = arg.label.as_deref().filter(|l| *l != "value") {
            let index = variants.iter().position(|v| match &v.ty {
                Type::Str => label == "str",
                Type::Bool => label == "bool",
                Type::Number(kind, None) => IntKind::parse(label) == Some(*kind),
                Type::Record(n) => self.local_type(n) && n.rsplit('.').next() == Some(label),
                ty => ty.is_bytes() && label == "bytes",
            });
            Some(
                index.ok_or_else(|| {
                    pos.error(format!("'{label}' is not an alternative of '{name}'"))
                })?,
            )
        } else if variants.len() == 1 {
            Some(0)
        } else {
            let mut candidates = variants
                .iter()
                .enumerate()
                .filter(|(_, v)| literal_fits(expr, &v.ty) == Some(true));
            let first = candidates.next().map(|(i, _)| i);
            if candidates.next().is_some() {
                return Err(pos.error(format!(
                    "ambiguous literal for '{name}', select an alternative explicitly or use a typed value"
                )));
            }
            if first.is_none()
                && matches!(expr.kind, E::Int(_))
                && variants.iter().any(|v| v.ty.numeric())
            {
                return Err(pos.issue("E0101", format!("integer out of range for '{name}'")));
            }
            first
        };
        let (index, value) = if let Some(i) = selected {
            (i, self.typed(env, expr, &variants[i].ty)?)
        } else {
            let value = self.expr(env, expr, None)?;
            let mut compatible = variants
                .iter()
                .enumerate()
                .filter(|(_, v)| v.ty.base() == value.ty.base());
            let index = variants
                .iter()
                .position(|v| v.ty == value.ty)
                .or_else(|| {
                    compatible
                        .next()
                        .filter(|_| compatible.next().is_none())
                        .map(|(i, _)| i)
                })
                .ok_or_else(|| {
                    pos.error(format!(
                        "'{}' is not a unique alternative of '{name}'",
                        value.ty
                    ))
                })?;
            (index, self.fit(expr, value, &variants[index].ty, None)?)
        };
        let payload = if variants[index].indirect {
            format!("Rc::new({})", value.code)
        } else {
            value.code
        };
        let ty = Type::Record(name.into());
        Ok(Value {
            refinement: None,
            code: format!("{}::V{index}({payload})", ty.rust()),
            ty,
            range: if variants.len() == 1 {
                value.range
            } else {
                None
            },
            index: None,
        })
    }

    fn call(&mut self, env: &Env, pos: &Pos, name: &str, args: &[Arg]) -> Result<Value> {
        use Type::*;
        let site = pos.to_string();
        let unary = |label: &str| labelled_order(pos, name, args, &[label]).map(|_| ());
        if name == "release" {
            unary("resource")?;
            let v = self.expr(env, &args[0].value, None)?;
            if !self.types.resource(&v.ty) {
                return Err(pos.issue("E0703", "release requires an owned resource"));
            }
            if let Record(n) = &v.ty {
                if !self.local_type(n) {
                    return Err(
                        pos.issue("E0601", "only the defining module may release a resource")
                    );
                }
            }
            return Ok(Value::new(format!("drop({})", v.code), Void));
        }
        if self
            .types
            .resources
            .values()
            .flatten()
            .any(|cleanup| cleanup == name)
        {
            return Err(pos.issue(
                "E0705",
                "cleanup functions are invoked only by resource release",
            ));
        }
        if name == "text" {
            unary("value")?;
            let v = self.integer_value(env, &args[0].value)?;
            return Ok(Value::new(format!("f_text({})", v.code), Str));
        }
        if let Some(variants) = self.types.nominal.get(name) {
            let [arg] = args else {
                return Err(pos.issue("E0102", format!("'{name}' takes one value")));
            };
            return self.construct(env, name, variants, arg);
        }
        let conversion = match name {
            "bytes" => Some(Type::bytes()),
            "str" => Some(Str),
            "bool" => Some(Bool),
            _ => IntKind::parse(name).map(IntKind::ty),
        };
        if let Some(target) = conversion {
            unary("value")?;
            let e = &args[0].value;
            let mut v = self.expr(
                env,
                e,
                (target.numeric() || target.is_bytes()).then_some(&target),
            )?;
            if let Record(n) = &v.ty {
                if let Some(base) = self.types.scalar_base(n) {
                    if base.base() == target {
                        v.code =
                            format!("{{ let {}::V0(value) = {}; value }}", v.ty.rust(), v.code);
                        v.ty = base.clone();
                        v.range = v.range.or_else(|| base.bounds());
                        return Ok(v);
                    }
                }
            }
            if target.numeric() && v.ty.numeric() {
                self.restrict(pos, &mut v, target.bounds().unwrap())?;
                if v.ty.base() != target {
                    v.code = format!("(({}) as {})", v.code, target.rust());
                }
            } else if !(target.is_bytes() && v.ty.string()) {
                return Err(pos.error(format!("invalid conversion from {} to {target}", v.ty)));
            }
            v.ty = target;
            return Ok(v);
        }
        if matches!(name, "slice" | "contains_byte" | "find_byte") {
            let labels: &[&str] = match name {
                "slice" => &["data", "start", "end"],
                "find_byte" => &["data", "needle", "start"],
                _ => &["data", "needle"],
            };
            labelled_order(pos, name, args, labels)?;
            let operands = args
                .iter()
                .map(|a| (a.label.as_deref().unwrap(), &a.value))
                .collect();
            return self.data_operation(env, pos, name, operands, false);
        }
        if matches!(name, "len" | "lower" | "panic") {
            unary(if name == "panic" { "message" } else { "data" })?;
            let v = self.expr(env, &args[0].value, None)?;
            if name == "len" && v.ty.indexable() {
                return Ok(Value::new(
                    format!("(({}).len() as u64)", v.code),
                    Type::UINT64,
                ));
            }
            if !v.ty.string() {
                return Err(pos.error(format!("'{name}' requires str or bytes")));
            }
            return Ok(if name == "panic" {
                Value::new(
                    format!(
                        "panic!(\"{{}}: {{}}\", {site:?}, String::from_utf8_lossy(({}).bytes()))",
                        v.code
                    ),
                    Void,
                )
            } else {
                Value::new(format!("f_lower({})", v.code), v.ty)
            });
        }
        let sig = self
            .types
            .signatures
            .get(name)
            .ok_or_else(|| pos.error(format!("unknown function '{name}'")))?;
        let order = argument_order(pos, name, args, sig)?;
        // Both type/range analysis and evaluation follow source order, even
        // when named arguments are given out of declaration order.
        let mut formals = vec![0; args.len()];
        for (i, &j) in order.iter().enumerate() {
            formals[j] = i;
        }
        let nested = nested_loans(args);
        // Resolve the collection through the formal parameter, even if a
        // different local has the same name in the caller.
        let len_arg = |name: &str| {
            let i = sig.labels.iter().position(|n| n == name).unwrap();
            &args[order[i]].value
        };
        let mut values = vec![String::new(); args.len()];
        let mut bindings = BTreeMap::new();
        let mut arguments = Facts::default();
        let mut temporaries = vec![String::new(); args.len()];

        for (j, i) in formals.into_iter().enumerate() {
            let e = &args[j].value;
            let param = &sig.params[i];
            let mut v = match param {
                Borrow(_) => {
                    let E::Borrow(place) = &e.kind else {
                        return Err(e.pos.issue("E0704", "expected an explicit borrow argument"));
                    };
                    let value = self.borrow(env, place)?;
                    self.fit(e, value, param, None)?
                }
                Index(..) => self.expr(env, e, Some(param))?,
                _ => self.typed(env, e, param)?,
            };
            if let Some(source) = param.index_source() {
                let limit = self.collection_bound(len_arg(source), !nested);
                v = self.fit(e, v, param, Some(limit))?;
            }
            if args.len() > 1 {
                temporaries[j] = format!("let arg_{j} = {};", v.code);
                values[i] = format!("arg_{j}");
            } else {
                values[i] = v.code;
            }
            if let Some(label) = sig.labels.get(i) {
                bindings.insert(label.clone(), e);
                if !sig.requires.is_empty() {
                    if let Some(range) = v.range {
                        arguments.restrict(label, range);
                        arguments.declare_index(label, param);
                    }
                }
            }
        }
        for pre in &sig.requires {
            let condition = facts::replace(pre, &bindings, sig.strict)?;
            let known = if nested {
                None
            } else {
                self.facts.truth(&condition)
            };
            let proven = known.or_else(|| arguments.truth(pre));
            if sig.strict && proven != Some(true) {
                return Err(pos.issue(
                    "E0501",
                    format!("cannot prove precondition of '{name}' ({})", pre.pos),
                ));
            }
            if proven == Some(false) {
                return Err(pos.issue(
                    "E0501",
                    format!("precondition of '{name}' is false ({})", pre.pos),
                ));
            }
        }
        // A callee may modify the target before throwing. Invalidate the
        // incoming facts before recording either continuation of the call.
        for arg in args {
            if let E::Borrow(place) = &arg.value.kind {
                self.facts.write(place);
            }
        }
        let mut code = if sig.asynchronous {
            // Keep the loan and any argument temporaries alive until completion.
            // Indirection also permits recursive and mutually recursive calls.
            format!(
                "Box::pin({}(events, {})).await",
                rust_id("f", name),
                values.join(", ")
            )
        } else if name == "assert" {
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
        let mut result = Value::new(code, sig.result.clone());
        // A numeric result can carry unconditional bounds even when a call
        // has side effects and cannot itself be used as a stable key.
        if let (Some(bounds), [name]) = (result.range, sig.outputs.as_slice()) {
            let mut post = Facts::default();
            for condition in &sig.ensures {
                post.assume(condition, true);
            }
            result.range = bounds
                .intersect(post.bounds(&Key::Path(name.clone())))
                .or(Some(bounds));
        }
        if let Type::Index(kind, source) = &sig.result {
            let collection = len_arg(source);
            let stable = !nested && !facts::snapshot(collection, args);
            let limit = self.collection_bound(collection, stable);
            let range = limit.indices(*kind);
            if range.hi < range.lo {
                return Err(pos.issue("E0101", format!("empty return range for {}", sig.result)));
            }
            result.range = Some(range);
            result.index = limit.key.map(|length| IndexFact {
                kind: *kind,
                length,
            });
        }
        Ok(result)
    }

    fn assume_postconditions(&mut self, e: &Expr, result: Option<&str>) -> Result<()> {
        let names: Vec<_> = result.into_iter().map(str::to_owned).collect();
        self.assume_outputs(e, &names)
    }

    fn assume_outputs(&mut self, e: &Expr, names: &[String]) -> Result<()> {
        let E::Call(n, args, _) = &e.kind else {
            return Ok(());
        };
        let Some(sig) = self.types.signatures.get(n) else {
            return Ok(());
        };
        if sig.ensures.is_empty()
            || nested_loans(args)
            || args.iter().any(|a| facts::snapshot(&a.value, args))
        {
            return Ok(());
        }
        let order = argument_order(&e.pos, n, args, sig)?;
        let mut bindings: BTreeMap<_, _> = sig
            .labels
            .iter()
            .cloned()
            .zip(order.iter().map(|&i| &args[i].value))
            .collect();
        let outputs: Vec<_> = names
            .iter()
            .map(|name| Expr {
                pos: e.pos.clone(),
                kind: E::Var(name.clone()),
            })
            .collect();
        if sig.strict {
            if names.len() != sig.outputs.len() || names.iter().any(|n| n == "_") {
                return Ok(());
            }
            bindings.extend(sig.outputs.iter().cloned().zip(&outputs));
        } else if let [value] = &outputs[..] {
            bindings.insert("result".into(), value);
        }
        for post in &sig.ensures {
            self.facts
                .assume(&facts::replace(post, &bindings, sig.strict)?, true);
        }
        Ok(())
    }

    // Resolve the same writable paths for assignments, push and loans. Evaluate
    // indices exactly once before taking a mutable reference into a list.
    fn place(&mut self, env: &Env, lhs: &Expr, loan: bool) -> Result<Place> {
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
                _ if loan => {
                    return Err(pos.issue("E0704", "borrow requires a binding or writable path"))
                }
                _ => return Err(pos.error("assignment requires a mutable local")),
            }
        };
        let local = lookup(env, pos, name)?;
        let (mut ty, mut target) = match &local.ty {
            Type::Borrow(inner) => (*inner.clone(), format!("&mut *v_{name}")),
            ty => (ty.clone(), format!("&mut v_{name}")),
        };
        if loan && matches!(ty, Type::Refined(_)) {
            return Err(pos.issue("E0501", "cannot lend refined storage for mutation"));
        }
        if !local.mutable && !(loan && projections.is_empty() && self.types.resource(&ty)) {
            if loan {
                return Err(pos.issue("E0704", format!("cannot borrow immutable '{name}'")));
            }
            return Err(pos.error(format!("cannot modify immutable '{name}'")));
        }
        let mut setup = String::new();
        for (k, e) in projections.iter().rev().enumerate() {
            if matches!(ty, Type::Refined(_)) {
                return Err(pos.issue("E0501", "partial mutation of refined value"));
            }
            match &e.kind {
                E::Field(_, field) => {
                    ty = self.field(&e.pos, &ty, field)?;
                    target = format!("&mut (*({target})).m_{field}");
                }
                E::Index(base, index) => {
                    let Type::List(item) = ty else {
                        return Err(e.pos.error("index assignment requires a list"));
                    };
                    let i = self.index(env, &e.pos, base, index)?;
                    write!(setup, "let idx_{k} = {i};").unwrap();
                    let make_mut = if *item == Type::BYTE {
                        "Str::make_mut"
                    } else {
                        "Rc::make_mut"
                    };
                    target = format!(
                        "{make_mut}({target}).get_mut(idx_{k}).expect({:?})",
                        e.pos.site("index out of bounds")
                    );
                    ty = *item;
                }
                _ => unreachable!(),
            }
        }
        if loan && matches!(ty, Type::Refined(_)) {
            return Err(pos.issue("E0501", "cannot lend refined storage for mutation"));
        }
        Ok(Place { setup, target, ty })
    }

    fn assign(&mut self, env: &Env, lhs: &Expr, rhs: &Expr, op: Assignment) -> Result<String> {
        let push = op == Assignment::Push;
        let pos = &lhs.pos;
        let Place {
            setup,
            target,
            mut ty,
        } = self.place(env, lhs, false)?;
        // We evaluate the subscripts first, but only perform the write
        // after the RHS has run. It must not invalidate the checked place.
        if facts::local_path(lhs).is_none() && facts::changes(rhs, lhs) {
            return Err(pos.issue("E0103", "assignment may invalidate the indexed destination"));
        }
        let name = facts::root(lhs).unwrap();
        let whole = matches!(lhs.kind, E::Var(_));
        if push {
            let Type::List(item) = ty else {
                return Err(pos.error("push requires a mutable list"));
            };
            ty = *item;
        }
        let compound = matches!(op, Assignment::Add | Assignment::Subtract);
        // Indexed destinations must still be bounds-checked before the RHS.
        // If the RHS can overwrite the destination, keep the original snapshot.
        let append = op == Assignment::Add
            && ty.string()
            && facts::local_path(lhs).is_some()
            && !facts::changes(rhs, lhs);
        let v = if compound && !append {
            let mut old = Value::new("old".into(), ty.clone());
            if let (Some(k), Some(bounds)) = (key(lhs), old.range) {
                old.range = bounds.intersect(self.facts.bounds(&k)).or(Some(bounds));
            }
            let rhs_value = self.typed(env, rhs, &ty.base())?;
            let result = if op == Assignment::Add && ty.string() {
                Value::new(format!("concat(old, {})", rhs_value.code), ty.clone())
            } else if ty.numeric() {
                self.arithmetic(
                    pos,
                    if op == Assignment::Add { "+" } else { "-" },
                    old,
                    rhs_value,
                    false,
                )?
            } else {
                return Err(pos.error(format!("invalid compound assignment for {ty}")));
            };
            // Neither operand alone is a proof about the updated value.
            let computed = Expr {
                pos: pos.clone(),
                kind: E::Binary(
                    if op == Assignment::Add { "+" } else { "-" }.into(),
                    Box::new(lhs.clone()),
                    Box::new(rhs.clone()),
                ),
            };
            self.fit(&computed, result, &ty, None)?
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
            if whole {
                self.facts.add_index(name, v.index);
            }
            if let (Some(bounds), Some(path)) = (v.range, facts::path(lhs)) {
                self.facts.restrict(&path, bounds);
            }
        }
        if whole && !push {
            self.assume_binding(&ty, name, pos)?;
        }
        if whole
            && op == Assignment::Set
            && (number(rhs).is_some() || matches!(rhs.kind, E::List(_) | E::Str(_) | E::Bytes(_)))
        {
            self.facts.bind(name, &ty, rhs);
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

    fn postconditions(&mut self, env: &Env, value: Option<(&Expr, &Value)>) -> Result<String> {
        let mut checks = String::new();
        if self.f.ensures.is_empty() {
            return Ok(checks);
        }
        if self.f.strict {
            let saved = self.facts.clone();
            self.prove_outputs(value)?;
            self.facts = saved;
            return Ok(checks);
        }
        let mut params = env[..self.f.params.len()].to_vec();
        let saved = self.facts.clone();
        let mut vars = BTreeMap::new();
        if let Some((e, v)) = value {
            define(&mut params, &e.pos, "result", self.f.result.clone(), false)?;
            self.facts.bind("result", &self.f.result, e);
            self.facts.add_index("result", v.index.clone());
            if let Some(range) = v.range {
                self.facts.restrict("result", range);
            }
            vars.insert("result".into(), e);
        }
        for post in &self.f.ensures {
            let condition = self.typed(&params, post, &Type::Bool)?;
            let actual = facts::substitute(post, &vars)?;
            if self.facts.truth(&actual).or_else(|| self.facts.truth(post)) == Some(false) {
                return Err(post.pos.issue("E0501", "postcondition is false"));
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

    fn bind_pattern(&mut self, env: &mut Env, pos: &Pos, name: &str, ty: &Type) -> Result<()> {
        if name != "_" {
            define(env, pos, name, ty.clone(), false)?;
            self.facts.declare(name, ty);
            self.facts.declare_index(name, ty);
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

    fn block(&mut self, env: &mut Env, block: &Block, depth: usize) -> Result<(String, bool)> {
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
                S::Bind(mutable, name, ty, init) => {
                    self.types.validate(pos, ty)?;
                    self.validate_refinement(env, ty)?;
                    ty.validate_index(pos, env.iter().map(|l| (l.name.as_str(), &l.ty)))?;
                    if *mutable && self.types.resource(ty) {
                        return Err(pos.issue("E0705", "linear bindings require let"));
                    }
                    let value = self.typed(env, init, ty)?;
                    define(env, pos, name, ty.clone(), *mutable)?;
                    self.facts.bind(name, ty, init);
                    self.assume_binding(ty, name, pos)?;
                    self.assume_postconditions(init, Some(name))?;
                    self.facts.add_index(name, value.index);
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
                S::Call(expr) if matches!(expr.kind, E::Choice(..)) => {
                    let v = self.expr(env, expr, None)?;
                    if v.ty != Type::Void {
                        return Err(pos.error("expected void"));
                    }
                    writeln!(code, "{};", v.code).unwrap();
                }
                S::Call(expr) => {
                    let E::Call(name, args, _) = &expr.kind else {
                        return Err(pos.error("expected a call or assignment"));
                    };
                    let v = self.typed(env, expr, &Type::Void)?;
                    falls = name != "panic";
                    if name == "assert" {
                        self.assume_condition(&args[0].value, true)?;
                    }
                    self.assume_postconditions(expr, None)?;
                    writeln!(code, "{};", v.code).unwrap();
                }
                S::ReturnError(e) => {
                    let v = self.expr(env, e, None)?;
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
                    let v = self.expr(env, expr, Some(ty.storage()))?;
                    let success = self.facts.clone();
                    let (body, continues) = self.block(env, failure, depth)?;
                    if continues {
                        return Err(pos.issue("E0402", "let else must exit the current block"));
                    }
                    self.facts = success;
                    define(env, pos, name, ty.clone(), false)?;
                    let init = if v.ty.numeric() && ty.numeric() && v.ty.base() != ty.base() {
                        format!(
                            "match {}::try_from({}) {{ Ok(n)=>n, Err(_)=>{body} }}",
                            ty.rust(),
                            v.code
                        )
                    } else {
                        v.expect_base(pos, ty)?;
                        v.code
                    };
                    writeln!(code, "let v_{name}: {} = {init};", ty.rust()).unwrap();
                    for c in constraints::conditions(
                        ty,
                        &Expr {
                            pos: pos.clone(),
                            kind: E::Var(name.clone()),
                        },
                    )? {
                        let mut scope = env.clone();
                        scope.last_mut().unwrap().ty = ty.storage().clone();
                        let test = self.typed(&scope, &c, &Type::Bool)?;
                        writeln!(code, "if !({}) {body}", test.code).unwrap();
                    }
                    self.assume_binding(ty, name, pos)?;
                }
                S::Guard(name, ty, expr, failure) => {
                    let value = self.expr(env, expr, None)?;
                    let (pattern, payload) = self.checked_pattern(env, pos, &value.ty, ty)?;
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
                    let value = self.expr(env, expr, None)?;
                    let (pattern, payload) =
                        self.checked_pattern(env, &arm.pos, &value.ty, &arm.ty)?;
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
                            code.push_str(&self.postconditions(env, None)?);
                            writeln!(code, "return {};", self.success("()")).unwrap();
                        }
                        Some(e) if self.f.result != Type::Void => {
                            let mut v = self.typed(env, e, &self.f.result)?;
                            if self.f.name == "main" {
                                self.restrict(pos, &mut v, IntKind::U8.bounds())
                                    .map_err(|_| {
                                        pos.issue("E0101", "exit code must be in 0..=255")
                                    })?;
                            }
                            let checks = self.postconditions(env, Some((e, &v)))?;
                            writeln!(
                                code,
                                "{{ let v_result: {} = {}; {checks} return {}; }}",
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
                S::While(cond, body) => {
                    fn exits_expr(e: &Expr) -> bool {
                        let mut exits = false;
                        facts::visit_expr(e, &mut |v| {
                            if let E::Block(b) = &v.kind {
                                exits |= exits_early(b);
                            }
                        });
                        exits
                    }
                    fn exits_early(block: &Block) -> bool {
                        block.iter().any(|stmt| match &stmt.kind {
                            S::Break => true,
                            S::Bind(_, _, _, e)
                            | S::Unpack(_, e)
                            | S::Call(e)
                            | S::ReturnError(e)
                            | S::Return(Some(e)) => exits_expr(e),
                            S::Assign(a, _, b) => exits_expr(a) || exits_expr(b),
                            S::Guard(_, _, e, failure) => exits_expr(e) || exits_early(failure),
                            S::Select(e, cases) => {
                                exits_expr(e) || cases.iter().any(|c| exits_early(&c.action))
                            }
                            S::If(e, yes, no) => {
                                exits_expr(e) || exits_early(yes) || exits_early(no)
                            }
                            S::IfLet(e, arm, other) => {
                                exits_expr(e) || exits_early(&arm.body) || exits_early(other)
                            }
                            _ => false, // A nested loop owns its own breaks.
                        })
                    }
                    // A call on the left of && or || can change a later test
                    // even on the very first evaluation of the condition.
                    self.facts.forget_borrows(cond);
                    if self.facts.truth(cond) == Some(false) {
                        return Err(cond
                            .pos
                            .issue("E0402", "condition is always false on loop entry"));
                    }
                    self.facts.forget_writes(body);
                    let condition = self.condition(env, cond)?;
                    let after = self.facts.clone();
                    self.assume_condition(cond, true)?;
                    let (body_code, _) = self.block(env, body, depth + 1)?;
                    self.facts = after;
                    if !exits_early(body) {
                        self.assume_condition(cond, false)?;
                    }
                    writeln!(
                        code,
                        "'lp{next}: while ({condition}) {body_code}",
                        next = depth + 1
                    )
                    .unwrap();
                }
                S::For(index, item, start, end, inclusive, body) => {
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
                        let (a, b) =
                            if matches!(end.kind, E::Int(_)) && !matches!(start.kind, E::Int(_)) {
                                let a = self.integer_value(env, start)?;
                                let b = self.typed(env, end, &a.ty.base())?;
                                (a, b)
                            } else {
                                let b = self.integer_value(env, end)?;
                                let a = self.typed(env, start, &b.ty.base())?;
                                (a, b)
                            };
                        define(env, pos, item, b.ty.base(), false)?;
                        inner.declare(item, &b.ty.base());
                        inner.restrict(
                            item,
                            Interval {
                                lo: a.bounds().lo,
                                hi: if *inclusive {
                                    b.bounds().hi
                                } else {
                                    b.bounds().hi.prev()
                                },
                            },
                        );
                        if let Some(lo) = key(start).filter(|_| !facts::has_borrow(end)) {
                            inner.add(Key::Path(item.clone()), ">=", lo);
                        }
                        if let Some(hi) = key(end) {
                            inner.add(
                                Key::Path(item.clone()),
                                if *inclusive { "<=" } else { "<" },
                                hi,
                            );
                        }
                        format!(
                            "v_{item} in ({}){}({})",
                            a.code,
                            if *inclusive { "..=" } else { ".." },
                            b.code
                        )
                    } else {
                        let list = self.expr(env, start, None)?;
                        let (ty, iter) = match list.ty {
                            ref t if t.string() => (
                                Type::BYTE,
                                format!("({}).bytes().iter().copied()", list.code),
                            ),
                            Type::List(t) => (*t, format!("({}).iter().cloned()", list.code)),
                            _ => return Err(pos.error("for requires a list, bytes, str or range")),
                        };
                        inner.declare(item, &ty);
                        define(env, pos, item, ty, false)?;
                        if let Some(i) = index {
                            define(env, pos, i, Type::UINT64, false)?;
                            inner.declare(i, &Type::UINT64);
                            if let Some(hi) = length(start) {
                                inner.add(Key::Path(i.clone()), "<", hi);
                            }
                            format!("(v_{i}, v_{item}) in (0u64..).zip({iter})")
                        } else {
                            format!("v_{item} in {iter}")
                        }
                    };
                    inner.forget_writes(body);
                    self.facts.forget_writes(body);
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
        if f.test {
            code.push_str("#[test]\n");
            let entry = entry_call(&f.name, f.asynchronous);
            if !f.failures.is_empty() {
                let out = rust_id("out", &f.name);
                writeln!(
                    code,
                    "fn test_{}() {{ match {entry} {{ {out}::Done(()) => (),",
                    f.name,
                )
                .unwrap();
                for (_, ty) in &f.failures {
                    writeln!(
                        code,
                        "{out}::{}(_) => panic!(\"uncaught {ty}\"),",
                        rust_id("err", &ty.to_string())
                    )
                    .unwrap();
                }
                code.push_str("} }\n");
            } else if f.asynchronous {
                writeln!(code, "fn test_{}() {{ {entry} }}", f.name).unwrap();
            }
        }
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
            self.facts.declare_index(&p.name, &p.ty);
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
        if f.strict {
            self.strict_signature(&env)?;
        } else {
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
                define(&mut post_env, &f.pos, "result", f.result.clone(), false)?;
            }
            let entry = self.facts.clone();
            for post in &f.ensures {
                self.typed(&post_env, post, &Type::Bool)?;
                self.facts.assume(post, true);
            }
            self.facts = entry;
        }
        let (body, falls) = self.block(&mut env, &f.body, 0)?;
        if falls && f.result != Type::Void {
            return Err(f.pos.error(format!("'{}' can end without return", f.name)));
        }
        code.push_str(&body);
        if falls {
            code.push_str(&self.postconditions(&env, None)?);
            code.push_str(&self.success("()"));
        }
        code.push_str("}\n");
        Ok(code)
    }
}

// Nested calls can change the source of an earlier by-value argument.
// In that case proofs cannot rely on the identities of the current locals.
fn nested_loans(args: &[Arg]) -> bool {
    args.iter().any(|arg| match &arg.value.kind {
        E::Borrow(place) => facts::has_borrow(place),
        _ => facts::has_borrow(&arg.value),
    })
}

fn argument_order(
    pos: &Pos,
    name: &str,
    args: &[Arg],
    sig: &crate::types::Signature,
) -> Result<Vec<usize>> {
    labelled_order(pos, name, args, &sig.labels)
}

fn labelled_order(
    pos: &Pos,
    name: &str,
    args: &[Arg],
    labels: &[impl AsRef<str>],
) -> Result<Vec<usize>> {
    if args.len() != labels.len() {
        return Err(pos.issue(
            "E0102",
            format!(
                "'{name}' takes {} arguments, got {}",
                labels.len(),
                args.len()
            ),
        ));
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
        let i = labels
            .iter()
            .position(|l| l.as_ref() == label)
            .ok_or_else(|| {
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

fn entry_call(name: &str, asynchronous: bool) -> String {
    let function = rust_id("f", name);
    if asynchronous {
        format!("drive({function})")
    } else {
        format!("{function}()")
    }
}

pub fn compile(program: &crate::parser::Resolved, executable: bool) -> Result<String> {
    checked(program, executable).map(|(code, _)| code)
}

pub fn checked(program: &crate::parser::Resolved, executable: bool) -> Result<(String, Types)> {
    program
        .expand()
        .and_then(|(expanded, context)| check_instances(&expanded, &context, executable))
        .map_err(Errors::source_names)
}

fn check_instances(
    program: &Program,
    context: &effects::Context,
    executable: bool,
) -> Result<(String, Types)> {
    let mut types = Types::collect(program);
    constraints::prepare(&mut types, program)?;
    if executable && !types.signatures.contains_key("main") {
        return Err("expected fn main() with an integer result".into());
    }
    let mut code = String::from("#![allow(warnings)]\n");
    code.push_str(include_str!("runtime.rs"));
    if program.functions.iter().any(|f| f.asynchronous) {
        code.push_str(include_str!("async_runtime.rs"));
    }
    constraints::validate_declarations(program, &types, context)?;
    types.emit_records(&mut code);
    for (name, sig) in &types.signatures {
        if crate::frontend::symbolic(name) {
            continue;
        }
        effects::emit(&mut code, name, &sig.result, &sig.failures);
    }
    let mut errors = vec![];
    let mut valid = vec![];
    for (index, f) in program.functions.iter().enumerate() {
        if f.external {
            crate::ffi::emit(f, &mut code);
            continue;
        }
        if f.test {
            let failures = f
                .failures
                .iter()
                .map(|(_, n)| n.to_string())
                .collect::<Vec<_>>();
            effects::emit(&mut code, &f.name, &f.result, &failures);
        }
        let mut checker = Checker {
            types: &types,
            f,
            effects: Effects::new(context, f, index),
            in_attempt: false,
            in_group: false,
            checking_constraint: false,
            depth: 0,
            facts: Facts::default(),
        };
        for binding in &f.params {
            checker.validate_refinement(&vec![], &binding.ty)?;
        }
        checker.validate_refinement(&vec![], &f.result)?;
        match checker.function() {
            Ok(body) if !crate::frontend::symbolic(&f.name) => code.push_str(&body),
            Ok(_) => (),
            Err(e) => {
                errors.push(e.in_function(&f.name));
                continue;
            }
        }
        valid.push((f, checker.effects));
    }
    if errors.is_empty() {
        errors.extend(effects::validate(context, &valid));
    }
    for (f, effects) in valid {
        errors.extend(
            crate::frontend::flow::check(context, f, &types, &effects)
                .into_iter()
                .map(|e| e.in_function(&f.name)),
        );
    }
    if !errors.is_empty() {
        return Err(Errors::collect(errors));
    }
    if executable {
        let entry = entry_call("main", types.signatures["main"].asynchronous);
        writeln!(
            code,
            "fn main() {{ install_panic_reporter(); std::process::exit({entry} as i32); }}"
        )
        .unwrap();
    }
    Ok((code, types))
}
