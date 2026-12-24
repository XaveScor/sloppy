//! Sloppy owns predicate expansion, substitution and proof decisions. Adapt
//! the host's storage types, source paths and typed expression results here.
use super::*;
use crate::ast::{Arg, Errors, Expr, Function, Pos, Result, Type};
use crate::integer::Interval;
use facts::{Bound, Facts};

#[derive(Clone)]
pub struct Context(sM9_contracts_Context);

pub struct Check {
    raw: sM9_contracts_Check,
    pub original: Expr,
    pub expanded: Expr,
}

fn cursor(pos: &Pos) -> sM5_lexer_Cursor {
    sM5_lexer_Cursor {
        m_file: pos.file.as_ref().into(),
        m_offset: 0,
        m_line: pos.line as u64,
        m_column: pos.column as u64,
    }
}

fn problem(file: &str, e: sM9_predicate_Problem) -> Errors {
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

fn trees(items: &[Expr]) -> Rc<Vec<sM3_ast_Expr>> {
    list(items.iter().map(Expr::original))
}

fn layers(ty: &Type) -> Rc<Vec<sM9_contracts_Layer>> {
    let mut items = vec![];
    let mut base = ty;
    while let Type::Refined(r) = base {
        items.push(sM9_contracts_Layer {
            m_file: r.conditions[0].pos.file.as_ref().into(),
            m_name: r.name.as_str().into(),
            m_binder: r.binder.as_str().into(),
            m_conditions: trees(&r.conditions),
        });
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

fn arguments(args: &[Arg]) -> Rc<Vec<sM3_ast_Arg>> {
    list(args.iter().map(|a| sM3_ast_Arg {
        m_label: a.label.as_deref().unwrap_or("").into(),
        m_value: a.value.original(),
    }))
}

pub fn labelled_order(
    pos: &Pos,
    name: &str,
    args: &[Arg],
    labels: &[impl AsRef<str>],
) -> Result<Vec<usize>> {
    let labels = list(labels.iter().map(|s| s.as_ref().into()));
    match fM9_predicate_order(cursor(pos), name.into(), arguments(args), labels) {
        outM9_predicate_order::Done(order) => Ok(order.iter().map(|&i| i as usize).collect()),
        outM9_predicate_order::errM9_predicate_Problem(e) => Err(problem(&pos.file, e)),
    }
}

pub fn variable(pos: &Pos, name: &str) -> Expr {
    parser::predicate(&pos.file, &fM9_predicate_variable(cursor(pos), name.into()))
}

pub fn binary(pos: &Pos, a: &Expr, op: &str, b: &Expr) -> Expr {
    parser::predicate(
        &pos.file,
        &fM9_predicate_binary(cursor(pos), a.original(), op.into(), b.original()),
    )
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

    pub fn before(
        &self,
        state: &mut Facts,
        pos: &Pos,
        name: &str,
        args: &[Arg],
        order: &[usize],
        ranges: &[Option<Interval>],
    ) -> Result<()> {
        match fM9_contracts_before(
            self.0.clone(),
            &mut state.0,
            cursor(pos),
            name.into(),
            arguments(args),
            list(order.iter().map(|&i| i as u64)),
            list(ranges.iter().copied().map(range)),
        ) {
            outM9_contracts_before::Done(()) => Ok(()),
            outM9_contracts_before::errM9_predicate_Problem(e) => Err(problem(&pos.file, e)),
        }
    }

    pub fn result_bounds(&self, name: &str) -> Interval {
        fM9_contracts_result_bounds(self.0.clone(), name.into(), false).into()
    }

    pub fn collection(&self, state: &Facts, e: &Expr, stable: bool) -> Bound {
        Bound(fM9_contracts_collection(
            self.0.clone(),
            state.0.clone(),
            e.original(),
            stable,
        ))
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

    pub fn prove(
        &self,
        state: &Facts,
        ty: &Type,
        e: &Expr,
        source: Option<&Type>,
        bounds: Option<Interval>,
    ) -> Result<()> {
        match fM9_contracts_prove(
            self.0.clone(),
            state.0.clone(),
            layers(ty),
            e.original(),
            source.map(layers).unwrap_or_default(),
            range(bounds),
        ) {
            outM9_contracts_prove::Done(()) => Ok(()),
            outM9_contracts_prove::errM9_predicate_Problem(err) => Err(problem(&e.pos.file, err)),
        }
    }

    pub fn proven(&self, state: &Facts, ty: &Type, e: &Expr) -> Result<bool> {
        match fM9_contracts_proven(self.0.clone(), state.0.clone(), layers(ty), e.original()) {
            outM9_contracts_proven::Done(v) => Ok(v),
            outM9_contracts_proven::errM9_predicate_Problem(err) => Err(problem(&e.pos.file, err)),
        }
    }

    pub fn assume(&self, state: &mut Facts, e: &Expr, value: bool) -> Result<()> {
        match fM9_contracts_assume(self.0.clone(), &mut state.0, e.original(), value) {
            outM9_contracts_assume::Done(()) => Ok(()),
            outM9_contracts_assume::errM9_predicate_Problem(err) => Err(problem(&e.pos.file, err)),
        }
    }

    pub fn tested_type(&self, rhs: &Expr) -> Result<String> {
        match fM9_contracts_tested_type(self.0.clone(), rhs.original()) {
            outM9_contracts_tested_type::Done(name) => Ok(name.text().into()),
            outM9_contracts_tested_type::errM9_predicate_Problem(err) => {
                Err(problem(&rhs.pos.file, err))
            }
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

    pub fn pure_call(&self, pos: &Pos, name: &str) -> Result<()> {
        match fM9_contracts_pure_call(self.0.clone(), name.into(), cursor(pos)) {
            outM9_contracts_pure_call::Done(()) => Ok(()),
            outM9_contracts_pure_call::errM9_predicate_Problem(err) => Err(problem(&pos.file, err)),
        }
    }
}

pub fn mutation(pos: &Pos, loan: bool, projected: bool) -> Result<()> {
    match fM9_contracts_mutation(cursor(pos), loan, projected) {
        outM9_contracts_mutation::Done(()) => Ok(()),
        outM9_contracts_mutation::errM9_predicate_Problem(err) => Err(problem(&pos.file, err)),
    }
}

pub fn operation(pos: &Pos, string: bool) -> Result<()> {
    match fM9_contracts_operation(cursor(pos), string) {
        outM9_contracts_operation::Done(()) => Ok(()),
        outM9_contracts_operation::errM9_predicate_Problem(err) => Err(problem(&pos.file, err)),
    }
}
