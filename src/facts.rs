//! Stable paths include fields and constant subscripts. A write invalidates
//! relations about the affected path and all its possible descendants.
use crate::ast::*;
use crate::integer::{Int, IntKind, Interval};
use std::collections::{BTreeMap, BTreeSet};
use Expression as E;
use Statement as S;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Key {
    Num(Int),
    Path(String),
    Len(String),
    Offset(Box<Key>, Int),
    Remainder(Box<Key>, Int),
    Logical(String, Box<Key>, Box<Key>),
}
use Key::*;

impl Key {
    fn depends_on(&self, name: &str) -> bool {
        match self {
            Path(p) | Len(p) => p.strip_prefix(name).is_some_and(|tail| {
                tail.is_empty() || tail.starts_with(['.', '[']) || name.ends_with('[')
            }),
            Offset(k, _) | Remainder(k, _) => k.depends_on(name),
            Logical(_, a, b) => a.depends_on(name) || b.depends_on(name),
            Num(_) => false,
        }
    }

    fn uses_length(&self, name: &str) -> bool {
        match self {
            Len(path) => path == name,
            Offset(base, _) | Remainder(base, _) => base.uses_length(name),
            Logical(_, a, b) => a.uses_length(name) || b.uses_length(name),
            _ => false,
        }
    }

