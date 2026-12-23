//! Bounded, capture-free expansion for proofs. Runtime tests use the original
//! typed calls, never the expanded tree.
use super::*;

const BUDGET: usize = 256;

fn charge(at: &Pos, fuel: &mut usize) -> Result<()> {
    *fuel = fuel
        .checked_sub(1)
        .ok_or_else(|| at.issue("E0501", "predicate budget exceeded"))?;
    Ok(())
}

fn expand(
    types: &Types,
    e: &Expr,
    bindings: &BTreeMap<String, Expr>,
    fuel: &mut usize,
    body: bool,
) -> Result<Expr> {
    charge(&e.pos, fuel)?;
    let unsupported = || e.pos.issue("E0501", "unsupported expression in satisfies");
    let mut child = |v: &Expr| expand(types, v, bindings, fuel, body);
    let kind = match &e.kind {
        E::Var(n) => {
            if let Some(actual) = bindings.get(n) {
                // Count duplicated arguments before copying, including through nested calls.
                let mut count = 0;
                facts::visit_expr(actual, &mut |_| count += 1);
                *fuel = fuel
                    .checked_sub(count - 1)
                    .ok_or_else(|| e.pos.issue("E0501", "predicate budget exceeded"))?;
                return Ok(actual.clone());
            }
            if body {
                return Err(unsupported());
            }
            e.kind.clone()
        }
        E::Int(_) | E::Byte(_) | E::Bool(_) | E::Constant(..) => e.kind.clone(),
        E::Field(a, n) => E::Field(Box::new(child(a)?), n.clone()),
        E::Unary(op, a) if op == "!" || op == "-" => E::Unary(op.clone(), Box::new(child(a)?)),
        E::Binary(op, a, b)
            if matches!(op.as_str(), "&&" | "==" | "!=" | "<" | ">" | "<=" | ">=")
                || (matches!(op.as_str(), "+" | "-")
                    && matches!(b.kind, E::Int(_) | E::Constant(..)))
                || (body && matches!(op.as_str(), "+" | "-" | "*" | "/" | "%" | "||")) =>
        {
            E::Binary(op.clone(), Box::new(child(a)?), Box::new(child(b)?))
        }
        E::Call(n, args, CallMode::PLAIN) if n == "len" && args.len() == 1 => E::Call(
            n.clone(),
            vec![Arg {
                label: args[0].label.clone(),
                value: child(&args[0].value)?,
            }],
            CallMode::PLAIN,
        ),
        E::Call(n, args, CallMode::PLAIN) => {
            let sig = types
                .signatures
                .get(n)
                .filter(|s| s.pure)
                .ok_or_else(|| e.pos.issue("E0501", "satisfies requires a pure function"))?;
            let Some(template) = &sig.template else {
                return Err(e
                    .pos
                    .issue("E0501", "unbounded or unsupported pure predicate body"));
            };
            let order = argument_order(&e.pos, n, args, sig)?;
            let mut scope = BTreeMap::new();
            for (name, i) in sig.labels.iter().zip(order) {
                scope.insert(name.clone(), child(&args[i].value)?);
            }
            return expand_body(types, template, &mut scope, fuel, &e.pos);
        }
        _ => return Err(unsupported()),
    };
    Ok(Expr {
        pos: e.pos.clone(),
        kind,
    })
}

