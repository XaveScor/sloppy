//! Integer values in the checker span i64::MIN through u64::MAX.
//! Only the checker and conversion guards need this wider representation.
use crate::ast::{Pos, Result, Type};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IntKind {
    I8,
    I16,
    I32,
    I64,
    U8,
    U16,
    U32,
    U64,
    Byte,
    Size,
}

impl IntKind {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "int8" => Self::I8,
            "int16" => Self::I16,
            "int32" => Self::I32,
            "int64" => Self::I64,
            "uint8" => Self::U8,
            "uint16" => Self::U16,
            "uint32" => Self::U32,
            "uint64" => Self::U64,
            "byte" => Self::Byte,
            "size" => Self::Size,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::I8 => "int8",
            Self::I16 => "int16",
            Self::I32 => "int32",
            Self::I64 => "int64",
            Self::U8 => "uint8",
            Self::U16 => "uint16",
            Self::U32 => "uint32",
            Self::U64 => "uint64",
            Self::Byte => "byte",
            Self::Size => "size",
        }
    }

    pub fn rust(self) -> &'static str {
        match self {
            Self::I8 => "i8",
            Self::I16 => "i16",
            Self::I32 => "i32",
            Self::I64 | Self::Size => "i64",
            Self::U8 | Self::Byte => "u8",
            Self::U16 => "u16",
            Self::U32 => "u32",
            Self::U64 => "u64",
        }
    }

    pub fn bounds(self) -> Interval {
        let (lo, hi) = match self {
            Self::I8 => (i8::MIN as i128, i8::MAX as i128),
            Self::I16 => (i16::MIN as i128, i16::MAX as i128),
            Self::I32 => (i32::MIN as i128, i32::MAX as i128),
            Self::I64 => (i64::MIN as i128, i64::MAX as i128),
            Self::U8 | Self::Byte => (0, u8::MAX as i128),
            Self::U16 => (0, u16::MAX as i128),
            Self::U32 => (0, u32::MAX as i128),
            Self::U64 => (0, u64::MAX as i128),
            Self::Size => (0, i64::MAX as i128),
        };
        Interval { lo, hi }
    }

    pub const fn ty(self) -> Type {
        Type::Number(self, None)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Interval {
    pub lo: i128,
    pub hi: i128,
}

impl Interval {
    pub fn point(n: i128) -> Self {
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

    fn extrema(values: &[i128]) -> Self {
        Self {
            lo: *values.iter().min().unwrap(),
            hi: *values.iter().max().unwrap(),
        }
    }

    // Return the possible results on successful paths and whether a trap is possible.
    pub fn arithmetic(
        self,
        pos: &Pos,
        op: &str,
        rhs: Self,
        kind: IntKind,
        possible: impl Fn(i128) -> bool,
    ) -> Result<(Self, bool)> {
        let Self { lo: a, hi: b } = self;
        let Self { lo: c, hi: d } = rhs;
        let domain = kind.bounds();
        let mut division_trap = None;
        let range = match op {
            "+" => Self {
                lo: a + c,
                hi: b + d,
            },
            "-" => Self {
                lo: a - d,
                hi: b - c,
            },
            "*" => {
                // u64::MAX squared exceeds i128. A saturated endpoint still
                // lies outside every Sloppy integer type.
                Self::extrema(&[
                    a.saturating_mul(c),
                    a.saturating_mul(d),
                    b.saturating_mul(c),
                    b.saturating_mul(d),
                ])
            }
            "/" | "%" => {
                if c == 0 && d == 0 {
                    return Err(pos.issue("E0101", "division by zero"));
                }
                // Both checked_div and checked_rem trap at signed MIN / -1.
                let overflow = domain.lo < 0 && a == domain.lo && c <= -1 && d >= -1;
                // For a fixed MIN dividend, neither -1 nor 0 can succeed.
                if overflow && a == b && c == -1 && d <= 0 {
                    let reason = if d == 0 {
                        "division by zero or integer overflow"
                    } else {
                        "integer overflow"
                    };
                    return Err(pos.issue("E0101", reason));
                }
                // A guard can exclude a single divisor inside the interval.
                division_trap =
                    Some((overflow && possible(-1)) || (c <= 0 && d >= 0 && possible(0)));
                if op == "/" {
                    // Extreme quotients use an endpoint or a divisor nearest zero.
                    let mut ends = Vec::new();
                    for divisor in [c, d, -1, 1] {
                        if divisor != 0 && c <= divisor && divisor <= d {
                            ends.extend([a / divisor, b / divisor]);
                        }
                    }
                    Self::extrema(&ends)
                } else if a == b && c == d {
                    Self::point(a % c)
                } else {
                    let limit = c.abs().max(d.abs()) - 1;
                    Self {
                        lo: a.min(0).max(-limit),
                        hi: b.max(0).min(limit),
                    }
                }
            }
            _ => unreachable!(),
        };
        let valid = range
            .intersect(domain)
            .ok_or_else(|| pos.issue("E0101", "integer overflow"))?;
        Ok((valid, division_trap.unwrap_or(valid != range)))
    }
}

#[cfg(test)]
mod tests;
