// A row denotes a Cartesian product of intervals. Subtract the covered
// regions instead of generating every combination of error variants.
use super::*;

type Row = Vec<Interval>;

fn subtract(row: &Row, mask: &Row, out: &mut Vec<Row>) -> bool {
    debug_assert_eq!(row.len(), mask.len());
    let mut middle = row.clone();
    for (x, y) in middle.iter_mut().zip(mask) {
        let Some(common) = x.intersect(*y) else {
            out.push(row.clone());
            return false;
        };
        *x = common;
    }
    let mut rest = row.clone();
    for (i, r) in middle.iter().enumerate() {
        if rest[i].lo < r.lo {
            let mut left = rest.clone();
            left[i].hi = r.lo.prev();
            out.push(left);
        }
        if rest[i].hi > r.hi {
            let mut right = rest.clone();
            right[i].lo = r.hi.next();
            out.push(right);
        }
        rest[i] = *r;
    }
    true
}

#[derive(Default)]
pub(crate) struct Header {
    pub code: String,
    pub bindings: Vec<(String, Type)>,
    guards: Vec<String>,
    setup: String,
    row: Row,
    alternatives: Vec<Row>,
}

struct Matrix<'a> {
    types: &'a Types,
    strings: BTreeMap<Vec<u8>, Int>,
}

impl Matrix<'_> {
    fn literal(&mut self, ty: &Type, pattern: &Pattern) -> Result<(String, Interval)> {
        let pos = &pattern.start.pos;
        let invalid = || pos.error(format!("expected a literal pattern for {ty}"));
        if ty.string() {
            let s = match pattern.start.literal() {
                Some(Literal::Str(s)) => s,
                Some(Literal::Bytes(s)) if ty.is_bytes() => s,
                _ => return Err(invalid()),
            };
            if pattern.end.is_some() {
                return Err(invalid());
            }
            let id = Int::from(self.strings.len() as u128);
            let key = *self.strings.entry(s.clone()).or_insert(id);
            return Ok((format!("{s:?}"), Interval::point(key)));
        }
        if ty == &Type::Bool {
            let Some(Literal::Bool(b)) = pattern.start.literal() else {
                return Err(invalid());
            };
            if pattern.end.is_some() {
                return Err(invalid());
            }
            return Ok((b.to_string(), Interval::point(Int::from(b as u128))));
        }
        let domain = ty.bounds().ok_or_else(invalid)?;
        let endpoint = |e: &Expr| match e.literal() {
            Some(Literal::Int(n)) => Ok(n),
            Some(Literal::Byte(b)) if ty.base() == Type::BYTE => Ok(Int::from(b as u128)),
            Some(Literal::Constant(kind, n)) if ty.base() == kind.ty() => Ok(n),
            _ => Err(e
                .pos
                .error(format!("expected an integer literal of type {ty}"))),
        };
        let lo = endpoint(&pattern.start)?;
        let hi = if let Some(end) = &pattern.end {
            endpoint(end)?
                .checked(b'-', Int::from(!pattern.inclusive as u128))
                .ok_or_else(|| pos.issue("E0101", "empty match range"))?
        } else {
            lo
        };
        if lo < domain.lo || hi > domain.hi {
            return Err(pos.issue("E0101", format!("match pattern out of range for {ty}")));
        }
        if lo > hi {
            return Err(pos.issue("E0101", "empty match range"));
        }
        Ok((
            if lo == hi {
                lo.to_string()
            } else {
                format!("{lo}..={hi}")
            },
            Interval { lo, hi },
        ))
    }

    fn domain(&self, ty: &Type, row: &mut Row) {
        match ty {
            Type::Tuple(items) => {
                for item in items {
                    self.domain(item, row)
                }
            }
            Type::Record(n) if self.types.nominal.contains_key(n) => row.push(Interval {
                lo: Int::ZERO,
                hi: Int::from(self.types.nominal[n].len() as u128).prev(),
            }),
            Type::Bool => row.push(Interval {
                lo: Int::ZERO,
                hi: Int::ONE,
            }),
            _ if ty.string() => row.push(Interval {
                lo: Int::ZERO,
                hi: Int::MAX,
            }),
            _ => row.push(ty.bounds().unwrap_or(Interval::point(Int::ZERO))),
        }
    }

    fn pattern(&mut self, pos: &Pos, ty: &Type, p: &Selector, h: &mut Header) -> Result<String> {
        let axis = h.row.len();
        match p {
            Selector::Product(parts) => {
                let Type::Tuple(items) = ty else {
                    return Err(pos.error(format!("expected tuple, got {ty}")));
                };
                if parts.len() != items.len() {
                    return Err(pos.error("tuple pattern arity mismatch"));
                }
                let patterns = parts
                    .iter()
                    .zip(items)
                    .map(|(p, t)| self.pattern(pos, t, p, h))
                    .collect::<Result<Vec<_>>>()?;
                Ok(format!("({})", patterns.join(",")))
            }
            Selector::Capture(n) if n != "_" => {
                self.domain(ty, &mut h.row);
                h.bindings.push((n.clone(), ty.clone()));
                Ok(format!("v_{n}"))
            }
            Selector::Else | Selector::Capture(_) => {
                self.domain(ty, &mut h.row);
                Ok("_".into())
            }
            Selector::Variant(n, t) => {
                let variant = if let Type::Record(owner) = ty {
                    self.types.nominal.get(owner)
                } else {
                    None
                };
                let (index, v) = variant
                    .and_then(|vs| vs.iter().enumerate().find(|(_, v)| v.ty == *t))
                    .ok_or_else(|| pos.error(format!("'{t}' is not an alternative of '{ty}'")))?;
                h.row.push(Interval::point(Int::from(index as u128)));
                if n != "_" {
                    h.bindings.push((n.clone(), t.clone()));
                    let value = if v.indirect {
                        format!("Rc::unwrap_or_clone(payload{axis})")
                    } else {
                        format!("payload{axis}")
                    };
                    write!(h.setup, "let v_{n}={value};").unwrap();
                }
                Ok(format!("{}::V{index}(payload{axis})", ty.rust()))
            }
            Selector::Values(items) => {
                // Comma-separated alternatives are only allowed at the top level.
                let mut codes = vec![];
                for (i, item) in items.iter().enumerate() {
                    let (code, span) = self.literal(ty, item)?;
                    if i == 0 {
                        h.row.push(span);
                    } else {
                        h.alternatives.push(vec![span]);
                    }
                    codes.push(code);
                }
                let code = codes.join(" | ");
                if ty.string() {
                    h.guards.push(format!("matches!(str{axis}.bytes(),{code})"));
                    Ok(format!("str{axis}"))
                } else {
                    Ok(code)
                }
            }
        }
    }
}

