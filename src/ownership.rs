//! Forward ownership analysis. Every normal exit consumes all local owners.
//! On an exception, owners leaving scope are released automatically.
use crate::ast::*;
use crate::exceptions::Routes;
use crate::facts::root;
use crate::types::Types;
use std::collections::BTreeMap;
use Expression as E;
use Statement as S;

#[derive(Clone)]
struct Slot {
    name: String,
    origin: Pos,
    owned: bool,
    moved: Option<Pos>,
    loan: Option<Pos>,
}

type State = Vec<Slot>;

struct Flow<'a> {
    types: &'a Types,
    post: &'a [Expr],
    slots: State,
    loops: Vec<Edges>,
    routes: &'a Routes,
    // Number of outer bindings and incoming ownership at each active catch.
    handlers: BTreeMap<Pos, (usize, Option<State>)>,
}

struct Edges {
    next: State,
    done: State,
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
        if self.owned && self.moved.is_none() {
            return Err(pos
                .issue("E0702", format!("unconsumed resource '{}'", self.name))
                .related("binding", &self.origin));
        }
        Ok(())
    }
}

fn merge(a: &[Slot], b: &[Slot], pos: &Pos) -> Result<()> {
    for (a, b) in a.iter().zip(b) {
        if a.moved.is_some() != b.moved.is_some() {
            let site = a.moved.as_ref().or(b.moved.as_ref()).unwrap();
            return Err(pos
                .issue("E0706", format!("inconsistent ownership of '{}'", a.name))
                .related("binding", &a.origin)
                .related("move", site));
        }
    }
    Ok(())
}

