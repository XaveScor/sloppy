//! Forward ownership analysis on the type-checked tree. Unlike liveness, a
//! normal exit must account for every owner, including loop-local bindings.
use crate::ast::*;
use crate::facts::{root, Facts, Key};
use crate::types::Types;
use std::collections::BTreeSet;
use Expression as E;
use Statement as S;

// Joins retain the stronger obligation. A known failure still needs
// examination, even though it has no owned resource.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Duty {
    None,
    Check,
    Consume,
}

#[derive(Clone)]
struct Slot {
    name: String,
    origin: Pos,
    // A result only owns a resource on success. Its failure branch can still
    // be read or forwarded until a move consumes the entire binding.
    conditional: bool,
    duty: Duty,
    moved: Option<Pos>,
    loan: Option<Pos>,
}

#[derive(Clone)]
struct Flow<'a> {
    types: &'a Types,
    empty_results: &'a BTreeSet<Pos>,
    post: &'a [Expr],
    slots: Vec<Slot>,
}

struct Edges<'a> {
    next: &'a [Slot],
    done: &'a [Slot],
}

impl Slot {
    fn available(&self, pos: &Pos) -> Result<()> {
        if let Some(moved) = &self.moved {
            return Err(pos
                .issue("E0701", format!("use of moved resource '{}'", self.name))
                .related("binding", &self.origin)
                .related("move", moved));
        }
        if let Some(loan) = &self.loan {
            return Err(pos
                .issue("E0704", format!("'{}' is already borrowed", self.name))
                .related("binding", &self.origin)
                .related("borrow", loan));
        }
        Ok(())
    }

    fn finish(&self, pos: &Pos) -> Result<()> {
        if self.moved.is_some() {
            return Ok(());
        }
        if self.duty == Duty::Check {
            return Err(pos
                .issue(
                    "E0301",
                    format!("unchecked result '{}' on some path", self.name),
                )
                .related("binding", &self.origin));
        }
        if self.duty == Duty::Consume {
            return Err(pos
                .issue("E0702", format!("unconsumed resource '{}'", self.name))
                .related("binding", &self.origin));
        }
        Ok(())
    }
}