// A bounded symbolic execution uses the same fuel for the entire call
// tree. Branches must return booleans and loops need literal trip counts.
fn expand_body(
    types: &Types,
    body: &[Stmt],
    scope: &mut BTreeMap<String, Expr>,
    fuel: &mut usize,
    site: &Pos,
) -> Result<Expr> {
    let unsupported = || site.issue("E0501", "unbounded or unsupported pure predicate body");
    for (i, stmt) in body.iter().enumerate() {
        match &stmt.kind {
            S::Return(Some(e)) => return expand(types, e, scope, fuel, true),
            S::Bind(_, name, ty, e) if matches!(ty, Type::Number(_, None) | Type::Bool) => {
                charge(&stmt.pos, fuel)?;
                let value = expand(types, e, scope, fuel, true)?;
                scope.insert(name.clone(), value);
            }
            S::Assign(place, op, e) if *op != Assignment::Push => {
                charge(&stmt.pos, fuel)?;
                let E::Var(name) = &place.kind else {
                    return Err(unsupported());
                };
                let value = expand(types, e, scope, fuel, true)?;
                let value = if *op == Assignment::Set {
                    value
                } else {
                    let previous = scope.remove(name).ok_or_else(unsupported)?;
                    let op = if *op == Assignment::Add { "+" } else { "-" };
                    Expr {
                        pos: stmt.pos.clone(),
                        kind: E::Binary(op.into(), Box::new(previous), Box::new(value)),
                    }
                };
                scope.insert(name.clone(), value);
            }
            S::If(cond, yes, no) => {
                let no = if no.is_empty() { &body[i + 1..] } else { no };
                let a = expand(types, cond, scope, fuel, true)?;
                let b = expand_body(types, yes, &mut scope.clone(), fuel, site)?;
                let c = expand_body(types, no, scope, fuel, site)?;
                if matches!(b.kind, E::Bool(true)) && matches!(c.kind, E::Bool(false)) {
                    return Ok(a);
                }
                if matches!(b.kind, E::Bool(false)) && matches!(c.kind, E::Bool(true)) {
                    return Ok(Expr {
                        pos: stmt.pos.clone(),
                        kind: E::Unary("!".into(), Box::new(a)),
                    });
                }
                let mut size = 0;
                facts::visit_expr(&a, &mut |_| size += 1);
                *fuel = fuel
                    .checked_sub(size + 4)
                    .ok_or_else(|| site.issue("E0501", "predicate budget exceeded"))?;
                let make = |kind| Expr {
                    pos: stmt.pos.clone(),
                    kind,
                };
                let and = |a, b| make(E::Binary("&&".into(), Box::new(a), Box::new(b)));
                let not = make(E::Unary("!".into(), Box::new(a.clone())));
                return Ok(make(E::Binary(
                    "||".into(),
                    Box::new(and(a, b)),
                    Box::new(and(not, c)),
                )));
            }
            S::For(None, index, start, Some(end), inclusive, items) => {
                let (E::Int(first), E::Int(hi)) = (&start.kind, &end.kind) else {
                    return Err(unsupported());
                };
                let mut lo = *first;
                if !items.iter().all(|s| matches!(s.kind, S::Assign(..))) {
                    return Err(unsupported());
                }
                while lo < *hi || (*inclusive && lo == *hi) {
                    charge(&stmt.pos, fuel)?;
                    scope.insert(
                        index.clone(),
                        Expr {
                            pos: stmt.pos.clone(),
                            kind: E::Int(lo),
                        },
                    );
                    for s in items {
                        let S::Assign(place, Assignment::Set, e) = &s.kind else {
                            return Err(unsupported());
                        };
                        let E::Var(name) = &place.kind else {
                            return Err(unsupported());
                        };
                        let value = expand(types, e, scope, fuel, true)?;
                        scope.insert(name.clone(), value);
                    }
                    if lo == *hi {
                        break;
                    }
                    lo = lo.next();
                }
                scope.remove(index);
            }
            _ => return Err(unsupported()),
        }
    }
    Err(unsupported())
}

pub(super) fn proof(types: &Types, e: &Expr) -> Result<Expr> {
    expand(types, e, &BTreeMap::new(), &mut { BUDGET }, false)
}

// Keep source expressions on Function for diagnostics and inspect. Call
// sites share the normalized obligations of each concrete signature.
pub(super) fn prepare(types: &mut Types, program: &Program) -> Result<()> {
    for f in program.functions.iter().filter(|f| f.strict) {
        let mut remaining = BUDGET;
        let mut normalize = |e: &Expr| expand(types, e, &BTreeMap::new(), &mut remaining, false);
        let pre = f
            .requires
            .iter()
            .map(&mut normalize)
            .collect::<Result<_>>()?;
        let post = f
            .ensures
            .iter()
            .map(&mut normalize)
            .collect::<Result<_>>()?;
        let sig = types.signatures.get_mut(&f.name).unwrap();
        sig.requires = pre;
        sig.ensures = post;
    }
    Ok(())
}

