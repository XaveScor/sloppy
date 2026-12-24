//! Type the source and proof expressions requested by Sloppy. Only the
//! original expressions are used when emitting executable guards.
use super::*;
use crate::frontend::contracts::{variable, Check};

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
            bindings: None,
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
    fn type_clause(&mut self, env: &Env, check: Check) -> Result<()> {
        self.typed(env, &check.original, &Type::Bool)?;
        self.checking_constraint = true;
        let result = self.typed(env, &check.expanded, &Type::Bool);
        self.checking_constraint = false;
        result?;
        check.accept(&mut self.facts)
    }

    pub(super) fn strict_signature(&mut self, env: &Env) -> Result<()> {
        let f = self.f;
        let mut post_env = env.clone();
        for (i, n) in f.outputs.iter().enumerate() {
            let ty = match &f.result {
                Type::Tuple(parts) if f.outputs.len() > 1 => &parts[i],
                t => t,
            };
            define(&mut post_env, &f.pos, n, ty.clone(), false)?;
        }
        for check in self.types.contracts.clauses(f, false) {
            self.type_clause(env, check)?;
        }
        let saved = self.facts.clone();
        for check in self.types.contracts.clauses(f, true) {
            self.type_clause(&post_env, check)?;
        }
        self.facts = saved;
        Ok(())
    }

    pub(super) fn assume_binding(&mut self, ty: &Type, name: &str, pos: &Pos) -> Result<()> {
        if matches!(ty, Type::Refined(_)) {
            self.types
                .contracts
                .assume_type(&mut self.facts, ty, &variable(pos, name))?;
        }
        Ok(())
    }

    pub(super) fn assume_condition(&mut self, expr: &Expr, value: bool) -> Result<()> {
        self.types.contracts.assume(&mut self.facts, expr, value)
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
                let at = &r.conditions[0].pos;
                let base = r.base.storage();
                let copyable =
                    !self.types.resource(base) && !matches!(base, Type::Void | Type::Borrow(_));
                let checks = self.types.contracts.refinement(ty, at, copyable)?;
                let mut scope = if r.local { env.clone() } else { Vec::new() };
                define(&mut scope, at, &r.binder, r.base.clone(), false)?;
                let saved = std::mem::take(&mut self.facts);
                for check in checks {
                    self.type_clause(&scope, check)?;
                }
                self.facts = saved;
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn test_type(&mut self, env: &Env, expr: &Expr, rhs: &Expr) -> Result<Value> {
        let name = self.types.contracts.tested_type(rhs)?;
        let ty = &self.types.refinements[&name];
        let v = self.typed(env, expr, ty.storage())?;
        let mut scope = env.clone();
        let temp = "__checked_value";
        define(&mut scope, &expr.pos, temp, ty.storage().clone(), false)?;
        if self.types.contracts.proven(&self.facts, ty, expr)? {
            return Ok(Value::new("true".into(), Type::Bool));
        }
        let mut tests = vec![];
        let saved = self.facts.clone();
        for check in self
            .types
            .contracts
            .guards(ty, &variable(&expr.pos, temp))?
        {
            tests.push(self.typed(&scope, &check.original, &Type::Bool)?.code);
            check.accept(&mut self.facts)?;
        }
        self.facts = saved;
        Ok(Value::new(
            format!("{{let v_{temp}={}; {}}}", v.code, tests.join(" && ")),
            Type::Bool,
        ))
    }
}
