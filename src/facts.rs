//! Facts are about stable local paths only. Calls and indexed loads are never
//! treated as repeatable. Writes invalidate all relations mentioning their root.
use crate::ast::*;
use crate::integer::{IntKind, Interval};
use std::collections::{BTreeMap, BTreeSet};
use Expression as E;
use Statement as S;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Key {
    Num(i128),
    Path(String),
    Len(String),
    Offset(Box<Key>, i128),
}
use Key::*;

impl Key {
    fn depends_on(&self, name: &str) -> bool {
        match self {
            Path(p) | Len(p) => p.split('.').next() == Some(name),
            Offset(k, _) => k.depends_on(name),
            Num(_) => false,
        }
    }

    pub fn last_index(&self) -> Self {
        match self {
            Num(n) => Num(n - 1),
            _ => Offset(Box::new(self.clone()), -1),
        }
    }
}

#[derive(Clone)]
pub struct IndexFact {
    pub kind: IndexKind,
    pub length: Key,
}

pub fn path(e: &Expr) -> Option<String> {
    match &e.kind {
        E::Var(n) => Some(n.clone()),
        E::Field(base, key) => Some(format!("{}.{key}", path(base)?)),
        _ => None,
    }
}

pub fn root(e: &Expr) -> Option<&str> {
    match &e.kind {
        E::Var(n) => Some(n),
        E::Field(b, _) | E::Index(b, _) => root(b),
        _ => None,
    }
}

pub fn length(e: &Expr) -> Option<Key> {
    match &e.kind {
        E::Borrow(place) => length(place),
        E::Str(s) | E::Bytes(s) => Some(Num(s.len() as i128)),
        E::List(xs) => Some(Num(xs.len() as i128)),
        _ => path(e).map(Len),
    }
}

fn visit_expr(e: &Expr, visit: &mut impl FnMut(&Expr)) {
    visit(e);
    match &e.kind {
        E::Field(a, _) | E::Unary(_, a) | E::Move(a) | E::Borrow(a) => visit_expr(a, visit),
        E::Index(a, b) | E::Binary(_, a, b) => {
            visit_expr(a, visit);
            visit_expr(b, visit);
        }
        E::Choice(value, cases) => {
            visit_expr(value, visit);
            for case in cases {
                visit_expr(&case.action, visit);
            }
        }
        E::Slice(base, start, end, _) => {
            visit_expr(base, visit);
            for e in start.iter().chain(end) {
                visit_expr(e, visit);
            }
        }
        E::Call(_, _, args, _) => args.iter().for_each(|arg| visit_expr(&arg.value, visit)),
        E::List(items) => items.iter().for_each(|item| visit_expr(item, visit)),
        E::New(_, fields) => fields
            .iter()
            .for_each(|(_, value)| visit_expr(value, visit)),
        _ => {}
    }
}

// A call can change a borrowed place even in a condition, an index or a
// nested argument. Its projections may themselves contain calls.
fn borrows(e: &Expr, visit: &mut impl FnMut(&Expr)) {
    visit_expr(e, &mut |expr| {
        if let E::Borrow(place) = &expr.kind {
            visit(place);
        }
    });
}

// An argument passed by value is a snapshot. It cannot be substituted
// for a current local if another argument lends that local to the callee.
pub fn snapshot(e: &Expr, args: &[Arg]) -> bool {
    if matches!(e.kind, E::Borrow(_)) {
        return false;
    }
    let mut changed = false;
    visit_expr(e, &mut |expr| {
        if let E::Var(name) = &expr.kind {
            changed |= args
                .iter()
                .any(|a| matches!(&a.value.kind, E::Borrow(place) if root(place)==Some(name)));
        }
    });
    changed
}

pub fn has_borrow(e: &Expr) -> bool {
    let mut found = false;
    borrows(e, &mut |_| found = true);
    found
}

pub fn writes(block: &Block, visit: &mut impl FnMut(&Expr)) {
    for stmt in block {
        match &stmt.kind {
            S::Assign(place, _, e) => {
                borrows(place, visit);
                borrows(e, visit);
                visit(place);
            }
            S::Bind(_, _, _, e) | S::Call(e) | S::Return(Some(e)) | S::Throw(e) => {
                borrows(e, visit)
            }
            S::Guard(_, _, value, failure) => {
                borrows(value, visit);
                writes(failure, visit);
            }
            S::Select(value, cases) => {
                borrows(value, visit);
                for case in cases {
                    writes(&case.action, visit);
                }
            }
            S::Try(body, catches) => {
                writes(body, visit);
                for c in catches {
                    writes(&c.body, visit);
                }
            }
            S::Match(expr, arms, fallback) => {
                borrows(expr, visit);
                if let Some(body) = fallback {
                    writes(body, visit);
                }
                for arm in arms {
                    writes(&arm.body, visit);
                }
            }
            S::If(cond, yes, no) => {
                borrows(cond, visit);
                writes(yes, visit);
                writes(no, visit);
            }
            S::While(cond, body) => {
                borrows(cond, visit);
                writes(body, visit);
            }
            S::For(_, _, start, end, _, body) => {
                borrows(start, visit);
                if let Some(end) = end {
                    borrows(end, visit);
                }
                writes(body, visit);
            }
            S::Return(None) | S::Break | S::Continue => {}
        }
    }
}

