//! Backwards liveness. A write must reach a read on some path, including
//! jumps to a handler before a later assignment on the normal path.
use crate::ast::*;
use crate::exceptions::Routes;
use crate::facts::{path, root};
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
    handlers: BTreeMap<Pos, Live>,
    errors: Vec<Errors>,
    index_sources: BTreeMap<String, String>,
}

impl Analysis<'_> {
    fn exceptional(&self, live: &mut Live, pos: &Pos) {
        for target in self.routes.get(pos).into_iter().flatten() {
            live.branch(&self.handlers[target]);
        }
    }

    fn expr(&self, live: &mut Live, e: &Expr) {
        use Expression::*;
        if let Some(p) = path(e) {
            live.reads.insert(p);
            return;
        }
        match &e.kind {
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
                for a in args {
                    self.expr(live, &a.value);
                }
            }
            Field(x, _) | Unary(_, x) | Move(x) | Borrow(x) => self.expr(live, x),
            Binary(_, x, y) | Index(x, y) => {
                self.expr(live, x);
                self.expr(live, y);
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
            live.kill(name);
            return;
        }
        if !live.used(name) {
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

    fn block(&mut self, block: &Block, mut live: Live, edges: Option<(&Live, &Live)>) -> Live {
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
                Bind(mutable, name, ty, e) => {
                    self.index_sources.remove(name);
                    self.binding(&mut live, pos, name, "binding", *mutable, Some(ty));
                    live.read_bound(ty);
                    self.expr(&mut live, e);
                }
                Assign(place, e) | Push(place, e) => {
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
                    if let (Some(p), Assign(..)) = (target, &stmt.kind) {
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
                    live = Live::default();
                    self.exceptional(&mut live, pos);
                    self.expr(&mut live, e);
                }
                Try(body, catches) => {
                    for c in catches {
                        let mut handler = self.block(&c.body, live.clone(), edges);
                        handler.kill(&c.name);
                        self.handlers.insert(c.pos.clone(), handler);
                    }
                    live = self.block(body, live, edges);
                    for c in catches {
                        self.handlers.remove(&c.pos);
                    }
                }
                Return(e) => {
                    live = Live::default();
                    if let Some(e) = e {
                        self.expr(&mut live, e);
                    }
                }
                If(cond, yes, no) => {
                    let other = self.block(no, live.clone(), edges);
                    live = self.block(yes, live, edges);
                    live.branch(&other);
                    self.expr(&mut live, cond);
                }
                While(cond, body) | For(_, _, cond, _, body) => {
                    let after = live.clone();
                    loop {
                        let mark = self.errors.len();
                        let mut before = self.block(body, live.clone(), Some((&after, &live)));
                        if let For(index, item, _, _, _) = &stmt.kind {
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
                    if let For(_, _, _, end, _) = &stmt.kind {
                        self.expr(&mut live, cond);
                        if let Some(end) = end {
                            self.expr(&mut live, end);
                        }
                    }
                }
                Break => live = edges.unwrap().0.clone(),
                Continue => live = edges.unwrap().1.clone(),
            }
        }
        live
    }
}

pub fn check(f: &Function, types: &Types, routes: &Routes) -> Vec<Errors> {
    let mut analysis = Analysis {
        types,
        routes,
        handlers: BTreeMap::new(),
        errors: vec![],
        index_sources: BTreeMap::new(),
    };
    let mut live = analysis.block(&f.body, Live::default(), None);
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
