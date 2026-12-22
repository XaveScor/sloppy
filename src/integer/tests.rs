use super::{IntKind, Interval, Pos};

fn compare<T: TryFrom<i128> + Into<i128>>(kind: IntKind, op: &str, checked: fn(T, T) -> Option<T>) {
    let pos = Pos {
        file: "case.sloppy".into(),
        line: 1,
        column: 1,
    };
    let calc = |a, b| {
        let value = |n| T::try_from(n).ok().unwrap();
        checked(value(a), value(b)).map(Into::into)
    };
    let infer = |a: Interval, b| a.arithmetic(&pos, op, b, kind, |_| true);
    let domain @ Interval { lo, hi } = kind.bounds();

    // Every pair of 8-bit constants must either be rejected or have one exact result.
    for x in lo..=hi {
        for y in lo..=hi {
            assert_eq!(
                infer(Interval::point(x), Interval::point(y)).ok(),
                calc(x, y).map(|n| (Interval::point(n), false)),
                "{kind:?}: {x} {op} {y}"
            );
        }
    }

    // Wider intervals may be conservative, but must include every successful
    // result and account for every failing operation.
    let mut ranges = vec![
        domain,
        Interval::point(lo),
        Interval::point(hi),
        Interval { lo, hi: lo + 1 },
        Interval { lo: hi - 1, hi },
        Interval { lo: 0, hi: 1 },
        Interval { lo: 1, hi: 3 },
    ];
    if lo < 0 {
        ranges.extend([
            Interval::point(-1),
            Interval::point(0),
            Interval { lo: -3, hi: -1 },
            Interval { lo: -1, hi: 0 },
            Interval { lo: -2, hi: 3 },
        ]);
    }
    for &a in &ranges {
        for &b in &ranges {
            let inferred = infer(a, b).ok();
            let mut success = false;
            let mut trap = false;
            for x in a.lo..=a.hi {
                for y in b.lo..=b.hi {
                    if let Some(n) = calc(x, y) {
                        success = true;
                        assert!(
                            inferred.is_some_and(|(r, _)| (r.lo..=r.hi).contains(&n)),
                            "{kind:?}: {a:?} {op} {b:?} inferred {inferred:?}, missed {x} {op} {y} = {n}"
                        );
                    } else {
                        trap = true;
                    }
                }
            }
            assert_eq!(
                inferred.map(|(_, may_trap)| may_trap),
                success.then_some(trap),
                "{kind:?}: {a:?} {op} {b:?}"
            );
        }
    }
}

#[test]
fn signed_intervals_match_checked_arithmetic() {
    compare(IntKind::I8, "+", i8::checked_add);
    compare(IntKind::I8, "-", i8::checked_sub);
    compare(IntKind::I8, "*", i8::checked_mul);
    compare(IntKind::I8, "/", i8::checked_div);
    compare(IntKind::I8, "%", i8::checked_rem);
}

#[test]
fn unsigned_intervals_match_checked_arithmetic() {
    compare(IntKind::U8, "+", u8::checked_add);
    compare(IntKind::U8, "-", u8::checked_sub);
    compare(IntKind::U8, "*", u8::checked_mul);
    compare(IntKind::U8, "/", u8::checked_div);
    compare(IntKind::U8, "%", u8::checked_rem);
}