pub fn key(e: &Expr) -> Option<Key> {
    match &e.kind {
        // Substitution in a postcondition can expose a freshly constructed
        // record. Only reuse fields whose initializer itself has a stable key.
        E::Field(base, name) => match &base.kind {
            E::New(_, fields) => key(&fields.iter().find(|(n, _)| n == name)?.1),
            _ => path(e).map(Path),
        },
        E::Int(n) | E::Constant(_, n) => Some(Num(*n)),
        E::Bool(b) => Some(Num(*b as i128)),
        E::Byte(b) => Some(Num(*b as i128)),
        E::Call(n, _, args, CallMode::PLAIN) if n == "len" && args.len() == 1 => {
            length(&args[0].value)
        }
        E::Call(n, _, args, CallMode::PLAIN) if IntKind::parse(n).is_some() && args.len() == 1 => {
            key(&args[0].value)
        }
        E::Unary(op, x) if op == "-" => number(x)?.checked_neg().map(Num),
        E::Binary(op, a, b) => {
            let (base, b) = (key(a)?, number(b)?);
            let Num(a) = base else {
                let delta = match op.as_str() {
                    "+" => b,
                    "-" => b.checked_neg()?,
                    _ => return None,
                };
                return Some(Offset(Box::new(base), delta));
            };
            match op.as_str() {
                "+" => a.checked_add(b),
                "-" => a.checked_sub(b),
                "*" => a.checked_mul(b),
                "/" => a.checked_div(b),
                "%" => a.checked_rem(b),
                _ => None,
            }
            .map(Num)
        }
        _ => path(e).map(Path),
    }
}

pub fn number(e: &Expr) -> Option<i128> {
    match key(e)? {
        Num(n) => Some(n),
        _ => None,
    }
}

fn reverse(op: &str) -> &str {
    match op {
        ">" => "<",
        ">=" => "<=",
        "<" => ">",
        "<=" => ">=",
        _ => op,
    }
}
fn negate(op: &str) -> &str {
    match op {
        ">" => "<=",
        ">=" => "<",
        "<" => ">=",
        "<=" => ">",
        "==" => "!=",
        _ => "==",
    }
}

#[derive(Default, Clone, PartialEq, Eq)]
pub struct Facts(BTreeSet<(Key, String, Key)>);

impl Facts {
    pub fn intersect(&mut self, other: &Self) {
        self.0.retain(|r| other.0.contains(r));
    }

    pub fn forget(&mut self, name: &str) {
        self.0
            .retain(|(a, _, b)| !a.depends_on(name) && !b.depends_on(name));
    }

    // Appending preserves existing indices, but invalidates the old last
    // index's equality with len(xs) - 1. The previous end is now in bounds.
    pub fn append(&mut self, target: &Expr) {
        let E::Var(name) = &target.kind else {
            return self.write(target);
        };
        let len = Len(name.clone());
        let kept: Vec<_> = self
            .0
            .iter()
            .filter(|(a, op, b)| {
                *b == len && matches!(op.as_str(), "<" | "<=" | "==") && !a.depends_on(name)
            })
            .map(|(a, _, _)| a.clone())
            .collect();
        self.forget(name);
        self.add(Num(0), "<", len.clone());
        for k in kept {
            self.add(k, "<", len.clone());
        }
    }

    pub fn write(&mut self, target: &Expr) {
        // Facts never refer to indexed values. Mutating an element cannot
        // change the length of the outer snapshot or its unindexed siblings.
        if path(target).is_some() {
            if let Some(n) = root(target) {
                self.forget(n);
            }
        }
    }

    pub fn forget_writes(&mut self, block: &Block) {
        writes(block, &mut |place| self.write(place));
    }

    pub fn forget_borrows(&mut self, e: &Expr) {
        borrows(e, &mut |place| self.write(place));
    }

