//! Sloppy owns predicate expansion, substitution and proof decisions. Adapt
//! the host's storage types, source paths and typed expression results here.
use super::*;
use crate::ast::{Errors, Expr, Function, Pos, Result, Type};
use crate::integer::Interval;
use facts::Facts;

#[derive(Clone)]
pub struct Context(pub(super) sM9_contracts_Context);

pub struct Check {
    raw: sM9_contracts_Check,
    pub original: Expr,
    pub expanded: Expr,
}

pub(super) fn cursor(pos: &Pos) -> sM5_lexer_Cursor {
    sM5_lexer_Cursor {
        m_file: pos.file.as_ref().into(),
        m_offset: 0,
        m_line: pos.line as u64,
        m_column: pos.column as u64,
    }
}

pub(super) fn problem(file: &str, e: sM9_predicate_Problem) -> Errors {
    let pos = |at: &sM5_lexer_Cursor| Pos {
        file: if at.m_file.bytes().is_empty() {
            file
        } else {
            at.m_file.text()
        }
        .into(),
        line: at.m_line as usize,
        column: at.m_column as usize,
    };
    let mut error = pos(&e.m_at).issue(e.m_code.diagnostic_literal(), e.m_message.text());
    if !e.m_via.is_empty() {
        error = error.via(e.m_via.iter().map(|v| v.text().into()).collect());
    }
    for site in e.m_related.iter() {
        error = error.contract(&pos(site));
    }
    error
}

pub(super) fn prepare(program: &sM8_generics_Output, paths: Rc<Vec<Str>>) -> Result<Context> {
    match f_prepare_contracts(program.clone(), paths) {
        out_prepare_contracts::Done(ctx) => Ok(Context(ctx)),
        out_prepare_contracts::errM9_predicate_Problem(e) => Err(problem("", e)),
    }
}

pub(super) fn trees(items: &[Expr]) -> Rc<Vec<sM3_ast_Expr>> {
    list(items.iter().map(Expr::original))
}

pub(super) fn layer(r: &crate::ast::Refinement) -> sM9_contracts_Layer {
    sM9_contracts_Layer {
        m_file: r.conditions[0].pos.file.as_ref().into(),
        m_name: r.name.as_str().into(),
        m_binder: r.binder.as_str().into(),
        m_conditions: trees(&r.conditions),
    }
}

fn layers(ty: &Type) -> Rc<Vec<sM9_contracts_Layer>> {
    let mut items = vec![];
    let mut base = ty;
    while let Type::Refined(r) = base {
        items.push(layer(r));
        base = &r.base;
    }
    items.reverse();
    Rc::new(items)
}

fn range(r: Option<Interval>) -> sM9_contracts_Range {
    sM9_contracts_Range {
        m_known: r.is_some(),
        m_bounds: r
            .unwrap_or_else(|| Interval::point(crate::integer::Int::ZERO))
            .into(),
    }
}

pub fn variable(pos: &Pos, name: &str) -> Expr {
    parser::predicate(&pos.file, &fM9_predicate_variable(cursor(pos), name.into()))
}

fn checks(file: &Rc<str>, items: Rc<Vec<sM9_contracts_Check>>) -> Vec<Check> {
    items
        .iter()
        .map(|item| {
            let origin = item
                .m_original
                .m_at
                .m_file
                .optional()
                .map_or_else(|| file.clone(), Into::into);
            Check {
                original: parser::predicate(&origin, &item.m_original),
                expanded: parser::predicate(&origin, &item.m_expanded),
                raw: item.clone(),
            }
        })
        .collect()
}

impl Check {
    pub fn accept(self, state: &mut Facts) -> Result<()> {
        match fM9_contracts_accept(&mut state.0, self.raw) {
            outM9_contracts_accept::Done(()) => Ok(()),
            outM9_contracts_accept::errM9_predicate_Problem(e) => {
                Err(problem(&self.original.pos.file, e))
            }
        }
    }
}

impl Context {
    pub fn clauses(&self, f: &Function, post: bool) -> Vec<Check> {
        let items = fM9_contracts_clauses(self.0.clone(), f.name.as_str().into(), post);
        checks(&f.pos.file, items)
    }

    pub fn refinement(&self, ty: &Type, pos: &Pos, copyable: bool) -> Result<Vec<Check>> {
        match fM9_contracts_refinement(self.0.clone(), layers(ty), copyable) {
            outM9_contracts_refinement::Done(items) => Ok(checks(&pos.file, items)),
            outM9_contracts_refinement::errM9_predicate_Problem(e) => Err(problem(&pos.file, e)),
        }
    }

    pub fn after(&self, state: &mut Facts, e: &Expr, names: &[String]) -> Result<()> {
        match fM9_contracts_after(
            self.0.clone(),
            &mut state.0,
            e.original(),
            list(names.iter().map(|n| n.as_str().into())),
        ) {
            outM9_contracts_after::Done(()) => Ok(()),
            outM9_contracts_after::errM9_predicate_Problem(err) => Err(problem(&e.pos.file, err)),
        }
    }

    pub fn returned(
        &self,
        state: &Facts,
        f: &Function,
        e: &Expr,
        bounds: Option<Interval>,
    ) -> Result<()> {
        match fM9_contracts_returned(
            self.0.clone(),
            state.0.clone(),
            f.name.as_str().into(),
            e.original(),
            range(bounds),
            facts::aggregate(&f.result),
        ) {
            outM9_contracts_returned::Done(()) => Ok(()),
            outM9_contracts_returned::errM9_predicate_Problem(err) => {
                Err(problem(&e.pos.file, err))
            }
        }
    }

    pub fn assume_type(&self, state: &mut Facts, ty: &Type, e: &Expr) -> Result<()> {
        match fM9_contracts_assume_type(self.0.clone(), &mut state.0, layers(ty), e.original()) {
            outM9_contracts_assume_type::Done(()) => Ok(()),
            outM9_contracts_assume_type::errM9_predicate_Problem(err) => {
                Err(problem(&e.pos.file, err))
            }
        }
    }

    pub fn assume(&self, state: &mut Facts, e: &Expr, value: bool) -> Result<()> {
        match fM9_contracts_assume(self.0.clone(), &mut state.0, e.original(), value) {
            outM9_contracts_assume::Done(()) => Ok(()),
            outM9_contracts_assume::errM9_predicate_Problem(err) => Err(problem(&e.pos.file, err)),
        }
    }

    pub fn guards(&self, ty: &Type, actual: &Expr) -> Result<Vec<Check>> {
        match fM9_contracts_guards(self.0.clone(), layers(ty), actual.original()) {
            outM9_contracts_guards::Done(items) => Ok(checks(&actual.pos.file, items)),
            outM9_contracts_guards::errM9_predicate_Problem(err) => {
                Err(problem(&actual.pos.file, err))
            }
        }
    }
}
