//! Sign and magnitude keep comparisons exact across the signed/unsigned boundary.
//! A symmetric internal domain also represents negative offsets and -int128::MIN.
use std::{cmp::Reverse, fmt};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Int(Repr);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Repr {
    Negative(Reverse<u128>),
    Natural(u128),
}

impl Int {
    pub const ZERO: Self = Self::new(false, 0);
    pub const ONE: Self = Self::new(false, 1);
    pub const NEG_ONE: Self = Self::new(true, 1);
    pub const MIN: Self = Self::new(true, u128::MAX);
    pub const MAX: Self = Self::new(false, u128::MAX);

    pub const fn new(negative: bool, magnitude: u128) -> Self {
        if negative && magnitude != 0 {
            Self(Repr::Negative(Reverse(magnitude)))
        } else {
            Self(Repr::Natural(magnitude))
        }
    }

    pub fn negative(self) -> bool {
        matches!(self.0, Repr::Negative(_))
    }

    pub fn magnitude(self) -> u128 {
        match self.0 {
            Repr::Negative(Reverse(n)) | Repr::Natural(n) => n,
        }
    }

    pub fn bits(self) -> u128 {
        if self.negative() {
            self.magnitude().wrapping_neg()
        } else {
            self.magnitude()
        }
    }

    pub fn negated(self) -> Self {
        Self::new(!self.negative(), self.magnitude())
    }

    pub fn checked_add(self, rhs: Self) -> Option<Self> {
        let (a, b) = (self.magnitude(), rhs.magnitude());
        if self.negative() == rhs.negative() {
            Some(Self::new(self.negative(), a.checked_add(b)?))
        } else if a >= b {
            Some(Self::new(self.negative(), a - b))
        } else {
            Some(Self::new(rhs.negative(), b - a))
        }
    }

    pub fn checked_sub(self, rhs: Self) -> Option<Self> {
        self.checked_add(rhs.negated())
    }

    pub fn checked_mul(self, rhs: Self) -> Option<Self> {
        Some(Self::new(
            self.negative() != rhs.negative(),
            self.magnitude().checked_mul(rhs.magnitude())?,
        ))
    }

    pub fn checked_div(self, rhs: Self) -> Option<Self> {
        Some(Self::new(
            self.negative() != rhs.negative(),
            self.magnitude().checked_div(rhs.magnitude())?,
        ))
    }

    pub fn checked_rem(self, rhs: Self) -> Option<Self> {
        Some(Self::new(
            self.negative(),
            self.magnitude().checked_rem(rhs.magnitude())?,
        ))
    }

    pub fn saturating_add(self, rhs: Self) -> Self {
        self.checked_add(rhs).unwrap_or(if self.negative() {
            Self::MIN
        } else {
            Self::MAX
        })
    }

    pub fn next(self) -> Self {
        self.saturating_add(Self::ONE)
    }
    pub fn prev(self) -> Self {
        self.saturating_add(Self::NEG_ONE)
    }
}

impl From<u128> for Int {
    fn from(n: u128) -> Self {
        Self::new(false, n)
    }
}

impl fmt::Display for Int {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.negative() {
            f.write_str("-")?;
        }
        self.magnitude().fmt(f)
    }
}
