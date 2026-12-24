//! Declaration predicates and diagnostics shared with the Sloppy checker.
use super::*;
use crate::ast::{Errors, Pos, Result};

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

pub(super) fn prepare(
    program: &sM8_generics_Output,
    paths: Rc<Vec<Str>>,
) -> Result<sM9_contracts_Context> {
    match f_prepare_contracts(program.clone(), paths) {
        out_prepare_contracts::Done(ctx) => Ok(ctx),
        out_prepare_contracts::errM9_predicate_Problem(e) => Err(problem("", e)),
    }
}
