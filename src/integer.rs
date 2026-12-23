//! Checker arithmetic covers signed and unsigned 128-bit values together.
mod value;
use crate::ast::{Pos, Result, Type};
pub use value::Int;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IntKind {
    I8,
    I16,
    I32,
    I64,
    I128,
    U8,
    U16,
    U32,
    U64,
    U128,
}

impl IntKind {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "int8" => Self::I8,
            "int16" => Self::I16,
            "int32" => Self::I32,
            "int64" => Self::I64,
            "int128" => Self::I128,
            "uint8" | "byte" => Self::U8,
            "uint16" => Self::U16,
            "uint32" => Self::U32,
            "uint64" => Self::U64,
            "uint128" => Self::U128,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::I8 => "int8",
            Self::I16 => "int16",
            Self::I32 => "int32",
            Self::I64 => "int64",
            Self::I128 => "int128",
            Self::U8 => "uint8",
            Self::U16 => "uint16",
            Self::U32 => "uint32",
            Self::U64 => "uint64",
            Self::U128 => "uint128",
        }
    }

    pub fn rust(self) -> &'static str {
        match self {
            Self::I8 => "i8",
            Self::I16 => "i16",
            Self::I32 => "i32",
            Self::I64 => "i64",
            Self::I128 => "i128",
            Self::U8 => "u8",
            Self::U16 => "u16",
            Self::U32 => "u32",
            Self::U64 => "u64",
            Self::U128 => "u128",
        }
    }

    pub fn width(self) -> u32 {
        match self {
            Self::I8 | Self::U8 => 8,
            Self::I16 | Self::U16 => 16,
            Self::I32 | Self::U32 => 32,
            Self::I64 | Self::U64 => 64,
            Self::I128 | Self::U128 => 128,
        }
    }

    fn signed(self) -> bool {
        matches!(
            self,
            Self::I8 | Self::I16 | Self::I32 | Self::I64 | Self::I128
        )
    }

    pub fn bounds(self) -> Interval {
        let mask = u128::MAX >> (128 - self.width());
        if self.signed() {
            Interval {
                lo: Int::new(true, (mask >> 1) + 1),
                hi: Int::from(mask >> 1),
            }
        } else {
            Interval {
                lo: Int::ZERO,
                hi: Int::from(mask),
            }
        }
    }

    pub fn wrap(self, bits: u128) -> Int {
        let shift = 128 - self.width();
        if self.signed() {
            let n = ((bits << shift) as i128) >> shift;
            Int::new(n < 0, n.unsigned_abs())
        } else {
            Int::from((bits << shift) >> shift)
        }
    }

    pub const fn ty(self) -> Type {
        Type::Number(self, None)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Interval {
    pub lo: Int,
    pub hi: Int,
}

impl Interval {
    pub fn point(n: Int) -> Self {
        Self { lo: n, hi: n }
    }

    pub fn includes(self, other: Self) -> bool {
        self.lo <= other.lo && other.hi <= self.hi
    }

    pub fn intersect(self, other: Self) -> Option<Self> {
        let lo = self.lo.max(other.lo);
        let hi = self.hi.min(other.hi);
        (lo <= hi).then_some(Self { lo, hi })
    }

    fn extrema(values: &[Int]) -> Self {
        Self {
            lo: *values.iter().min().unwrap(),
            hi: *values.iter().max().unwrap(),
        }
    }

    // Return the possible results on successful paths.
    pub fn arithmetic(
        self,
        pos: &Pos,
        op: &str,
        rhs: Self,
        kind: IntKind,
        wrapping: bool,
    ) -> Result<Self> {
        let Self { lo: a, hi: b } = self;
        let Self { lo: c, hi: d } = rhs;
        let domain = kind.bounds();
        if matches!(op, "/" | "%") && rhs == Self::point(Int::ZERO) {
            return Err(pos.issue("E0101", "division by zero"));
        }
        if wrapping {
            // A wrapped interval may split across both ends of the domain.
            if a != b || c != d {
                return Ok(domain);
            }
            let n = match op {
                "+" => a.bits().wrapping_add(c.bits()),
                "-" => a.bits().wrapping_sub(c.bits()),
                "*" => a.bits().wrapping_mul(c.bits()),
                "/" => a.checked_div(c).unwrap().bits(),
                "%" => a.checked_rem(c).unwrap().bits(),
                _ => unreachable!(),
            };
            return Ok(Self::point(kind.wrap(n)));
        }
        let range = match op {
            "+" | "-" | "*" => {
                // Track which side of the host domain an endpoint exceeds.
                // Saturation alone would accept MAX + 1 as exactly MAX.
                let mut below = true;
                let mut above = true;
                let mut ends = [Int::ZERO; 4];
                for (i, (x, y)) in [(a, c), (a, d), (b, c), (b, d)].into_iter().enumerate() {
                    let result = match op {
                        "+" => x.checked_add(y),
                        "-" => x.checked_sub(y),
                        _ => x.checked_mul(y),
                    };
                    let negative = if op == "*" {
                        x.negative() != y.negative()
                    } else {
                        x.negative()
                    };
                    below &= result.is_none() && negative;
                    above &= result.is_none() && !negative;
                    let value = result.unwrap_or(if negative { Int::MIN } else { Int::MAX });
                    ends[i] = value;
                }
                if below || above {
                    return Err(pos.issue("E0101", "integer overflow"));
                }
                Self::extrema(&ends)
            }
            "/" | "%" => {
                // Both checked_div and checked_rem trap at signed MIN / -1.
                let overflow = domain.lo < Int::ZERO
                    && a == domain.lo
                    && c <= Int::NEG_ONE
                    && d >= Int::NEG_ONE;
                // For a fixed MIN dividend, neither -1 nor 0 can succeed.
                if overflow && a == b && c == Int::NEG_ONE && d <= Int::ZERO {
                    let reason = if d == Int::ZERO {
                        "division by zero or integer overflow"
                    } else {
                        "integer overflow"
                    };
                    return Err(pos.issue("E0101", reason));
                }
                if op == "/" {
                    // Extreme quotients use an endpoint or a divisor nearest zero.
                    let mut ends = Vec::new();
                    for divisor in [c, d, Int::NEG_ONE, Int::ONE] {
                        if divisor != Int::ZERO && c <= divisor && divisor <= d {
                            ends.extend([
                                a.checked_div(divisor).unwrap(),
                                b.checked_div(divisor).unwrap(),
                            ]);
                        }
                    }
                    Self::extrema(&ends)
                } else if a == b && c == d {
                    Self::point(a.checked_rem(c).unwrap())
                } else {
                    let limit = Int::from(c.magnitude().max(d.magnitude()) - 1);
                    Self {
                        lo: a.min(Int::ZERO).max(limit.negated()),
                        hi: b.max(Int::ZERO).min(limit),
                    }
                }
            }
            _ => unreachable!(),
        };
        let valid = range
            .intersect(domain)
            .ok_or_else(|| pos.issue("E0101", "integer overflow"))?;
        Ok(valid)
    }
}