    pub fn last_index(&self) -> Self {
        match self {
            Num(n) => Num(n.prev()),
            _ => Offset(Box::new(self.clone()), Int::NEG_ONE),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct IndexFact {
    pub kind: IndexKind,
    pub length: Key,
}

pub fn local_path(e: &Expr) -> Option<String> {
    path(e).filter(|p| !p.contains('['))
}

pub fn path(e: &Expr) -> Option<String> {
    match &e.kind {
        E::Var(n) => Some(n.clone()),
        E::Field(base, key) => Some(format!("{}.{key}", path(base)?)),
        E::Index(base, i) => Some(format!("{}[{}]", path(base)?, number(i)?)),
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
        E::Call(n, args, CallMode::PLAIN) if n == "bytes" && args.len() == 1 => {
            length(&args[0].value)
        }
        E::Str(s) | E::Bytes(s) => Some(Num(Int::from(s.len() as u128))),
        E::List(xs) => Some(Num(Int::from(xs.len() as u128))),
        _ => path(e).map(Len),
    }
}

pub fn visit_expr(e: &Expr, visit: &mut impl FnMut(&Expr)) {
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
        E::Call(_, args, _) => args.iter().for_each(|arg| visit_expr(&arg.value, visit)),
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
        if let E::Block(body) = &expr.kind {
            writes(body, visit);
        }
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

pub fn changes(e: &Expr, base: &Expr) -> bool {
    let mut changed = false;
    borrows(e, &mut |p| {
        if let Some(name) = root(p) {
            changed |= root(base) == Some(name) || length(base).is_some_and(|k| k.depends_on(name));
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
            S::Unpack(_, e)
            | S::Bind(_, _, _, e)
            | S::Call(e)
            | S::Return(Some(e))
            | S::ReturnError(e) => borrows(e, visit),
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
            S::IfLet(cond, Arm { body: yes, .. }, no) | S::If(cond, yes, no) => {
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
        E::Bool(b) => Some(Num(Int::from(*b as u128))),
        E::Byte(b) => Some(Num(Int::from(*b as u128))),
        E::Call(n, args, CallMode::PLAIN) if n == "len" && args.len() == 1 => {
            length(&args[0].value)
        }
        E::Call(n, args, CallMode::PLAIN) if IntKind::parse(n).is_some() && args.len() == 1 => {
            key(&args[0].value)
        }
        E::Unary(op, x) if op == "-" => Some(Num(number(x)?.negated())),
        E::Binary(op, a, b) => {
            let (base, b) = (key(a)?, number(b)?);
            let Num(a) = base else {
                let delta = match op.as_str() {
                    "+" => b,
                    "-" => b.negated(),
                    "%" if b != Int::ZERO => return Some(Remainder(Box::new(base), b)),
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

// Record a disjunction as a single fact without deriving combinations.
fn logical_key(e: &Expr) -> Option<Key> {
    if let Some(k) = key(e) {
        return Some(k);
    }
    match &e.kind {
        E::Binary(op, a, b) => Some(Logical(
            op.clone(),
            Box::new(logical_key(a)?),
            Box::new(logical_key(b)?),
        )),
        E::Unary(op, a) => Some(Logical(
            op.clone(),
            Box::new(logical_key(a)?),
            Box::new(Num(Int::ZERO)),
        )),
        _ => None,
    }
}

pub fn number(e: &Expr) -> Option<Int> {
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
        let Some(name) = path(target) else {
            return self.write(target);
        };
        let len = Len(name.clone());
        let old = self.bounds(&len);
        let kept: Vec<_> = self
            .0
            .iter()
            .filter(|(a, op, b)| {
                *b == len && matches!(op.as_str(), "<" | "<=" | "==") && !a.depends_on(&name)
            })
            .map(|(a, _, _)| a.clone())
            .collect();
        self.0
            .retain(|(a, _, b)| !a.uses_length(&name) && !b.uses_length(&name));
        self.add(len.clone(), ">=", Num(old.lo.next()));
        self.add(len.clone(), "<=", Num(old.hi.next()));
        for k in kept {
            self.add(k, "<", len.clone());
        }
    }

    pub fn write(&mut self, target: &Expr) {
        // A dynamic subscript may alias any element, but never changes
        // the length of its parent. Constant projections are disjoint.
        let mut place = target;
        loop {
            if let Some(p) = path(place) {
                self.forget(&p);
                return;
            }
            match &place.kind {
                E::Field(base, _) => place = base,
                E::Index(base, _) => {
                    if let Some(p) = path(base) {
                        self.forget(&format!("{p}["));
                        return;
                    }
                    place = base;
                }
                _ => return,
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
            let end = Offset(Box::new(key.clone()), Int::ONE);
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
        if let E::Call(n, args, CallMode::PLAIN) = &value.kind {
            if n == "find_byte" {
                self.add(Path(name.into()), ">=", Num(Int::NEG_ONE));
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
        if ty.indexable() || matches!(ty, Type::Record(_)) {
            self.bind_lengths(name, value);
        }
    }

    // Record the lengths in a value snapshot, including literal rows and
    // fields. A later write to the original must not affect the snapshot.
    fn bind_lengths(&mut self, name: &str, value: &Expr) {
        if let Some(k) = length(value) {
            self.add(Len(name.into()), "==", k);
        }
        // A later initializer can mutate a local copied by an earlier one.
        if has_borrow(value) {
            return;
        }
        match &value.kind {
            E::New(_, fields) => {
                for (field, item) in fields {
                    self.bind_lengths(&format!("{name}.{field}"), item);
                }
            }
            E::List(items) => {
                for (i, item) in items.iter().enumerate() {
                    if matches!(item.kind, E::List(_) | E::New(..) | E::Str(_) | E::Bytes(_)) {
                        self.bind_lengths(&format!("{name}[{i}]"), item);
                    }
                }
            }
            _ => {
                if let Some(src) = path(value) {
                    let lengths: BTreeSet<_> = self
                        .0
                        .iter()
                        .filter_map(|(a, _, _)| {
                            let Len(p) = a else { return None };
                            let tail = p.strip_prefix(&src)?;
                            tail.starts_with(['.', '['])
                                .then(|| (format!("{name}{tail}"), a.clone()))
                        })
                        .collect();
                    for (dest, source) in lengths {
                        self.add(Len(dest), "==", source);
                    }
                }
            }
        }
    }

    pub fn bounds(&self, k: &Key) -> Interval {
        if let Num(n) = k {
            return Interval::point(*n);
        }
        let (mut lo, mut hi) = match k {
            Len(_) => (Int::ZERO, Int::from(u64::MAX as u128)),
            Offset(base, delta) => {
                let Interval { lo: l, hi: h } = self.bounds(base);
                (l.saturating_add(*delta), h.saturating_add(*delta))
            }
            _ => (Int::MIN, Int::MAX),
        };
        // Only visit the contiguous range of facts for this key.
        for (a, op, b) in self.0.range((k.clone(), String::new(), Num(Int::MIN))..) {
            if a != k {
                break;
            }
            if let Num(n) = *b {
                match op.as_str() {
                    "==" => {
                        lo = lo.max(n);
                        hi = hi.min(n);
                    }
                    ">" => lo = lo.max(n.next()),
                    ">=" => lo = lo.max(n),
                    "<" => hi = hi.min(n.prev()),
                    "<=" => hi = hi.min(n),
                    _ => {}
                }
            }
        }
        if self.has(k, "!=", &Num(lo)) {
            lo = lo.next();
        }
        if self.has(k, "!=", &Num(hi)) {
            hi = hi.prev();
        }
        Interval { lo, hi }
    }

    fn has(&self, a: &Key, op: &str, b: &Key) -> bool {
        self.0.contains(&(a.clone(), op.to_string(), b.clone()))
    }

    pub fn proves(&self, a: &Key, op: &str, b: &Key) -> bool {
        if let Offset(base, delta) = a {
            if *delta < Int::ZERO && matches!(op, "<" | "<=") && self.proves(base, "<=", b) {
                return true;
            }
            if *delta == Int::ONE && op == "<=" && self.proves(base, "<", b) {
                return true;
            }
        }
        if let Offset(base, delta) = b {
            if *delta > Int::ZERO && matches!(op, "<" | "<=") && self.proves(a, "<=", base) {
                return true;
            }
            if *delta == Int::NEG_ONE && op == "<=" && self.proves(a, "<", base) {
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

    // Follow stable inequalities such as i < n and n == len(xs).
    // A strict goal requires at least one strict edge.
    pub fn ordered(&self, a: &Key, op: &str, b: &Key) -> bool {
        if self.proves(a, op, b) {
            return true;
        }
        let mut work = vec![(a, op == "<=")];
        let mut seen = BTreeSet::new();
        while let Some((from, enough)) = work.pop() {
            if !seen.insert((from, enough)) {
                continue;
            }
            for (left, relation, right) in &self.0 {
                if left != from || !matches!(relation.as_str(), "<" | "<=" | "==") {
                    continue;
                }
                let enough = enough || relation == "<";
                if right == b && enough {
                    return true;
                }
                if matches!(right, Offset(..))
                    && self.proves(right, if enough { "<=" } else { "<" }, b)
                {
                    return true;
                }
                if !matches!(right, Num(_)) {
                    work.push((right, enough));
                }
            }
        }
        false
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
                if let Some(k) = logical_key(e) {
                    if self.has(&k, "==", &Num(Int::from(decisive as u128))) {
                        return Some(decisive);
                    }
                }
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
            _ => self.compare(key(e), "==", Some(Num(Int::ONE))),
        }
    }

    pub fn assume(&mut self, e: &Expr, value: bool) {
        match &e.kind {
            E::Unary(op, a) if op == "!" => self.assume(a, !value),
            E::Binary(op, _, _) if (op == "||" && value) || (op == "&&" && !value) => {
                if let Some(k) = logical_key(e) {
                    self.add(k, "==", Num(Int::from(value as u128)));
                }
            }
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
                    self.add(Path(p), "==", Num(Int::from(value as u128)));
                }
            }
        }
    }
}

// Contract syntax deliberately excludes arbitrary calls and mutable expressions.
pub fn substitute(e: &Expr, values: &BTreeMap<String, &Expr>) -> Result<Expr> {
    replace(e, values, false)
}

pub fn replace(e: &Expr, values: &BTreeMap<String, &Expr>, strict: bool) -> Result<Expr> {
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
        E::Field(a, _) | E::Unary(_, a) => **a = replace(a, values, strict)?,
        E::Binary(op, a, b)
            if strict
                || matches!(
                    op.as_str(),
                    "==" | "!=" | "<" | ">" | "<=" | ">=" | "&&" | "||"
                ) =>
        {
            **a = replace(a, values, strict)?;
            **b = replace(b, values, strict)?;
        }
        E::Call(n, args, CallMode::PLAIN) if strict || (n == "len" && args.len() == 1) => {
            for arg in args {
                arg.value = replace(&arg.value, values, strict)?;
            }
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
