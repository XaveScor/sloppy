//! Specialize resolved Sloppy declarations before the ordinary type, contract
//! and ownership passes. Each template is also checked with opaque parameters.
//! Only fully concrete instances are emitted by the backend.
use crate::ast::*;
use std::collections::{BTreeMap, BTreeSet};

// A parameter must never compare equal to a concrete type with the same
// spelling, even across modules. Prefix symbolic names with a scope tag that
// cannot be written in the language. Callback scopes distinguish signatures.
pub fn symbolic(name: &str) -> bool {
    name.contains("@{")
}

pub fn source_names(text: &mut String) {
    while let Some(start) = text.find("@{") {
        let Some(end) = text[start..].find('}') else {
            break;
        };
        text.replace_range(start..=start + end, "");
    }
}

fn key(ty: &Type) -> String {
    match ty {
        Type::Param(n) => format!("@{{}}{n}"),
        Type::List(t) => format!("[{}]", key(t)),
        _ => ty.to_string(),
    }
}

#[derive(Default)]
struct Bindings {
    types: BTreeMap<String, Type>,
    functions: BTreeMap<String, String>,
}

impl Bindings {
    fn opaque(name: &str, params: &[Generic]) -> Self {
        let mut result = Self::default();
        for p in params {
            if p.callback.is_some() {
                result
                    .functions
                    .insert(p.name.clone(), format!("@{{{name}}}{}", p.name));
            } else {
                result
                    .types
                    .insert(p.name.clone(), Type::Param(p.name.clone()));
            }
        }
        result
    }

    fn instance(&self, name: &str, params: &[Generic]) -> String {
        if params.is_empty() {
            return name.into();
        }
        let args = params
            .iter()
            .map(|p| {
                if p.callback.is_some() {
                    self.functions[&p.name].clone()
                } else {
                    key(&self.types[&p.name])
                }
            })
            .collect::<Vec<_>>();
        format!("{name}<{}>", args.join(", "))
    }
}

struct Expander<'a> {
    records: BTreeMap<&'a str, &'a Record>,
    functions: BTreeMap<&'a str, &'a Function>,
    nominal: BTreeMap<&'a str, &'a Nominal>,
    active: BTreeMap<String, String>,
    seen: BTreeSet<String>,
    out: Program,
}

pub fn expand(program: &Program) -> Result<Program> {
    let mut e = Expander {
        records: program
            .records
            .iter()
            .map(|r| (r.name.as_str(), r))
            .collect(),
        functions: program
            .functions
            .iter()
            .map(|f| (f.name.as_str(), f))
            .collect(),
        nominal: program
            .nominal
            .iter()
            .map(|n| (n.name.as_str(), n))
            .collect(),
        active: BTreeMap::new(),
        seen: BTreeSet::new(),
        out: Program::default(),
    };
    for n in &program.nominal {
        e.nominal(n, Bindings::opaque(&n.name, &n.generics), &n.pos)?;
    }
    for r in &program.records {
        e.record(r, Bindings::opaque(&r.name, &r.generics), &r.pos)?;
    }
    for f in &program.functions {
        let env = Bindings::opaque(&f.name, &f.generics);
        for p in &f.generics {
            if let Some(proto) = &p.callback {
                let proto = e.prototype(&p.pos, proto.clone(), &env)?;
                e.out
                    .callbacks
                    .insert(env.functions[&p.name].clone(), proto);
            }
        }
        e.function(f, env, &f.pos)?;
    }
    Ok(e.out)
}

fn arity(pos: &Pos, name: &str, expected: usize, got: usize) -> Result<()> {
    if expected != got {
        let suffix = if expected == 1 { "" } else { "s" };
        return Err(pos.issue(
            "E0901",
            format!("'{name}' takes {expected} generic argument{suffix}, got {got}"),
        ));
    }
    Ok(())
}

