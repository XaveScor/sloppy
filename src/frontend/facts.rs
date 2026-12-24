//! Pass expanded trees and inferred ranges to Sloppy without re-parsing
//! expressions or translating proof keys into a second host representation.
use super::*;
use crate::ast::{Expr, Type};
use crate::integer::{Int, Interval};

pub struct Tree(pub(super) sM3_ast_Expr);
#[derive(Clone)]
pub struct Statements(pub(super) Rc<Vec<sM3_ast_Stmt>>);
pub struct Bound(pub(super) sM5_facts_Bound);
#[derive(Clone)]
pub struct Facts(pub(super) sM5_facts_State);

impl Expr {
    pub(super) fn original(&self) -> sM3_ast_Expr {
        self.tree
            .as_deref()
            .expect("expression, not a match arm block")
            .0
            .clone()
    }
}

fn truth(t: sM5_facts_Truth) -> Option<bool> {
    match t {
        sM5_facts_Truth::V0(_) => None,
        sM5_facts_Truth::V1(b) => Some(b),
    }
}

pub fn path(e: &Expr) -> Option<String> {
    fM4_keys_path(e.original()).optional()
}

pub fn root(e: &Expr) -> String {
    fM6_places_root(e.original()).text().to_owned()
}

pub fn local(e: &Expr) -> bool {
    !fM4_flow_local_path(e.original()).bytes().is_empty()
}

pub fn has_borrow(e: &Expr) -> bool {
    fM6_places_has_borrow(e.original())
}

pub fn changes(e: &Expr, base: &Expr) -> bool {
    fM4_keys_changes(e.original(), base.original())
}

impl Bound {
    pub fn new(e: &Expr, range: Interval) -> Self {
        Self(fM5_facts_bound(e.original(), range.into()))
    }

    pub fn unstable(self) -> Self {
        Self(fM5_facts_unstable(self.0))
    }
}

pub(super) fn aggregate(ty: &Type) -> bool {
    ty.indexable() || matches!(ty, Type::Record(_))
}

impl Default for Facts {
    fn default() -> Self {
        Self(fM5_facts_empty())
    }
}

impl Facts {
    pub fn truth(&self, e: &Expr) -> Option<bool> {
        truth(fM5_facts_truth(self.0.clone(), e.original()))
    }

    pub fn compare_bounds(&self, a: &Bound, op: &str, b: &Bound) -> Option<bool> {
        truth(fM5_facts_compare_bounds(
            self.0.clone(),
            a.0.clone(),
            op.into(),
            b.0.clone(),
        ))
    }

    pub fn underflow(&self, e: &Expr) -> bool {
        fM5_facts_underflow(self.0.clone(), e.original())
    }

    pub fn read(&mut self, e: &Expr, range: Interval) -> Interval {
        let inferred = fM5_facts_read(&mut self.0, e.original(), range.into());
        range.intersect(inferred.into()).unwrap_or(range)
    }

    pub fn declare(&mut self, name: &str, ty: &Type) {
        if let Some(r) = ty.bounds() {
            self.restrict(name, r);
        }
    }

    pub fn restrict(&mut self, name: &str, range: Interval) {
        fM5_facts_restrict(&mut self.0, name.into(), range.into())
    }

    pub fn bind(&mut self, name: &str, ty: &Type, e: &Expr) {
        self.declare(name, ty);
        fM5_facts_bind(&mut self.0, name.into(), e.original(), aggregate(ty))
    }

    pub fn rebind(&mut self, name: &str, ty: &Type, e: &Expr) {
        fM5_facts_rebind(&mut self.0, name.into(), e.original(), aggregate(ty))
    }

    pub fn forget(&mut self, name: &str) {
        fM5_facts_forget(&mut self.0, name.into())
    }

    pub fn write(&mut self, target: &Expr) {
        fM5_facts_write(&mut self.0, target.original())
    }

    pub fn append(&mut self, target: &Expr) {
        fM5_facts_append(&mut self.0, target.original())
    }

    pub fn intersect(&mut self, other: &Self) {
        fM5_facts_intersect(&mut self.0, other.0.clone())
    }

    pub fn forget_borrows(&mut self, e: &Expr) {
        fM5_facts_forget_borrows(&mut self.0, e.original())
    }

    pub fn forget_writes(&mut self, body: &Statements) -> bool {
        fM5_facts_forget_writes(&mut self.0, body.0.clone())
    }

    pub fn loop_range(
        &mut self,
        name: &str,
        first: &Expr,
        last: &Expr,
        inclusive: bool,
        lo: Int,
        hi: Int,
    ) {
        fM5_facts_loop_range(
            &mut self.0,
            name.into(),
            first.original(),
            last.original(),
            inclusive,
            lo.into(),
            hi.into(),
        )
    }

    pub fn loop_index(&mut self, name: &str, item: &Expr) {
        fM5_facts_loop_index(&mut self.0, name.into(), item.original())
    }
}