    pub fn add(&mut self, a: Key, op: &str, b: Key) {
        // Capture numeric consequences while both operands' bounds are known.
        // For example, x < y with y: int8 implies x <= 126.
        if !matches!(a, Num(_)) && !matches!(b, Num(_)) && op != "!=" {
            let left = self.bounds(&a);
            let right = self.bounds(&b);
            for (key, relation, range) in [(&a, op, right), (&b, reverse(op), left)] {
                match relation {
                    "<" | "<=" => self.add(key.clone(), relation, Num(range.hi)),
                    ">" | ">=" => self.add(key.clone(), relation, Num(range.lo)),
                    "==" => {
                        self.add(key.clone(), ">=", Num(range.lo));
                        self.add(key.clone(), "<=", Num(range.hi));
                    }
                    _ => unreachable!(),
                }
            }
        }
        self.0.insert((a.clone(), op.into(), b.clone()));
        self.0.insert((b, reverse(op).into(), a));
    }

    pub fn declare(&mut self, name: &str, ty: &Type) {
        if let Some(range) = ty.bounds() {
            self.restrict(name, range);
        }
    }

    // Install the relation only when the value was checked. Reading its
    // declared type again must not revive it after a collection replacement.
    pub fn add_index(&mut self, name: &str, index: Option<IndexFact>) {
        if let Some(IndexFact { kind, length }) = index {
            let key = Path(name.into());
            if kind == IndexKind::Offset {
                self.add(key, "<=", length);
                return;
            }
            self.add(key.clone(), "<", length.clone());
            let end = Offset(Box::new(key.clone()), 1);
            if kind == IndexKind::LastIndex {
                self.add(key, "==", length.last_index());
                self.add(end, "==", length);
            } else {
                self.add(end, "<=", length);
            }
        }
    }

    pub fn index_fact(&self, key: &Key, source: &str) -> Option<IndexFact> {
        let length = Len(source.into());
        if !self.has(key, "<", &length) {
            return self.has(key, "<=", &length).then_some(IndexFact {
                kind: IndexKind::Offset,
                length,
            });
        }
        let kind = if self.has(key, "==", &length.last_index()) {
            IndexKind::LastIndex
        } else {
            IndexKind::Index
        };
        Some(IndexFact { kind, length })
    }

    pub fn declare_index(&mut self, name: &str, ty: &Type) {
        if let Type::Index(kind, source) = ty {
            self.add_index(
                name,
                Some(IndexFact {
                    kind: *kind,
                    length: Len(source.clone()),
                }),
            );
        }
    }

    pub fn restrict(&mut self, name: &str, range: Interval) {
        self.add(Path(name.into()), ">=", Num(range.lo));
        self.add(Path(name.into()), "<=", Num(range.hi));
    }

    pub fn bind(&mut self, name: &str, ty: &Type, value: &Expr) {
        self.declare(name, ty);
        // A failed search returns -1, which is also strictly below the
        // length. The caller still has to prove nonnegativity before indexing.
        if let E::Call(n, _, args, CallMode::PLAIN) = &value.kind {
            if n == "find_byte" {
                self.add(Path(name.into()), ">=", Num(-1));
                if let Some(len) = args
                    .iter()
                    .find(|a| a.label.as_deref() == Some("data"))
                    .and_then(|a| length(&a.value))
                    .filter(|_| !has_borrow(value))
                {
                    self.add(Path(name.into()), "<", len);
                }
            }
        }
        if let Some(k) = key(value) {
            self.add(Path(name.into()), "==", k);
        }
        if ty.string() || matches!(ty, Type::List(_)) {
            if let Some(k) = length(value) {
                self.add(Len(name.into()), "==", k);
            }
        }
    }

    pub fn bounds(&self, k: &Key) -> Interval {
        if let Num(n) = k {
            return Interval::point(*n);
        }
        let (mut lo, mut hi) = match k {
            Len(_) => (0, u64::MAX as i128),
            Offset(base, delta) => {
                let Interval { lo: l, hi: h } = self.bounds(base);
                (l.saturating_add(*delta), h.saturating_add(*delta))
            }
            _ => (i64::MIN as i128, u64::MAX as i128),
        };
        for (a, op, b) in &self.0 {
            if a != k {
                continue;
            }
            if let Num(n) = *b {
                match op.as_str() {
                    "==" => {
                        lo = lo.max(n);
                        hi = hi.min(n);
                    }
                    ">" => lo = lo.max(n.saturating_add(1)),
                    ">=" => lo = lo.max(n),
                    "<" => hi = hi.min(n.saturating_sub(1)),
                    "<=" => hi = hi.min(n),
                    _ => {}
                }
            }
        }
        if self.has(k, "!=", &Num(lo)) {
            lo = lo.saturating_add(1);
        }
        if self.has(k, "!=", &Num(hi)) {
            hi = hi.saturating_sub(1);
        }
        Interval { lo, hi }
    }

    fn has(&self, a: &Key, op: &str, b: &Key) -> bool {
        self.0.contains(&(a.clone(), op.to_string(), b.clone()))
    }