impl Expander<'_> {
    fn enter(&mut self, pos: &Pos, base: &str, name: &str) -> Result<bool> {
        if let Some(active) = self.active.get(base) {
            if active != name {
                return Err(pos.issue(
                    "E0901",
                    format!("recursive specialization of '{base}' changes generic arguments"),
                ));
            }
            return Ok(false);
        }
        if !self.seen.insert(name.into()) {
            return Ok(false);
        }
        self.active.insert(base.into(), name.into());
        Ok(true)
    }

    fn record(&mut self, r: &Record, env: Bindings, pos: &Pos) -> Result<String> {
        let name = env.instance(&r.name, &r.generics);
        if self.enter(pos, &r.name, &name)? {
            let mut instance = r.clone();
            instance.generics.clear();
            instance.name = name.clone();
            for b in &mut instance.fields {
                self.ty(&b.pos, &mut b.ty, &env)?;
            }
            self.out.records.push(instance);
            self.active.remove(&r.name);
        }
        Ok(name)
    }

    fn nominal(&mut self, n: &Nominal, env: Bindings, pos: &Pos) -> Result<String> {
        let name = env.instance(&n.name, &n.generics);
        if self.enter(pos, &n.name, &name)? {
            let mut instance = n.clone();
            instance.generics.clear();
            instance.name = name.clone();
            for ty in &mut instance.variants {
                self.ty(pos, ty, &env)?;
            }
            self.out.nominal.push(instance);
            self.active.remove(&n.name);
        }
        Ok(name)
    }

    fn ty(&mut self, pos: &Pos, ty: &mut Type, env: &Bindings) -> Result<()> {
        match ty {
            Type::Param(n) => {
                *ty = env
                    .types
                    .get(n)
                    .ok_or_else(|| pos.issue("E0901", format!("'{n}' is not a type parameter")))?
                    .clone();
            }
            Type::List(inner) | Type::Borrow(inner) => self.ty(pos, inner, env)?,
            Type::Record(n) => {
                if let Some(r) = self.records.get(n.as_str()) {
                    arity(pos, n, r.generics.len(), 0)?;
                } else if let Some(t) = self.nominal.get(n.as_str()) {
                    arity(pos, n, t.generics.len(), 0)?;
                }
            }
            Type::Applied(n, args) if self.nominal.contains_key(n.as_str()) => {
                let def = self.nominal[n.as_str()];
                let bindings = self.bind(pos, n, &def.generics, args, env)?;
                *ty = Type::Record(self.nominal(def, bindings, pos)?);
            }
            Type::Applied(n, args) => {
                let r = *self
                    .records
                    .get(n.as_str())
                    .ok_or_else(|| pos.issue("E0901", format!("unknown generic struct '{n}'")))?;
                let bindings = self.bind(pos, n, &r.generics, args, env)?;
                *ty = Type::Record(self.record(r, bindings, pos)?);
            }
            _ => {}
        }
        Ok(())
    }

    // Validate even arguments that do not occur in any parameter or field.
    fn value_type(&self, pos: &Pos, ty: &Type) -> Result<()> {
        match ty {
            Type::List(t) => return self.value_type(pos, t),
            Type::Record(n) if !n.contains('<') => {
                if let Some(r) = self.records.get(n.as_str()) {
                    if !r.resource {
                        return Ok(());
                    }
                } else if self.nominal.contains_key(n.as_str())
                    || matches!(n.as_str(), "BufferError" | "Utf8Error")
                {
                    return Ok(());
                } else {
                    return Err(pos.issue("E0901", format!("unknown type argument '{n}'")));
                }
            }
            Type::Buffer | Type::Borrow(_) | Type::Void | Type::Index(..) => {}
            _ => return Ok(()),
        }
        Err(pos.issue("E0901", format!("expected a copyable value type, got {ty}")))
    }

    fn prototype(&mut self, pos: &Pos, mut proto: Prototype, env: &Bindings) -> Result<Prototype> {
        let mut labels = BTreeSet::new();
        for p in &mut proto.params {
            if !labels.insert(&p.name) {
                return Err(p.pos.issue(
                    "E0901",
                    format!("duplicate callback parameter '{}'", p.name),
                ));
            }
            self.ty(&p.pos, &mut p.ty, env)?;
            // A loan is validated against the specialized resource/aggregate
            // declaration by Types::collect, like a function parameter.
            if !matches!(p.ty, Type::Borrow(_)) {
                self.value_type(&p.pos, &p.ty)?;
            }
        }
        self.ty(pos, &mut proto.result, env)?;
        if proto.result != Type::Void {
            self.value_type(pos, &proto.result)?;
        }
        for (at, ty) in &mut proto.throws {
            self.ty(at, ty, env)?;
        }
        Ok(proto)
    }

    fn callback(&mut self, pos: &Pos, name: &str, expected: &Prototype) -> Result<()> {
        let actual = if let Some(proto) = self.out.callbacks.get(name) {
            proto.clone()
        } else {
            let f = *self
                .functions
                .get(name)
                .ok_or_else(|| pos.issue("E0901", format!("unknown callback '{name}'")))?;
            if f.test || !f.generics.is_empty() || f.asynchronous || !f.requires.is_empty() {
                return Err(pos.issue(
                    "E0901",
                    format!("'{name}' must be a synchronous, non-generic callback without preconditions"),
                ));
            }
            let proto = Prototype {
                params: f.params.clone(),
                result: f.result.clone(),
                throws: f.throws.clone(),
            };
            self.prototype(pos, proto, &Bindings::default())?
        };
        if actual.result != expected.result
            || actual.params.len() != expected.params.len()
            || actual
                .params
                .iter()
                .zip(&expected.params)
                .any(|(a, b)| a.ty != b.ty || (!b.name.is_empty() && a.name != b.name))
        {
            return Err(pos.issue(
                "E0901",
                format!("callback '{name}' does not match {expected}, got {actual}"),
            ));
        }
        if !actual.throws.is_empty() || !expected.throws.is_empty() {
            self.out
                .callback_checks
                .push((pos.clone(), name.into(), expected.clone(), actual));
        }
        Ok(())
    }

    fn bind(
        &mut self,
        pos: &Pos,
        name: &str,
        params: &[Generic],
        args: &mut [Type],
        env: &Bindings,
    ) -> Result<Bindings> {
        arity(pos, name, params.len(), args.len())?;
        let mut bindings = Bindings::default();
        for (p, arg) in params.iter().zip(args) {
            if p.callback.is_some() {
                let target = match arg {
                    Type::Record(n) => Some(&*n),
                    Type::Param(n) => env.functions.get(n),
                    _ => None,
                }
                .ok_or_else(|| {
                    pos.issue("E0901", format!("expected a function for '{}'", p.name))
                })?;
                bindings.functions.insert(p.name.clone(), target.clone());
            } else {
                self.ty(pos, arg, env)?;
                self.value_type(pos, arg)?;
                bindings.types.insert(p.name.clone(), arg.clone());
            }
        }
        for p in params {
            if let Some(proto) = &p.callback {
                let expected = self.prototype(pos, proto.clone(), &bindings)?;
                self.callback(pos, &bindings.functions[&p.name], &expected)?;
            }
        }
        Ok(bindings)
    }

    fn function(&mut self, f: &Function, env: Bindings, pos: &Pos) -> Result<String> {
        let name = env.instance(&f.name, &f.generics);
        if self.enter(pos, &f.name, &name)? {
            let mut instance = f.clone();
            instance.name = name.clone();
            instance.generics.clear();
            for b in &mut instance.params {
                self.ty(&b.pos, &mut b.ty, &env)?;
            }
            self.ty(&f.pos, &mut instance.result, &env)?;
            for (at, ty) in &mut instance.throws {
                self.ty(at, ty, &env)?;
            }
            for e in instance.requires.iter_mut().chain(&mut instance.ensures) {
                self.expr(e, &env)?;
            }
            self.block(&mut instance.body, &env)?;
            self.out.functions.push(instance);
            self.active.remove(&f.name);
        }
        Ok(name)
    }

    fn expr(&mut self, expr: &mut Expr, env: &Bindings) -> Result<()> {
        use Expression::*;
        let pos = &expr.pos;
        match &mut expr.kind {
            Call(name, types, args, _) => {
                if let Some(target) = env.functions.get(name) {
                    arity(pos, name, 0, types.len())?;
                    *name = target.clone();
                } else if env.types.contains_key(name) {
                    return Err(pos.issue("E0901", format!("'{name}' is not a function parameter")));
                } else if let Some(&n) = self.nominal.get(name.as_str()) {
                    let bindings = self.bind(pos, name, &n.generics, types, env)?;
                    *name = self.nominal(n, bindings, pos)?;
                    types.clear();
                } else if let Some(&f) = self
                    .functions
                    .get(name.as_str())
                    .filter(|f| !f.generics.is_empty())
                {
                    let bindings = self.bind(pos, name, &f.generics, types, env)?;
                    *name = self.function(f, bindings, pos)?;
                    types.clear();
                } else {
                    arity(pos, name, 0, types.len())?;
                }
                for a in args {
                    self.expr(&mut a.value, env)?;
                }
            }
            New(ty, fields) => {
                self.ty(pos, ty, env)?;
                for (_, e) in fields {
                    self.expr(e, env)?;
                }
            }
            List(items) => {
                for e in items {
                    self.expr(e, env)?;
                }
            }
            Unary(_, a) | Field(a, _) | Borrow(a) | Move(a) => self.expr(a, env)?,
            Slice(base, start, end, _) => {
                self.expr(base, env)?;
                for e in start.iter_mut().chain(end) {
                    self.expr(e, env)?;
                }
            }
            Choice(value, cases) => {
                self.expr(value, env)?;
                for case in cases {
                    self.selector(&case.pos, &mut case.selector, env)?;
                    self.expr(&mut case.action, env)?;
                }
            }
            Binary(_, a, b) | Index(a, b) => {
                self.expr(a, env)?;
                self.expr(b, env)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn selector(&mut self, pos: &Pos, selector: &mut Selector, env: &Bindings) -> Result<()> {
        match selector {
            Selector::Variant(_, ty) => self.ty(pos, ty, env)?,
            Selector::Values(items) => {
                for item in items {
                    self.expr(&mut item.start, env)?;
                    if let Some(end) = &mut item.end {
                        self.expr(end, env)?;
                    }
                }
            }
            Selector::Else => {}
        }
        Ok(())
    }

    fn arms(&mut self, arms: &mut [Arm], env: &Bindings) -> Result<()> {
        for a in arms {
            self.ty(&a.pos, &mut a.ty, env)?;
            self.block(&mut a.body, env)?;
        }
        Ok(())
    }

    fn block(&mut self, block: &mut Block, env: &Bindings) -> Result<()> {
        use Statement::*;
        for s in block {
            match &mut s.kind {
                Bind(_, _, ty, e) => {
                    self.ty(&s.pos, ty, env)?;
                    self.expr(e, env)?;
                }
                Guard(_, ty, value, failure) => {
                    self.ty(&s.pos, ty, env)?;
                    self.expr(value, env)?;
                    self.block(failure, env)?;
                }
                Select(value, cases) => {
                    self.expr(value, env)?;
                    for case in cases {
                        self.selector(&case.pos, &mut case.selector, env)?;
                        self.block(&mut case.action, env)?;
                    }
                }
                Assign(a, _, b) => {
                    self.expr(a, env)?;
                    self.expr(b, env)?;
                }
                Call(e) | Throw(e) | Return(Some(e)) => self.expr(e, env)?,
                Try(b, catches) => {
                    self.block(b, env)?;
                    self.arms(catches, env)?;
                }
                Match(expr, arms, fallback) => {
                    self.expr(expr, env)?;
                    self.arms(arms, env)?;
                    if let Some(body) = fallback {
                        self.block(body, env)?;
                    }
                }
                If(e, yes, no) => {
                    self.expr(e, env)?;
                    self.block(yes, env)?;
                    self.block(no, env)?;
                }
                While(e, b) => {
                    self.expr(e, env)?;
                    self.block(b, env)?;
                }
                For(_, _, e, end, _, b) => {
                    self.expr(e, env)?;
                    if let Some(end) = end {
                        self.expr(end, env)?;
                    }
                    self.block(b, env)?;
                }
                Break | Continue | Return(None) => {}
            }
        }
        Ok(())
    }
}
