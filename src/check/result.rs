use super::*;

impl Checker<'_> {
    pub(super) fn unpack(
        &mut self,
        env: &mut Env,
        pos: &Pos,
        names: &[String],
        expr: &Expr,
    ) -> Result<String> {
        let value = self.unpack_value(env, expr)?;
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
        self.types.contracts.after(&mut self.facts, expr, names)?;
        self.effects.routes.unpacked.insert(pos.clone(), parts);
        Ok(format!("let ({})={};", bindings.join(","), value.code))
    }
}
