//! Backwards liveness. A write must reach a read on some path, including
//! jumps to a handler before a later assignment on the normal path.
use crate::ast::*;
use crate::exceptions::Routes;
use crate::facts::{local_path as path, root, writes};
use crate::types::Types;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Default, PartialEq, Eq)]
struct Live {
    reads: BTreeSet<String>,
    mutations: BTreeSet<String>,
}

fn part_of(p: &str, base: &str) -> bool {
    p == base || p.strip_prefix(base).is_some_and(|s| s.starts_with('.'))
}

impl Live {
    fn read_bound(&mut self, ty: &Type) {
        if let Some(name) = ty.index_source() {
            self.reads.insert(name.into());
        }
    }

    fn branch(&mut self, other: &Self) {
        self.reads.extend(other.reads.iter().cloned());
        self.mutations.extend(other.mutations.iter().cloned());
    }
    fn used(&self, name: &str) -> bool {
        self.reads
            .iter()
            .any(|r| part_of(r, name) || part_of(name, r))
    }
    fn kill(&mut self, name: &str) {
        self.reads.retain(|r| !part_of(r, name));
    }
}

struct Analysis<'a> {
    types: &'a Types,
    routes: &'a Routes,
    outputs: Live,
    loops: Vec<(Live, Live)>,
    handlers: BTreeMap<Pos, Live>,
    errors: Vec<Errors>,
    index_sources: BTreeMap<String, String>,
}

