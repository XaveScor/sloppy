//! Match coverage is checked in the Sloppy domain, including refined
//! integers whose native storage admits additional values.
use super::*;

#[derive(Default)]
struct Coverage {
    intervals: BTreeMap<i128, i128>,
    strings: BTreeSet<Vec<u8>>,
    variants: BTreeSet<usize>,
    fallback: bool,
}

impl Coverage {
    fn insert(&mut self, pos: &Pos, lo: i128, hi: i128) -> Result<()> {
        if lo > hi {
            return Err(pos.issue("E0101", "empty match range"));
        }
        if self
            .intervals
            .range(..=hi)
            .next_back()
            .is_some_and(|(_, end)| *end >= lo)
        {
            return Err(pos.error("duplicate or overlapping match pattern"));
        }
        self.intervals.insert(lo, hi);
        Ok(())
    }

    fn complete(&self, ty: &Type, types: &Types) -> bool {
        if self.fallback {
            return true;
        }
        let domain = match ty {
            Type::Record(n) => {
                return types
                    .nominal
                    .get(n)
                    .is_some_and(|v| self.variants.len() == v.len())
            }
            Type::Bool => Interval { lo: 0, hi: 1 },
            _ => match ty.bounds() {
                Some(bounds) => bounds,
                None => return false,
            },
        };
        let mut next = domain.lo;
        for (&start, &end) in &self.intervals {
            if start > next {
                return false;
            }
            next = end + 1;
        }
        next > domain.hi
    }

    fn literal(&mut self, ty: &Type, pattern: &Pattern) -> Result<String> {
        let pos = &pattern.start.pos;
        let invalid = || pos.error(format!("expected a literal pattern for {ty}"));
        if ty.string() {
            let s = match &pattern.start.kind {
                E::Str(s) => s,
                E::Bytes(s) if ty.is_bytes() => s,
                _ => return Err(invalid()),
            };
            if pattern.end.is_some() {
                return Err(invalid());
            }
            if !self.strings.insert(s.clone()) {
                return Err(pos.error("duplicate match pattern"));
            }
            return Ok(format!("{s:?}"));
        }
        if ty == &Type::Bool {
            let E::Bool(b) = pattern.start.kind else {
                return Err(invalid());
            };
            if pattern.end.is_some() {
                return Err(invalid());
            }
            self.insert(pos, b as i128, b as i128)?;
            return Ok(b.to_string());
        }
        let domain = ty.bounds().ok_or_else(invalid)?;
        let endpoint = |e: &Expr| match e.kind {
            E::Int(n) => Ok(n),
            E::Byte(b) if ty.base() == Type::BYTE => Ok(i128::from(b)),
            E::Constant(kind, n) if ty.base() == kind.ty() => Ok(n),
            _ => Err(e
                .pos
                .error(format!("expected an integer literal of type {ty}"))),
        };
        let lo = endpoint(&pattern.start)?;
        let hi = if let Some(end) = &pattern.end {
            endpoint(end)? - i128::from(!pattern.inclusive)
        } else {
            lo
        };
        if lo < domain.lo || hi > domain.hi {
            return Err(pos.issue("E0101", format!("match pattern out of range for {ty}")));
        }
        self.insert(pos, lo, hi)?;
        Ok(if lo == hi {
            lo.to_string()
        } else {
            format!("{lo}..={hi}")
        })
    }
}