impl Flow<'_> {
    fn bind(&mut self, pos: &Pos, name: &str, ty: &Type) {
        let owned = self.types.resource(ty);
        if owned || matches!(ty, Type::Borrow(_)) || self.types.aggregate(ty) {
            self.slots.push(Slot {
                name: name.into(),
                origin: pos.clone(),
                owned,
                moved: None,
                loan: None,
            });
        }
    }

    fn exceptional(&mut self, pos: &Pos) -> Result<()> {
        for target in self.routes.handlers(pos) {
            let (count, entry) = self.handlers.get_mut(target).unwrap();
            let outer = &self.slots[..*count];
            if let Some(prev) = entry {
                merge(prev, outer, pos)?;
            } else {
                let mut slots = outer.to_vec();
                // Leaving a nested argument also ends loans in earlier arguments.
                for s in &mut slots {
                    s.loan = None;
                }
                *entry = Some(slots);
            }
        }
        Ok(())
    }

    fn loop_edge(&self, expected: &[Slot], pos: &Pos) -> Result<()> {
        for s in &self.slots[expected.len()..] {
            s.finish(pos)?;
        }
        for (s, old) in self.slots.iter().zip(expected) {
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
            E::Block(body) => {
                self.block(body)?;
            }
            E::Var(name) => {
                if let Some(s) = self.slots.iter().find(|s| &s.name == name) {
                    s.available(&e.pos)?;
                }
            }
            E::Move(place) | E::Borrow(place) => {
                // A projected loan reserves the root binding. Its indices run
                // before the loan starts and can have effects of their own.
                if !matches!(place.kind, E::Var(_)) {
                    self.expr(place)?;
                }
                let name = root(place).unwrap();
                let s = self.slots.iter_mut().find(|s| s.name == name).unwrap();
                s.available(&e.pos)?;
                if matches!(e.kind, E::Move(_)) {
                    s.moved = Some(e.pos.clone());
                } else {
                    s.loan = Some(e.pos.clone());
                }
            }
            E::Call(_, args, _) => {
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
                self.exceptional(&e.pos)?;
            }
            E::Binary(op, a, b) if op == "&&" || op == "||" => {
                self.expr(a)?;
                let before = self.slots.clone();
                self.expr(b)?;
                merge(&before, &self.slots, &e.pos)?;
            }
            E::Choice(value, cases) => {
                self.expr(value)?;
                let before = self.slots.clone();
                let mut after =
                    matches!(&value.kind,E::Call(n,..) if n=="$try").then(|| before.clone());
                for case in cases {
                    self.slots.clone_from(&before);
                    if let E::Block(body) = &case.action.kind {
                        if !self.block(body)? {
                            continue;
                        }
                    } else {
                        self.expr(&case.action)?;
                    }
                    self.join(&mut after, &case.pos)?;
                }
                self.slots = after.unwrap();
            }
            E::Slice(base, start, end, _) => {
                self.expr(base)?;
                for bound in start.iter().chain(end) {
                    self.expr(bound)?;
                }
            }
            E::Field(base, _) | E::Unary(_, base) => self.expr(base)?,
            E::Binary(_, a, b) | E::Index(a, b) => {
                self.expr(a)?;
                self.expr(b)?;
            }
            E::New(_, fields) => {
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

    fn join(&mut self, after: &mut Option<State>, pos: &Pos) -> Result<()> {
        if let Some(old) = after {
            merge(old, &self.slots, pos)?;
        } else {
            *after = Some(self.slots.clone());
        }
        Ok(())
    }

    fn block(&mut self, block: &Block) -> Result<bool> {
        let outer = self.slots.len();
        for stmt in block {
            let pos = &stmt.pos;
            match &stmt.kind {
                S::Unpack(names, e) => {
                    self.expr(e)?;
                    for (name, ty) in names.iter().zip(&self.routes.unpacked[pos]) {
                        if name != "_" {
                            self.bind(pos, name, ty);
                        }
                    }
                }
                S::Bind(_, name, ty, init) => {
                    self.expr(init)?;
                    self.bind(pos, name, ty);
                }
                S::Assign(lhs, _, rhs) => {
                    self.expr(lhs)?;
                    self.expr(rhs)?;
                }
                S::Call(e) => {
                    self.expr(e)?;
                    if matches!(&e.kind, E::Call(name, ..) if name == "panic") {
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
                S::Throw(e) => {
                    self.expr(e)?;
                    self.exceptional(pos)?;
                    return Ok(false);
                }
                S::Try(body, catches) => {
                    for c in catches {
                        self.handlers
                            .insert(c.pos.clone(), (self.slots.len(), None));
                    }
                    let mut after = None;
                    if self.block(body)? {
                        self.join(&mut after, pos)?;
                    }
                    for c in catches {
                        let (_, incoming) = self.handlers.remove(&c.pos).unwrap();
                        self.slots = incoming.expect("reachable catch");
                        if self.block(&c.body)? {
                            self.join(&mut after, pos)?;
                        }
                    }
                    let Some(state) = after else { return Ok(false) };
                    self.slots = state;
                }
                S::Guard(name, ty, value, failure) => {
                    self.expr(value)?;
                    let success = self.slots.clone();
                    self.block(failure)?;
                    self.slots = success;
                    self.bind(pos, name, ty);
                }
                S::Select(value, cases) => {
                    self.expr(value)?;
                    let before = self.slots.clone();
                    let mut after = None;
                    for case in cases {
                        self.slots.clone_from(&before);
                        if self.block(&case.action)? {
                            self.join(&mut after, pos)?;
                        }
                    }
                    let Some(state) = after else { return Ok(false) };
                    self.slots = state;
                }
                S::Match(expr, arms, fallback) => {
                    self.expr(expr)?;
                    let before = self.slots.clone();
                    let mut after = None;
                    for branch in arms.iter().map(|a| &a.body).chain(fallback) {
                        self.slots.clone_from(&before);
                        if self.block(branch)? {
                            self.join(&mut after, pos)?;
                        }
                    }
                    let Some(state) = after else { return Ok(false) };
                    self.slots = state;
                }
                S::If(cond, yes, no) => {
                    self.expr(cond)?;
                    let before = self.slots.clone();
                    let mut after = None;
                    if self.block(yes)? {
                        self.join(&mut after, pos)?;
                    }
                    self.slots = before;
                    if self.block(no)? {
                        self.join(&mut after, pos)?;
                    }
                    let Some(state) = after else { return Ok(false) };
                    self.slots = state;
                }
                S::While(cond, body) => {
                    let next = self.slots.clone();
                    self.expr(cond)?;
                    self.loop_body(body, pos, &next)?;
                }
                S::For(_, _, start, end, _, body) => {
                    self.expr(start)?;
                    if let Some(end) = end {
                        self.expr(end)?;
                    }
                    self.loop_body(body, pos, &self.slots.clone())?;
                }
                S::Break | S::Continue => {
                    let edges = self.loops.last().unwrap();
                    let expected = if matches!(stmt.kind, S::Break) {
                        &edges.done
                    } else {
                        &edges.next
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

    fn loop_body(&mut self, body: &Block, pos: &Pos, next: &[Slot]) -> Result<()> {
        let done = self.slots.clone();
        self.loops.push(Edges {
            next: next.to_vec(),
            done: done.clone(),
        });
        if self.block(body)? {
            self.loop_edge(next, pos)?;
        }
        self.loops.pop();
        self.slots = done;
        Ok(())
    }
}

pub fn check(f: &Function, types: &Types, routes: &Routes) -> Result<()> {
    let mut flow = Flow {
        types,
        routes,
        post: &f.ensures,
        slots: vec![],
        loops: vec![],
        handlers: BTreeMap::new(),
    };
    for p in &f.params {
        flow.bind(&p.pos, &p.name, &p.ty);
    }
    if flow.block(&f.body)? {
        flow.finish(&f.pos)?;
    }
    Ok(())
}
