//! Adapt the checker's ordered keys and intervals to the Sloppy frontend.
use super::*;
use crate::integer::{Int, Interval};

impl From<Int> for sM7_integer_Int {
    fn from(n: Int) -> Self {
        Self {
            m_negative: n.negative(),
            m_magnitude: n.magnitude(),
        }
    }
}

impl From<sM7_integer_Int> for Int {
    fn from(n: sM7_integer_Int) -> Self {
        Self::new(n.m_negative, n.m_magnitude)
    }
}

impl From<Interval> for sM7_integer_Interval {
    fn from(r: Interval) -> Self {
        Self {
            m_lo: r.lo.into(),
            m_hi: r.hi.into(),
        }
    }
}

impl From<sM7_integer_Interval> for Interval {
    fn from(r: sM7_integer_Interval) -> Self {
        Self {
            lo: r.m_lo.into(),
            hi: r.m_hi.into(),
        }
    }
}

pub fn domain(width: u32, signed: bool) -> Interval {
    fM7_integer_domain(width, signed).into()
}

impl Int {
    pub fn checked(self, op: u8, rhs: Self) -> Option<Self> {
        match fM7_integer_constant(self.into(), op, rhs.into()) {
            outM7_integer_constant::Done(n) => Some(n.into()),
            outM7_integer_constant::errM7_integer_Undefined(_) => None,
        }
    }

    pub fn saturating_add(self, delta: Self) -> Self {
        fM7_integer_offset(self.into(), delta.into()).into()
    }
}