impl Flow<'_> {
    fn bind(&mut self, pos: &Pos, name: &str, ty: &Type) {
        let owned = self.types.is_linear(ty);
        if owned || matches!(ty, Type::Borrow(_)) {
            self.slots.push(Slot {
                name: name.into(),
                origin: pos.clone(),
                conditional: self.types.is_result(ty),
                duty: if !owned {
                    Duty::None
                } else if self.empty_results.contains(pos) {
                    Duty::Check
                } else {
                    Duty::Consume
                },
                moved: None,
                loan: None,
            });
        }
    }

    fn assume(&mut self, condition: &Expr, truth: bool) {
        if !self
            .slots
            .iter()
            .any(|s| s.conditional && s.duty != Duty::None)
        {
            return;
        }
        let mut facts = Facts::default();
        facts.assume(condition, truth);
        for s in &mut self.slots {
            if s.conditional
                && facts.proves(&Key::Path(format!("{}.ok", s.name)), "==", &Key::Num(0))
            {
                s.duty = Duty::None;
            }
        }
    }

    fn merge(&mut self, other: Self, pos: &Pos) -> Result<()> {
        for (a, b) in self.slots.iter_mut().zip(other.slots) {
            // A consumed success and an empty failure discharge the same
            // obligation. The binding is unavailable after either path.
            if a.moved.is_some() && b.moved.is_none() && b.duty != Duty::None
                || b.moved.is_some() && a.moved.is_none() && a.duty != Duty::None
            {
                let site = a.moved.as_ref().or(b.moved.as_ref()).unwrap();
                return Err(pos
                    .issue("E0706", format!("inconsistent ownership of '{}'", a.name))
                    .related("binding", &a.origin)
                    .related("move", site));
            }
            a.moved = a.moved.take().or(b.moved);
            a.duty = a.duty.max(b.duty);
        }
        Ok(())
    }

    fn loop_edge(&self, expected: &[Slot], pos: &Pos) -> Result<()> {
        for s in &self.slots[expected.len()..] {
            s.finish(pos)?;
        }
        for (s, old) in self.slots.iter().zip(expected) {
            if s.duty > old.duty && s.moved.is_none() {
                return Err(pos
                    .issue("E0707", format!("loop exit may still own '{}'", s.name))
                    .related("binding", &s.origin));
            }
            if s.moved.is_some() != old.moved.is_some() {
                let site = s.moved.as_ref().or(old.moved.as_ref()).unwrap();
                return Err(pos
                    .issue("E0707", format!("loop changes ownership of '{}'", s.name))
                    .related("binding", &s.origin)
                    .related("move", site));
            }
        }
        Ok(())
    }

    fn expr(&mut self, e: &Expr) -> Result<()> {
        match &e.kind {
            E::Var(name) => {
                if let Some(s) = self.slots.iter_mut().find(|s| &s.name == name) {
                    s.available(&e.pos)?;
                    if s.duty == Duty::Check {
                        s.duty = Duty::None;
                    }
                }
            }
            E::Move(place) | E::Borrow(place) => {
                // The type checker permits only a binding or its resource field.
                let name = root(place).unwrap();
                let s = self.slots.iter_mut().find(|s| s.name == name).unwrap();
                s.available(&e.pos)?;
                if matches!(e.kind, E::Move(_)) {
                    s.moved = Some(e.pos.clone());
                } else {
                    s.loan = Some(e.pos.clone());
                }
            }
            E::Call(name, args) => {
                // A direct loan lasts through all later arguments, including
                // nested calls. Evaluate in source order, even for named args.
                for arg in args {
                    self.expr(&arg.value)?;
                }
                for arg in args {
                    if let E::Borrow(place) = &arg.value.kind {
                        let name = root(place).unwrap();
                        self.slots.iter_mut().find(|s| s.name == name).unwrap().loan = None;
                    }
                }
                if name == "assert" {
                    self.assume(&args[0].value, true);
                }
            }
            E::Binary(op, a, b) if op == "&&" || op == "||" => {
                self.expr(a)?;
                let mut rhs = self.clone();
                rhs.assume(a, op == "&&");
                rhs.expr(b)?;
                self.assume(a, op == "||");
                self.merge(rhs, &e.pos)?;
            }
            E::Field(base, _) | E::Unary(_, base) => self.expr(base)?,
            E::Binary(_, a, b) | E::Index(a, b) => {
                self.expr(a)?;
                self.expr(b)?;
            }
            E::New(_, _, fields) => {
                for (_, value) in fields {
                    self.expr(value)?;
                }
            }
            E::List(items) => {
                for value in items {
                    self.expr(value)?;
                }
            }
            E::Int(_) | E::Constant(..) | E::Bool(_) | E::Str(_) | E::Bytes(_) | E::Byte(_) => {}
        }
        Ok(())
    }

    fn finish(&mut self, pos: &Pos) -> Result<()> {
        for post in self.post {
            self.expr(post)?;
        }
        for s in &self.slots {
            s.finish(pos)?;
        }
        Ok(())
    }

    // Only fallthrough states participate in a join. All other edges are
    // checked at the statement that leaves the block.
    fn block(&mut self, block: &Block, edges: Option<&Edges<'_>>) -> Result<bool> {
        let outer = self.slots.len();
        for stmt in block {
            let pos = &stmt.pos;
            match &stmt.kind {
                S::Bind(_, name, ty, init) => {
                    self.expr(init)?;
                    self.bind(pos, name, ty);
                }
                S::Assign(lhs, rhs) | S::Push(lhs, rhs) => {
                    self.expr(lhs)?;
                    self.expr(rhs)?;
                }
                S::Call(e) => {
                    self.expr(e)?;
                    if matches!(&e.kind, E::Call(name, _) if name == "panic") {
                        // Rust unwinding drops all still-owned resources.
                        return Ok(false);
                    }
                }
                S::Return(value) => {
                    if let Some(e) = value {
                        self.expr(e)?;
                    }
                    self.finish(pos)?;
                    return Ok(false);
                }
                S::If(cond, yes, no) => {
                    self.expr(cond)?;
                    let mut other = self.clone();
                    self.assume(cond, true);
                    other.assume(cond, false);
                    match (self.block(yes, edges)?, other.block(no, edges)?) {
                        (true, true) => self.merge(other, pos)?,
                        (false, true) => *self = other,
                        (true, false) => {}
                        (false, false) => return Ok(false),
                    }
                }
                S::While(cond, body) => {
                    let next = self.slots.clone();
                    self.expr(cond)?;
                    let mut iteration = self.clone();
                    iteration.assume(cond, true);
                    self.assume(cond, false);
                    iteration.loop_body(body, pos, &next, &self.slots)?;
                }
                S::For(_, _, start, end, body) => {
                    self.expr(start)?;
                    if let Some(end) = end {
                        self.expr(end)?;
                    }
                    self.clone()
                        .loop_body(body, pos, &self.slots, &self.slots)?;
                }
                S::Break | S::Continue => {
                    let edges = edges.unwrap();
                    let expected = if matches!(stmt.kind, S::Break) {
                        edges.done
                    } else {
                        edges.next
                    };
                    self.loop_edge(expected, pos)?;
                    return Ok(false);
                }
            }
        }
        for s in self.slots.drain(outer..) {
            s.finish(&s.origin)?;
        }
        Ok(true)
    }

    fn loop_body(&mut self, body: &Block, pos: &Pos, next: &[Slot], done: &[Slot]) -> Result<()> {
        if self.block(body, Some(&Edges { next, done }))? {
            self.loop_edge(next, pos)?;
        }
        Ok(())
    }
}

pub fn check(f: &Function, types: &Types, empty_results: &BTreeSet<Pos>) -> Result<()> {
    let mut flow = Flow {
        types,
        empty_results,
        post: &f.ensures,
        slots: vec![],
    };
    for p in &f.params {
        flow.bind(&p.pos, &p.name, &p.ty);
    }
    for cond in &f.requires {
        flow.assume(cond, true);
    }
    if flow.block(&f.body, None)? {
        flow.finish(&f.pos)?;
    }
    Ok(())
}
