use super::*;

impl Checker<'_> {
    // Only computing arguments is nested. A match arm starts after the
    // attempt, so a handler is free to make a new fallible call.
    pub(super) fn result_call(
        &mut self,
        env: &Env,
        pos: &Pos,
        name: &str,
        args: &[Arg],
    ) -> Result<Value> {
        if self.in_attempt && !self.f.bootstrap {
            return Err(pos.issue("E0202", "nested try is not allowed"));
        }
        let previous = std::mem::replace(&mut self.in_attempt, true);
        let result = self.call(env, pos, name, args);
        self.in_attempt = previous;
        result
    }

    pub(super) fn tuple(
        &mut self,
        env: &Env,
        pos: &Pos,
        args: &[Arg],
        expected: Option<&Type>,
        unpack: bool,
    ) -> Result<Value> {
        let context = match expected {
            Some(Type::Tuple(parts)) if parts.len() == args.len() => Some(parts),
            Some(Type::Tuple(_)) => return Err(pos.error("tuple arity mismatch")),
            _ => None,
        };
        let mut codes = vec![];
        let mut types = vec![];
        for (i, a) in args.iter().enumerate() {
            let v = if let Some(items) = context {
                self.typed(env, &a.value, &items[i])?
            } else {
                self.expr(env, &a.value, None)?
            };
            if v.ty == Type::Void
                || matches!(v.ty, Type::Borrow(_))
                || (!unpack && self.types.resource(&v.ty))
            {
                return Err(a.value.pos.issue("E0705", "invalid tuple element"));
            }
            codes.push(v.code);
            types.push(context.map_or_else(|| v.ty.base(), |items| items[i].clone()));
        }
        Ok(Value::new(
            format!("({})", codes.join(",")),
            Type::Tuple(types),
        ))
    }

    pub(super) fn unpack(
        &mut self,
        env: &mut Env,
        pos: &Pos,
        names: &[String],
        expr: &Expr,
    ) -> Result<String> {
        let value = match &expr.kind {
            E::Call(n, args, _) if n == "$tuple" => self.tuple(env, pos, args, None, true)?,
            _ => self.expr(env, expr, None)?,
        };
        if let [name] = names {
            if name == "_" || value.ty == Type::Void {
                return Err(pos.error("expected a named, non-void result"));
            }
            if matches!(&value.ty, Type::Tuple(items) if items.iter().any(|t| self.types.resource(t) || *t == Type::Void))
            {
                return Err(pos.issue("E0705", "destructure this result directly"));
            }
            self.bind_pattern(env, pos, name, &value.ty)?;
            self.exceptions
                .routes
                .unpacked
                .insert(pos.clone(), vec![value.ty]);
            self.assume_postconditions(expr, Some(name))?;
            return Ok(format!("let mut v_{name}={};", value.code));
        }
        let Type::Tuple(parts) = value.ty else {
            return Err(pos.error("destructuring requires a tuple"));
        };
        if parts.len() != names.len() {
            return Err(pos.error("tuple binding arity mismatch"));
        }
        let mut bindings = vec![];
        for (name, ty) in names.iter().zip(&parts) {
            if name == "_" {
                if self.types.resource(ty) {
                    return Err(pos.issue("E0702", "cannot discard a resource"));
                }
                bindings.push("_".into());
            } else {
                if *ty == Type::Void {
                    return Err(pos.error("cannot bind void"));
                }
                self.bind_pattern(env, pos, name, ty)?;
                bindings.push(format!("mut v_{name}"));
            }
        }
        self.exceptions.routes.unpacked.insert(pos.clone(), parts);
        Ok(format!("let ({})={};", bindings.join(","), value.code))
    }

    // Evaluate each operation exactly once. Only the success path can move
    // a payload into the enclosing scope. On failure consume temporaries in
    // reverse acquisition order before entering any user-written arm.
    pub(super) fn attempt(
        &mut self,
        env: &Env,
        pos: &Pos,
        args: &[Arg],
        cases: &[Case<Expr>],
    ) -> Result<Value> {
        if cases.is_empty() {
            return Err(pos.issue("E0202", "grouped try requires match"));
        }
        let group = args.len() > 1;
        let outer = std::mem::replace(&mut self.in_group, group);
        let mut statuses = vec![];
        let mut outputs = vec![];
        let mut calls = vec![];
        let mut setup = String::new();
        for (i, arg) in args.iter().enumerate() {
            let site = &arg.value.pos;
            let E::Call(name, params, mode) = &arg.value.kind else {
                return Err(site.error("expected a Result call"));
            };
            if group && mode.propagate {
                return Err(site.issue("E0202", "nested try"));
            }
            let sig = self
                .types
                .signatures
                .get(name)
                .filter(|s| !s.throws.is_empty())
                .ok_or_else(|| site.issue("E0202", "try requires a Result call"))?;
            if mode.awaited != sig.asynchronous || (mode.awaited && !self.f.asynchronous) {
                return Err(site.issue("E0301", "invalid await in try match"));
            }
            let v = self.result_call(env, site, name, params)?;
            writeln!(setup, "let outcome{i}={};", v.code).unwrap();
            outputs.push(v.ty);
            statuses.push(Type::Record(Types::status_name(&sig.throws, group)));
            calls.push((name, sig, site));
        }
        self.in_group = outer;
        let pack = |parts: Vec<String>| {
            if group {
                format!("({})", parts.join(","))
            } else {
                parts[0].clone()
            }
        };
        let status = if group {
            Type::Tuple(statuses.clone())
        } else {
            statuses[0].clone()
        };
        let all_void = group && outputs.iter().all(|t| *t == Type::Void);
        let output = if all_void {
            Type::Void
        } else if group {
            Type::Tuple(outputs)
        } else {
            outputs.remove(0)
        };
        let (headers, missing) = self.product_headers(pos, &status, cases, group, !group)?;
        let ids = |prefix: &str| pack((0..args.len()).map(|i| format!("{prefix}{i}")).collect());
        let done = pack(
            calls
                .iter()
                .enumerate()
                .map(|(i, (name, _, _))| format!("{}::Done(ok{i})", rust_id("out", name)))
                .collect(),
        );
        let mut code = format!(
            "{{ {setup} match {} {{ {done}=>{}, {}=>{{",
            ids("outcome"),
            if all_void { "()".into() } else { ids("ok") },
            ids("failed")
        );
        for (i, (name, sig, site)) in calls.iter().enumerate().rev() {
            let out = rust_id("out", name);
            let status = statuses[i].rust();
            write!(code, "let status{i}: {status}=match failed{i} {{").unwrap();
            if group {
                write!(
                    code,
                    "{out}::Done(value)=>{{drop(value); {status}::V0(s_Success{{}})}},"
                )
                .unwrap();
            } else {
                write!(code, "{out}::Done(_)=>unreachable!(),").unwrap();
            }
            for (j, err) in sig.throws.iter().enumerate() {
                write!(code, "{out}::{}(error)=>", rust_id("err", err)).unwrap();
                if missing.contains(&j) {
                    let jump = self
                        .exceptions
                        .forward(self.types, self.f, site, name, err)?;
                    self.exceptional(env, site);
                    write!(code, "{jump},").unwrap();
                } else {
                    write!(code, "{status}::V{}(error),", j + usize::from(group)).unwrap();
                }
            }
            code.push_str("};");
        }
        write!(code, "match {} {{", ids("status")).unwrap();
        let success = self.facts.clone();
        let mut after = Some(success.clone());
        for (case, header) in cases.iter().zip(headers) {
            self.facts.clone_from(&success);
            let mut inner = env.clone();
            for (name, t) in &header.bindings {
                self.bind_pattern(&mut inner, &case.pos, name, t)?;
            }
            code.push_str(&header.code);
            let falls = if let E::Block(body) = &case.action.kind {
                let (body, falls) = self.block(&mut inner, body, self.depth)?;
                if falls && output != Type::Void {
                    return Err(case.pos.error("handler must yield a value or exit"));
                }
                code.push_str(&body);
                falls
            } else {
                let v = self.typed(&inner, &case.action, &output)?;
                code.push_str(&v.code);
                true
            };
            code.push_str("},");
            for (name, _) in &header.bindings {
                self.facts.forget(name);
            }
            if falls {
                self.join_facts(&mut after);
            }
        }
        self.facts = after.unwrap();
        code.push_str("_=>unreachable!(), } } } }");
        Ok(Value::new(code, output))
    }
}
