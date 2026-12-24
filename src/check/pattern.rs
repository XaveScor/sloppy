//! Match coverage is checked in the Sloppy domain, including refined
//! integers whose native storage admits additional values.
use super::*;

impl Checker<'_> {
    // Check representability before testing a refinement.
    pub(super) fn checked_pattern(
        &self,
        pos: &Pos,
        source: &Type,
        target: &Type,
    ) -> Result<(String, String)> {
        if let Type::Record(name) = source {
            let (i, variant) = self
                .types
                .nominal
                .get(name)
                .and_then(|items| items.iter().enumerate().find(|(_, v)| v.ty == *target))
                .ok_or_else(|| {
                    pos.error(format!("'{target}' is not an alternative of '{source}'"))
                })?;
            let payload = if variant.indirect {
                "Rc::unwrap_or_clone(payload)"
            } else {
                "payload"
            };
            return Ok((format!("{}::V{i}(payload)", source.rust()), payload.into()));
        }
        if !source.numeric()
            || !target.numeric()
            || (target == source && matches!(target, Type::Number(_)))
        {
            return Err(pos.error("if let requires a nominal type or a checked numeric narrowing"));
        }
        let Interval { lo, hi } = target.bounds().unwrap();
        let test = format!("n >= {lo} && n <= {hi}");
        Ok((
            format!(
                "raw if {}::try_from(raw).is_ok_and(|n| {test})",
                target.rust()
            ),
            format!("raw as {}", target.rust()),
        ))
    }

    fn prepare_match<T>(
        &mut self,
        env: &Env,
        pos: &Pos,
        subject: &Expr,
        cases: &[Case<T>],
    ) -> Result<(String, &'static str, Vec<super::product::Header>)> {
        let value = self.expr(env, subject)?;
        if self.types.resource(&value.ty)
            || matches!(&value.ty,Type::Tuple(items) if items.iter().any(|t|self.types.resource(t)))
        {
            return Err(pos.error("cannot match on a resource"));
        }
        let (headers, _) = self.product_headers(pos, &value.ty, cases, false, false)?;
        // A refined integer can inhabit only part of its native storage.
        // Guards on string elements are also opaque to the backend.
        let tail = if (value.ty.bounds() != value.ty.base().bounds()
            || matches!(value.ty, Type::Tuple(_)))
            && !cases
                .iter()
                .any(|c| matches!(c.selector, Selector::Else | Selector::Capture(_)))
        {
            "_ => unreachable!(), }"
        } else {
            "}"
        };
        Ok((format!("match ({}) {{", value.code), tail, headers))
    }

    pub(super) fn select(
        &mut self,
        env: &mut Env,
        pos: &Pos,
        subject: &Expr,
        cases: &[Case<Block>],
        depth: usize,
    ) -> Result<(String, bool)> {
        let (mut code, tail, headers) = self.prepare_match(env, pos, subject, cases)?;
        let initial = self.facts.clone();
        let mut after = None;
        for (case, header) in cases.iter().zip(headers) {
            self.facts.clone_from(&initial);
            let mut inner = env.clone();
            for (name, ty) in &header.bindings {
                self.bind_pattern(&mut inner, &case.pos, name, ty)?;
            }
            let (body, continues) = self.block(&mut inner, &case.action, depth)?;
            for (name, _) in &header.bindings {
                self.facts.forget(name);
            }
            writeln!(code, "{} {body} }},", header.code).unwrap();
            if continues {
                self.join_facts(&mut after);
            }
        }
        code.push_str(tail);
        code.push('\n');
        let falls = after.is_some();
        self.facts = after.unwrap_or_default();
        Ok((code, falls))
    }
}