fn validate_budget<'a>(types: &Types, items: impl Iterator<Item = &'a Expr>) -> Result<()> {
    let mut remaining = BUDGET;
    for item in items {
        expand(types, item, &BTreeMap::new(), &mut remaining, false)?;
    }
    Ok(())
}

fn variable(pos: &Pos, n: &str) -> Expr {
    Expr {
        pos: pos.clone(),
        kind: E::Var(n.into()),
    }
}

pub(super) fn conditions(ty: &Type, actual: &Expr) -> Result<Vec<Expr>> {
    let mut items = vec![];
    let mut base = ty;
    while let Type::Refined(r) = base {
        let bindings = BTreeMap::from([(r.binder.clone(), actual)]);
        for e in r.conditions.iter().rev() {
            items.push(facts::replace(e, &bindings, true)?);
        }
        base = &r.base;
    }
    items.reverse();
    Ok(items)
}

// Validate all declaration sites, even in a module without functions.
// Use the owner's module for field visibility, without introducing runtime code.
pub(super) fn validate_declarations(
    program: &Program,
    types: &Types,
    context: &effects::Context,
) -> Result<()> {
    fn visit(owner: &str, ty: &Type, types: &Types, context: &effects::Context) -> Result<()> {
        let r = match ty {
            Type::Refined(r) => r,
            Type::List(item) => return visit(owner, item, types, context),
            Type::Tuple(items) => {
                for part in items {
                    visit(owner, part, types, context)?;
                }
                return Ok(());
            }
            _ => return Ok(()),
        };
        let f = Function {
            pure: false,
            strict: false,
            outputs: vec![],
            generics: vec![],
            asynchronous: false,
            external: false,
            public: false,
            requires: vec![],
            ensures: vec![],
            pos: r.conditions[0].pos.clone(),
            name: owner.to_string(),
            params: vec![],
            result: Type::Void,
            failures: vec![],
            body: vec![],
            test: false,
        };
        let mut checker = Checker {
            types,
            f: &f,
            effects: Effects::new(context, &f, 0),
            in_attempt: false,
            in_group: false,
            checking_constraint: false,
            depth: 0,
            facts: Facts::default(),
        };
        checker.validate_refinement(&Vec::new(), ty)
    }
    for n in &program.nominal {
        if let Some(ty) = &n.refinement {
            visit(&n.name, ty, types, context)?;
        } else {
            for item in &n.variants {
                visit(&n.name, &item.ty, types, context)?;
            }
        }
    }
    for r in &program.records {
        for field in &r.fields {
            visit(&r.name, &field.ty, types, context)?;
        }
    }
    Ok(())
}