impl Checker<'_> {
    pub(crate) fn product_headers<T>(
        &self,
        pos: &Pos,
        ty: &Type,
        cases: &[Case<T>],
        group: bool,
        partial: bool,
    ) -> Result<(Vec<Header>, Vec<usize>)> {
        let mut matrix = Matrix {
            types: self.types,
            strings: BTreeMap::new(),
        };
        let mut domain = vec![];
        matrix.domain(ty, &mut domain);
        let mut remaining = vec![];
        if group {
            // The successful tuple takes the fast path before matching.
            subtract(
                &domain,
                &vec![Interval::point(Int::ZERO); domain.len()],
                &mut remaining,
            );
        } else {
            remaining.push(domain);
        }
        let mut headers = vec![];
        for case in cases {
            let mut h = Header::default();
            let pattern = matrix.pattern(&case.pos, ty, &case.selector, &mut h)?;
            if matches!(case.selector, Selector::Else)
                && matches!(ty,Type::Record(n) if self.types.nominal.contains_key(n))
            {
                return Err(case
                    .pos
                    .error("nominal match requires explicit alternatives"));
            }
            for mask in std::iter::once(&h.row).chain(&h.alternatives) {
                let mut reached = false;
                let literal = matches!(case.selector, Selector::Values(_));
                if remaining.is_empty() {
                    return Err(case.pos.issue("E0402", "unreachable match arm"));
                }
                if literal && !remaining.iter().any(|row| row[0].includes(mask[0])) {
                    return Err(case.pos.error("duplicate or overlapping match pattern"));
                }
                for row in std::mem::take(&mut remaining) {
                    reached |= subtract(&row, mask, &mut remaining);
                }
                if !reached {
                    return Err(case.pos.issue("E0402", "unreachable match arm"));
                }
            }
            let guard = if h.guards.is_empty() {
                String::new()
            } else {
                format!(" if {}", h.guards.join(" && "))
            };
            h.code = format!("{pattern}{guard} => {{ {}", h.setup);
            headers.push(h);
        }
        if !partial && !remaining.is_empty() {
            return Err(pos.error(format!("non-exhaustive match on '{ty}'")));
        }
        let missing = remaining
            .iter()
            .flat_map(|r| r[0].lo.magnitude() as usize..=r[0].hi.magnitude() as usize)
            .collect();
        Ok((headers, missing))
    }
}