impl Analysis<'_> {
    fn exceptional(&self, live: &mut Live, pos: &Pos) {
        for target in self.routes.handlers(pos) {
            live.branch(&self.handlers[target]);
        }
    }

    fn expr(&mut self, live: &mut Live, e: &Expr) {
        use Expression::*;
        if let Some(p) = path(e) {
            live.reads.insert(p);
            return;
        }
        match &e.kind {
            Slice(base, start, end, _) => {
                self.expr(live, base);
                for bound in start.iter().chain(end) {
                    self.expr(live, bound);
                }
            }
            Block(body) => *live = self.block(body, live.clone()),
            Choice(value, cases) => {
                for case in cases {
                    let mut branch = if matches!(case.action.kind, Expression::Block(_)) {
                        live.clone()
                    } else {
                        Live::default()
                    };
                    self.expr(&mut branch, &case.action);
                    self.pattern(&mut branch, &case.pos, &case.selector);
                    live.branch(&branch);
                }
                self.expr(live, value);
            }
            List(xs) => {
                for x in xs {
                    self.expr(live, x);
                }
            }
            New(_, fields) => {
                for (_, x) in fields {
                    self.expr(live, x);
                }
            }
            Call(_, args, _) => {
                self.exceptional(live, &e.pos);
                if self.routes.escapes.contains(&e.pos) {
                    live.branch(&self.outputs);
                }
                for a in args {
                    self.expr(live, &a.value);
                }
            }
            Borrow(x) => {
                live.mutations.insert(root(x).unwrap().into());
                self.expr(live, x);
            }
            Field(x, _) | Unary(_, x) | Move(x) => self.expr(live, x),
            Binary(_, x, y) | Index(x, y) => {
                self.expr(live, x);
                self.expr(live, y);
            }
            _ => {}
        }
    }

    fn pattern(&mut self, live: &mut Live, pos: &Pos, pattern: &Selector) {
        match pattern {
            Selector::Product(items) => {
                for p in items {
                    self.pattern(live, pos, p);
                }
            }
            Selector::Variant(n, _) | Selector::Capture(n) if n != "_" => {
                self.binding(live, pos, n, "match binding", false, None)
            }
            _ => {}
        }
    }

    fn binding(
        &mut self,
        live: &mut Live,
        pos: &Pos,
        name: &str,
        kind: &str,
        mutable: bool,
        ty: Option<&Type>,
    ) {
        // The forward pass checks linear bindings on every normal exit.
        // Unwinding consumes their owners even without a source-level read.
        if ty.is_some_and(|t| self.types.resource(t)) {
            live.mutations.remove(name);
            live.kill(name);
            return;
        }
        let output = matches!(ty, Some(Type::Borrow(_))) && live.mutations.contains(name);
        if !live.used(name) && !output {
            let message = if live.mutations.contains(name) {
                format!("unread initial value of '{name}'")
            } else {
                format!("unused {kind} '{name}'")
            };
            self.errors.push(pos.issue("E0401", message));
        } else if mutable && !live.mutations.contains(name) {
            self.errors.push(pos.issue(
                "E0401",
                format!("variable '{name}' never modified, use let"),
            ));
        }
        live.mutations.remove(name);
        live.kill(name);
    }

    fn block(&mut self, block: &Block, mut live: Live) -> Live {
        use Statement::*;
        // A reassignment to a dependent index reads the current collection
        // length, even when the right hand side never names the collection.
        for stmt in block {
            if let Bind(true, name, Type::Index(_, source), _) = &stmt.kind {
                self.index_sources.insert(name.clone(), source.clone());
            }
        }
        for stmt in block.iter().rev() {
            let pos = &stmt.pos;
            match &stmt.kind {
                Unpack(names, e) => {
                    for (name, ty) in names.iter().zip(&self.routes.unpacked[pos]) {
                        if name != "_" {
                            self.binding(&mut live, pos, name, "binding", false, Some(ty));
                        }
                    }
                    self.expr(&mut live, e);
                }
                Bind(mutable, name, ty, e) => {
                    self.index_sources.remove(name);
                    self.binding(&mut live, pos, name, "binding", *mutable, Some(ty));
                    live.read_bound(ty);
                    self.expr(&mut live, e);
                }
                Assign(place, op, e) => {
                    let name = root(place).unwrap();
                    let target = path(place);
                    if !live.used(target.as_deref().unwrap_or(name)) {
                        self.errors.push(pos.issue(
                            "E0401",
                            format!(
                                "unread assignment to '{}'",
                                target.as_deref().unwrap_or(name)
                            ),
                        ));
                    }
                    live.mutations.insert(name.into());
                    if let (Some(p), Assignment::Set) = (target, op) {
                        live.kill(&p);
                        if let Some(source) = self.index_sources.get(&p) {
                            live.reads.insert(source.clone());
                        }
                    } else {
                        self.expr(&mut live, place);
                    }
                    self.expr(&mut live, e);
                }
                Call(e) => {
                    if matches!(&e.kind, Expression::Call(n,..) if n=="panic") {
                        live = Live::default();
                    }
                    self.expr(&mut live, e);
                }
                Throw(e) => {
                    live = if self.routes.escapes.contains(pos) {
                        self.outputs.clone()
                    } else {
                        Live::default()
                    };
                    self.exceptional(&mut live, pos);
                    self.expr(&mut live, e);
                }
                Try(body, catches) => {
                    for c in catches {
                        let mut handler = self.block(&c.body, live.clone());
                        if c.name != "_" {
                            handler.kill(&c.name);
                        }
                        self.handlers.insert(c.pos.clone(), handler);
                    }
                    live = self.block(body, live);
                    for c in catches {
                        self.handlers.remove(&c.pos);
                    }
                }
                Return(e) => {
                    live = self.outputs.clone();
                    if let Some(e) = e {
                        self.expr(&mut live, e);
                    }
                }
                Guard(name, ty, value, failure) => {
                    if name != "_" {
                        self.binding(&mut live, pos, name, "guard binding", false, Some(ty));
                    }
                    live.read_bound(ty);
                    live.branch(&self.block(failure, Live::default()));
                    self.expr(&mut live, value);
                }
                Select(value, cases) => {
                    let mut before = Live::default();
                    for case in cases {
                        let mut branch = self.block(&case.action, live.clone());
                        self.pattern(&mut branch, &case.pos, &case.selector);
                        before.branch(&branch);
                    }
                    self.expr(&mut before, value);
                    live = before;
                }
                Match(expr, arms, fallback) => {
                    let mut before = fallback
                        .as_ref()
                        .map(|b| self.block(b, live.clone()))
                        .unwrap_or_default();
                    for a in arms {
                        let mut branch = self.block(&a.body, live.clone());
                        branch.read_bound(&a.ty);
                        if a.name != "_" {
                            self.binding(
                                &mut branch,
                                &a.pos,
                                &a.name,
                                if fallback.is_some() {
                                    "if let binding"
                                } else {
                                    "match binding"
                                },
                                false,
                                Some(&a.ty),
                            );
                        }
                        before.branch(&branch);
                    }
                    live = before;
                    self.expr(&mut live, expr);
                }
                If(cond, yes, no) => {
                    let other = self.block(no, live.clone());
                    live = self.block(yes, live);
                    live.branch(&other);
                    self.expr(&mut live, cond);
                }
                While(cond, body) | For(_, _, cond, _, _, body) => {
                    let after = live.clone();
                    loop {
                        let mark = self.errors.len();
                        self.loops.push((after.clone(), live.clone()));
                        let mut before = self.block(body, live.clone());
                        self.loops.pop();
                        if let For(index, item, _, _, _, _) = &stmt.kind {
                            self.binding(&mut before, pos, item, "loop binding", false, None);
                            if let Some(i) = index {
                                self.binding(&mut before, pos, i, "loop binding", false, None);
                            }
                        }
                        before.branch(&after);
                        if matches!(stmt.kind, While(..)) {
                            self.expr(&mut before, cond);
                        }
                        if before == live {
                            break;
                        }
                        self.errors.truncate(mark);
                        live = before;
                    }
                    if let For(_, _, _, end, _, _) = &stmt.kind {
                        self.expr(&mut live, cond);
                        if let Some(end) = end {
                            self.expr(&mut live, end);
                        }
                    }
                }
                Break => live = self.loops.last().unwrap().0.clone(),
                Continue => live = self.loops.last().unwrap().1.clone(),
            }
        }
        live
    }
}

pub fn check(f: &Function, types: &Types, routes: &Routes) -> Vec<Errors> {
    // Writes through loans are observable by the caller on both normal
    // and exceptional exits. Unused parameters must still be diagnosed.
    let mut outputs = Live::default();
    writes(&f.body, &mut |place| {
        let name = root(place).unwrap();
        if f.params
            .iter()
            .any(|p| p.name == name && matches!(&p.ty, Type::Borrow(t) if types.aggregate(t)))
        {
            outputs
                .reads
                .insert(path(place).unwrap_or_else(|| name.into()));
        }
    });
    let mut analysis = Analysis {
        types,
        routes,
        outputs: outputs.clone(),
        loops: vec![],
        handlers: BTreeMap::new(),
        errors: vec![],
        index_sources: BTreeMap::new(),
    };
    let mut live = analysis.block(&f.body, outputs);
    live.read_bound(&f.result);
    for p in &f.params {
        live.read_bound(&p.ty);
    }
    for contract in f.requires.iter().chain(&f.ensures) {
        analysis.expr(&mut live, contract);
    }
    for p in &f.params {
        analysis.binding(&mut live, &p.pos, &p.name, "parameter", false, Some(&p.ty));
    }
    analysis.errors.reverse();
    analysis.errors
}