impl Checker<'_> {
    fn check_constraint(&mut self, env: &Env, e: &Expr) -> Result<Expr> {
        let expanded = proof(self.types, e)?;
        self.typed(env, e, &Type::Bool)?;
        self.checking_constraint = true;
        let checked = self.typed(env, &expanded, &Type::Bool);
        self.checking_constraint = false;
        checked?;
        Ok(expanded)
    }

    pub(super) fn strict_signature(&mut self, env: &Env) -> Result<()> {
        let f = self.f;

        let mut post_env = env.clone();
        for (i, n) in f.outputs.iter().enumerate() {
            let ty = match &f.result {
                Type::Tuple(parts) if f.outputs.len() > 1 => &parts[i],
                t => t,
            };
            if *ty == Type::Void {
                return Err(f.pos.issue("E0501", "cannot name a void result"));
            }
            define(&mut post_env, &f.pos, n, ty.clone(), false)?;
        }
        if f.name == "main" && !f.requires.is_empty() {
            return Err(f.pos.issue("E0501", "main cannot have preconditions"));
        }
        for e in &f.requires {
            let test = self.check_constraint(env, e)?;
            if self.facts.truth(&test) == Some(false) {
                return Err(e.pos.issue("E0501", "precondition is false"));
            }
            self.facts.assume(&test, true);
        }
        let saved = self.facts.clone();
        for e in &f.ensures {
            let test = self.check_constraint(&post_env, e)?;
            self.facts.assume(&test, true);
        }
        self.facts = saved;
        Ok(())
    }

    pub(super) fn prove_outputs(&mut self, value: Option<(&Expr, &Value)>) -> Result<()> {
        let Some((expr, v)) = value else {
            return Ok(());
        };
        // Result names aren't locals. Use fresh proof keys so that a local
        // with the same spelling can never supply evidence for a return.
        let mut scope = BTreeMap::new();
        let mut actuals = BTreeMap::new();
        let keys: Vec<_> = self
            .f
            .outputs
            .iter()
            .enumerate()
            .map(|(i, _)| variable(&expr.pos, &format!("$return{i}")))
            .collect();
        for (name, key) in self.f.outputs.iter().zip(&keys) {
            scope.insert(name.clone(), key);
        }
        if let [name] = &self.f.outputs[..] {
            actuals.insert(name.clone(), expr);
            self.facts.bind("$return0", &self.f.result, expr);
            if let Some(bounds) = v.range {
                self.facts.restrict("$return0", bounds);
            }
            self.assume_postconditions(expr, Some("$return0"))?;
        } else if let E::Call(n, args, _) = &expr.kind {
            if n == "$tuple" && !args.iter().any(|a| facts::has_borrow(&a.value)) {
                for (name, arg) in self.f.outputs.iter().zip(args) {
                    actuals.insert(name.clone(), &arg.value);
                }
            }
        }
        for (e, test) in self
            .f
            .ensures
            .iter()
            .zip(&self.types.signatures[&self.f.name].ensures)
        {
            let synthetic = facts::replace(test, &scope, true)?;
            let direct = actuals.len() == scope.len()
                && self.facts.truth(&facts::replace(test, &actuals, true)?) == Some(true);
            if !direct && self.facts.truth(&synthetic) != Some(true) {
                return Err(expr
                    .pos
                    .issue("E0501", format!("cannot prove postcondition ({})", e.pos)));
            }
        }
        Ok(())
    }

    pub(super) fn assume_binding(&mut self, ty: &Type, name: &str, pos: &Pos) -> Result<()> {
        if !matches!(ty, Type::Refined(_)) {
            return Ok(());
        }
        for c in conditions(ty, &variable(pos, name))? {
            self.facts.assume(&proof(self.types, &c)?, true);
        }
        Ok(())
    }

    pub(super) fn assume_type(&mut self, ty: &Type, e: &Expr) -> Result<()> {
        if let Type::Refined(r) = ty {
            if r.local {
                return Ok(());
            }
            for c in conditions(ty, e)? {
                self.facts.assume(&proof(self.types, &c)?, true);
            }
        }
        Ok(())
    }

    pub(super) fn prove_type(&mut self, ty: &Type, e: &Expr, v: &Value) -> Result<()> {
        if !matches!(ty, Type::Refined(_)) {
            return Ok(());
        }
        let mut base = ty;
        let mut evidence = Facts::default();
        if let Some(source) = &v.refinement {
            for c in conditions(source, &variable(&e.pos, "$value"))? {
                evidence.assume(&proof(self.types, &c)?, true);
            }
        }
        if let E::Call(n, ..) = &e.kind {
            if let Some(sig) = self.types.signatures.get(n) {
                if !sig.ensures.is_empty() {
                    let saved = std::mem::replace(&mut self.facts, evidence);
                    self.assume_postconditions(e, Some("$value"))?;
                    evidence = std::mem::replace(&mut self.facts, saved);
                }
            }
        }
        if let Some(bounds) = v.range {
            evidence.restrict("$value", bounds);
        }
        while let Type::Refined(r) = base {
            for c in &r.conditions {
                let test = proof(self.types, c)?;
                let actual = facts::replace(&test, &BTreeMap::from([(r.binder.clone(), e)]), true)?;
                if self.facts.truth(&actual) != Some(true) {
                    let snapshot = variable(&e.pos, "$value");
                    let substituted = facts::replace(
                        &test,
                        &BTreeMap::from([(r.binder.clone(), &snapshot)]),
                        true,
                    )?;
                    if evidence.truth(&substituted) != Some(true) {
                        return Err(e
                            .pos
                            .issue("E0501", format!("cannot prove refinement {}", r.name)));
                    }
                }
            }
            base = &r.base;
        }
        Ok(())
    }

    pub(super) fn validate_refinement(&mut self, env: &Env, ty: &Type) -> Result<()> {
        match ty {
            Type::List(t) | Type::Borrow(t) => self.validate_refinement(env, t)?,
            Type::Tuple(ts) => {
                for t in ts {
                    self.validate_refinement(env, t)?;
                }
            }
            Type::Refined(r) => {
                self.validate_refinement(env, r.base.storage())?;
                if self.types.resource(r.base.storage())
                    || matches!(
                        r.base.storage(),
                        Type::Void | Type::Borrow(_) | Type::Index(_, _)
                    )
                {
                    return Err(r.conditions[0]
                        .pos
                        .issue("E0501", "expected copyable refinement base"));
                }
                let mut scope = if r.local { env.clone() } else { Vec::new() };
                let at = &r.conditions[0].pos;
                define(&mut scope, at, &r.binder, r.base.clone(), false)?;
                let saved = std::mem::take(&mut self.facts);
                let all = conditions(ty, &variable(at, &r.binder))?;
                validate_budget(self.types, all.iter())?;
                for c in all {
                    let test = self.check_constraint(&scope, &c)?;
                    self.facts.assume(&test, true);
                }
                self.facts = saved;
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn test_type(&mut self, env: &Env, expr: &Expr, rhs: &Expr) -> Result<Value> {
        let E::Bytes(bytes) = &rhs.kind else {
            return Err(rhs.pos.error("expected a refinement type"));
        };
        let name = std::str::from_utf8(bytes).unwrap_or_default();
        let ty = self
            .types
            .refinements
            .get(name)
            .ok_or_else(|| rhs.pos.error(format!("unknown refinement '{name}'")))?;
        let v = self.typed(env, expr, ty.storage())?;
        let mut scope = env.clone();
        let temp = "__checked_value";
        define(&mut scope, &expr.pos, temp, ty.storage().clone(), false)?;
        if let E::Var(_) = &expr.kind {
            let conditions = conditions(ty, expr)?;
            if conditions.iter().all(|c| {
                proof(self.types, c).is_ok_and(|test| self.facts.truth(&test) == Some(true))
            }) {
                return Ok(Value::new("true".into(), Type::Bool));
            }
        }
        let mut tests = vec![];
        let saved = self.facts.clone();
        for c in conditions(ty, &variable(&expr.pos, temp))? {
            tests.push(self.typed(&scope, &c, &Type::Bool)?.code);
            self.facts.assume(&proof(self.types, &c)?, true);
        }
        self.facts = saved;
        Ok(Value::new(
            format!("{{let v_{temp}={}; {}}}", v.code, tests.join(" && ")),
            Type::Bool,
        ))
    }

    pub(super) fn assume_condition(&mut self, expr: &Expr, value: bool) -> Result<()> {
        match &expr.kind {
            E::Unary(op, a) if op == "!" => return self.assume_condition(a, !value),
            E::Binary(op, a, b) if (op == "&&" && value) || (op == "||" && !value) => {
                self.assume_condition(a, value)?;
                self.facts.forget_borrows(b);
                return self.assume_condition(b, value);
            }
            E::Binary(op, a, b) if op == "satisfies" && value => {
                if let E::Bytes(bytes) = &b.kind {
                    if let Some(ty) = self
                        .types
                        .refinements
                        .get(std::str::from_utf8(bytes).unwrap_or_default())
                    {
                        if facts::path(a).is_some() {
                            self.assume_type(ty, a)?;
                        }
                    }
                }
                return Ok(());
            }
            E::Call(n, ..) if self.types.signatures.get(n).is_some_and(|s| s.pure) => {
                if let Ok(test) = proof(self.types, expr) {
                    self.facts.assume(&test, value);
                }
                return Ok(());
            }
            _ => {}
        }
        self.facts.assume(expr, value);
        Ok(())
    }
}
