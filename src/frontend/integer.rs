//! Adapt the checker's ordered keys and intervals to the Sloppy frontend.
use super::*;
use crate::ast::{Errors, Pos, Result};
use crate::integer::{Int, IntKind, Interval};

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

fn problem(pos: &Pos, e: sM7_integer_Problem) -> Errors {
    pos.issue(e.m_code.diagnostic_literal(), e.m_message.text())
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

impl Interval {
    pub fn negate(self, pos: &Pos, kind: IntKind, wrapping: bool) -> Result<Self> {
        match fM7_integer_negate(self.into(), kind.bounds().into(), wrapping) {
            outM7_integer_negate::Done(r) => Ok(r.into()),
            outM7_integer_negate::errM7_integer_Problem(e) => Err(problem(pos, e)),
        }
    }

    pub fn arithmetic(
        self,
        pos: &Pos,
        op: u8,
        rhs: Self,
        kind: IntKind,
        wrapping: bool,
        strict: bool,
    ) -> Result<(Self, bool)> {
        match f_check_arithmetic(
            self.into(),
            op,
            rhs.into(),
            kind.bounds().into(),
            wrapping,
            strict,
        ) {
            out_check_arithmetic::Done((r, guard_zero)) => Ok((r.into(), guard_zero)),
            out_check_arithmetic::errM7_integer_Problem(e) => Err(problem(pos, e)),
        }
    }
}