    pub fn proves(&self, a: &Key, op: &str, b: &Key) -> bool {
        if let Offset(base, delta) = a {
            if *delta < 0 && matches!(op, "<" | "<=") && self.proves(base, "<=", b) {
                return true;
            }
            if *delta == 1 && op == "<=" && self.proves(base, "<", b) {
                return true;
            }
        }
        if let Offset(base, delta) = b {
            if *delta > 0 && matches!(op, "<" | "<=") && self.proves(a, "<=", base) {
                return true;
            }
            if *delta == -1 && op == "<=" && self.proves(a, "<", base) {
                return true;
            }
        }
        if self.has(a, op, b) {
            return true;
        }
        let Interval { lo: al, hi: ah } = self.bounds(a);
        let Interval { lo: bl, hi: bh } = self.bounds(b);
        match op {
            "<" => ah < bl || (self.has(a, "<=", b) && self.has(a, "!=", b)),
            "<=" => ah <= bl || a == b || self.has(a, "<", b) || self.has(a, "==", b),
            ">" | ">=" => self.proves(b, reverse(op), a),
            "==" => a == b || (al == ah && bl == bh && al == bl),
            "!=" => ah < bl || bh < al || self.has(a, "<", b) || self.has(a, ">", b),
            _ => false,
        }
    }

    pub fn compare(&self, a: Option<Key>, op: &str, b: Option<Key>) -> Option<bool> {
        let (a, b) = (a?, b?);
        if self.proves(&a, op, &b) {
            Some(true)
        } else if self.proves(&a, negate(op), &b) {
            Some(false)
        } else {
            None
        }
    }

    pub fn truth(&self, e: &Expr) -> Option<bool> {
        match &e.kind {
            E::Unary(op, a) if op == "!" => Some(!self.truth(a)?),
            E::Binary(op, a, b) if op == "&&" || op == "||" => {
                let decisive = op == "||";
                match (self.truth(a), self.truth(b)) {
                    (Some(x), _) if x == decisive => Some(x),
                    (_, Some(y)) if y == decisive => Some(y),
                    (Some(x), Some(_)) => Some(x),
                    _ => None,
                }
            }
            E::Binary(op, a, b) if matches!(op.as_str(), "==" | "!=" | "<" | ">" | "<=" | ">=") => {
                if let (E::Str(x) | E::Bytes(x), E::Str(y) | E::Bytes(y)) = (&a.kind, &b.kind) {
                    return Some((x == y) == (op == "=="));
                }
                self.compare(key(a), op, key(b))
            }
            _ => self.compare(key(e), "==", Some(Num(1))),
        }
    }

    pub fn assume(&mut self, e: &Expr, value: bool) {
        match &e.kind {
            E::Unary(op, a) if op == "!" => self.assume(a, !value),
            E::Binary(op, a, b) if (op == "&&" && value) || (op == "||" && !value) => {
                self.assume(a, value);
                self.forget_borrows(b);
                self.assume(b, value);
            }
            E::Binary(op, a, b) if matches!(op.as_str(), "==" | "!=" | "<" | ">" | "<=" | ">=") => {
                if let E::Bool(b) = b.kind {
                    self.assume(a, (op == "==") == (value == b));
                } else if let E::Bool(a) = a.kind {
                    self.assume(b, (op == "==") == (value == a));
                } else if let (Some(x), Some(y)) = (key(a), key(b)) {
                    self.add(x, if value { op } else { negate(op) }, y);
                }
            }
            _ => {
                if let Some(p) = path(e) {
                    self.add(Path(p), "==", Num(value as i128));
                }
            }
        }
    }
}

// Contract syntax deliberately excludes arbitrary calls and mutable expressions.
pub fn substitute(e: &Expr, values: &BTreeMap<String, &Expr>) -> Result<Expr> {
    let mut out = e.clone();
    match &mut out.kind {
        E::Var(name) => {
            if let Some(v) = values.get(name) {
                if let E::Move(place) | E::Borrow(place) = &v.kind {
                    return Ok(*place.clone());
                }
                return Ok((*v).clone());
            }
        }
        E::Field(a, _) | E::Unary(_, a) => **a = substitute(a, values)?,
        E::Binary(op, a, b)
            if matches!(
                op.as_str(),
                "==" | "!=" | "<" | ">" | "<=" | ">=" | "&&" | "||"
            ) =>
        {
            **a = substitute(a, values)?;
            **b = substitute(b, values)?;
        }
        E::Call(n, _, args, CallMode::PLAIN) if n == "len" && args.len() == 1 => {
            args[0].value = substitute(&args[0].value, values)?;
        }
        E::Int(_) | E::Constant(..) | E::Byte(_) | E::Bool(_) | E::Str(_) | E::Bytes(_) => {}
        _ => {
            return Err(e.pos.issue(
                "E0501",
                "contracts allow only values, fields, len and comparisons",
            ))
        }
    }
    Ok(out)
}