impl Checker<'_> {
    // Match on the original value once. Widen for the comparison before
    // converting, so even i64::MIN and u64::MAX take the correct branch.
    pub(super) fn checked_pattern(
        &self,
        env: &Env,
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
            || (target == source && matches!(target, Type::Number(_, None)))
        {
            return Err(pos.error("if let requires a nominal type or a checked numeric narrowing"));
        }
        target.validate_index(pos, env.iter().map(|l| (l.name.as_str(), &l.ty)))?;
        let test = match target {
            Type::Index(kind, name) => {
                let len = format!("v_{name}.len() as i128");
                match kind {
                    IndexKind::Index => format!("n >= 0 && n < {len}"),
                    IndexKind::LastIndex => format!("n >= 0 && n == {len} - 1"),
                    IndexKind::Offset => format!("n >= 0 && n <= {len}"),
                }
            }
            _ => {
                let Interval { lo, hi } = target.bounds().unwrap();
                format!("n >= {lo} && n <= {hi}")
            }
        };
        Ok((
            format!("raw if {{ let n = raw as i128; {test} }}"),
            format!("raw as {}", target.rust()),
        ))
    }

    fn case_headers<T>(
        &self,
        pos: &Pos,
        subject: &Value,
        cases: &[Case<T>],
    ) -> Result<Vec<String>> {
        let ty = &subject.ty;
        let variants = if let Type::Record(name) = ty {
            self.types.nominal.get(name)
        } else {
            None
        };
        if variants.is_none() && !ty.numeric() && !ty.string() && *ty != Type::Bool {
            return Err(pos.error(format!("cannot match on {ty}")));
        }
        let mut seen = Coverage::default();
        let mut headers = vec![];
        for case in cases {
            let pos = &case.pos;
            if seen.fallback {
                return Err(pos.issue("E0402", "unreachable match arm after else"));
            }
            let header = match &case.selector {
                Selector::Else => {
                    if variants.is_some() {
                        return Err(pos.error("nominal match requires explicit alternatives"));
                    }
                    if seen.complete(ty, self.types) {
                        return Err(pos.issue("E0402", "unreachable else arm"));
                    }
                    seen.fallback = true;
                    "_ => {".to_string()
                }
                Selector::Values(patterns) => {
                    let values = patterns
                        .iter()
                        .map(|p| seen.literal(ty, p))
                        .collect::<Result<Vec<_>>>()?;
                    format!("{} => {{", values.join(" | "))
                }
                Selector::Variant(name, target) => {
                    let (i, variant) = variants
                        .and_then(|vs| vs.iter().enumerate().find(|(_, v)| v.ty == *target))
                        .ok_or_else(|| {
                            pos.error(format!("'{target}' is not an alternative of '{ty}'"))
                        })?;
                    if !seen.variants.insert(i) {
                        return Err(pos.error(format!("duplicate match arm for '{target}'")));
                    }
                    let payload = if variant.indirect {
                        "Rc::unwrap_or_clone(payload)"
                    } else {
                        "payload"
                    };
                    format!(
                        "{}::V{i}(payload) => {{ let v_{name} = {payload};",
                        ty.rust()
                    )
                }
            };
            headers.push(header);
        }
        if !seen.complete(ty, self.types) {
            return Err(pos.error(format!("non-exhaustive match on '{ty}'")));
        }
        Ok(headers)
    }

    fn match_code<T>(value: Value, cases: &[Case<T>]) -> (String, &'static str) {
        let view = if value.ty.string() { ".bytes()" } else { "" };
        // Only refined domains may leave native storage values uncovered.
        let tail = if value.ty.bounds() != value.ty.base().bounds()
            && !cases.iter().any(|c| matches!(c.selector, Selector::Else))
        {
            "_ => unreachable!(), }"
        } else {
            "}"
        };
        (format!("match ({}){view} {{", value.code), tail)
    }

    pub(super) fn choice(
        &mut self,
        env: &Env,
        pos: &Pos,
        subject: &Expr,
        cases: &[Case<Expr>],
        expected: Option<&Type>,
        destination: bool,
    ) -> Result<Value> {
        let value = self.expr(env, subject, None)?;
        let headers = self.case_headers(pos, &value, cases)?;
        let (mut code, tail) = Self::match_code(value, cases);
        let initial = self.facts.clone();
        let mut after = None;
        let mut result: Option<Type> = None;
        let mut range: Option<Interval> = None;
        let mut index = None;
        for (case, header) in cases.iter().zip(headers) {
            self.facts.clone_from(&initial);
            let mut inner = env.clone();
            if let Selector::Variant(name, ty) = &case.selector {
                self.bind_pattern(&mut inner, &case.pos, name, ty)?;
            }
            let branch = match expected {
                Some(ty) if destination => self.typed(&inner, &case.action, ty)?,
                _ => self.expr(&inner, &case.action, expected.or(result.as_ref()))?,
            };
            if let Some(ty) = &result {
                branch.expect_base(&case.action.pos, ty)?;
                if index != branch.index {
                    index = None;
                }
            } else {
                result = Some(branch.ty.base());
                index = branch.index;
            }
            if let Some(bounds) = branch.range {
                range = Some(match range {
                    Some(old) => Interval {
                        lo: old.lo.min(bounds.lo),
                        hi: old.hi.max(bounds.hi),
                    },
                    None => bounds,
                });
            }
            if let Selector::Variant(name, _) = &case.selector {
                self.facts.forget(name);
            }
            self.join_facts(&mut after);
            writeln!(code, "{header} {} }},", branch.code).unwrap();
        }
        code.push_str(tail);
        self.facts = after.unwrap();
        Ok(Value {
            code,
            ty: result.unwrap(),
            range,
            index,
        })
    }

    pub(super) fn select(
        &mut self,
        env: &mut Env,
        pos: &Pos,
        subject: &Expr,
        cases: &[Case<Block>],
        depth: usize,
    ) -> Result<(String, bool)> {
        let value = self.expr(env, subject, None)?;
        let headers = self.case_headers(pos, &value, cases)?;
        let (mut code, tail) = Self::match_code(value, cases);
        let initial = self.facts.clone();
        let mut after = None;
        for (case, header) in cases.iter().zip(headers) {
            self.facts.clone_from(&initial);
            if matches!(case.selector, Selector::Variant(..)) {
                return Err(case.pos.error("expected a literal match pattern"));
            }
            let (body, continues) = self.block(env, &case.action, depth)?;
            writeln!(code, "{header} {body} }},").unwrap();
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
