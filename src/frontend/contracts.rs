//! Declaration predicates and diagnostics shared with the Sloppy checker.
use super::*;
use crate::ast::Errors;

pub(super) fn problem(file: &str, e: sM9_predicate_Problem) -> Errors {
    let pos = |at: &sM5_lexer_Cursor| parser::position(file, at);
    let mut error = pos(&e.m_at).issue(e.m_code.diagnostic_literal(), e.m_message.text());
    if !e.m_via.is_empty() {
        error = error.via(e.m_via.iter().map(|v| v.text().into()).collect());
    }
    for site in e.m_related.iter() {
        error = error.contract(&pos(site));
    }
    error
}
