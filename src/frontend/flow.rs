//! Attach inferred bindings and error exits to the original Sloppy tree.
use super::*;
use crate::ast::*;

pub fn check(ctx: &effects::Context, f: &Function, effects: &effects::Effects) -> Vec<Errors> {
    let input = sM4_flow_Input {
        m_exits: effects.exits.clone(),
        m_unpacked: effects.unpacked.clone(),
        m_registry: ctx.graph.m_registry.clone(),
        m_nominal: ctx.program.m_nominal.clone(),
    };
    let pos = |at: &sM5_lexer_Cursor| Pos {
        file: f.pos.file.clone(),
        line: at.m_line as usize,
        column: at.m_column as usize,
    };
    let tree = &ctx.program.m_functions[effects.index].m_item;
    match f_check_flow(input, tree.clone()) {
        out_check_flow::Done(errors) => errors
            .iter()
            .map(|e| pos(&e.m_at).issue("E0401", e.m_message.text()))
            .collect(),
        out_check_flow::errM9_ownership_Problem(e) => {
            let mut error = pos(&e.m_at).issue(e.m_code.diagnostic_literal(), e.m_message.text());
            for site in e.m_related.iter() {
                error = error.related(site.m_label.clone().diagnostic_literal(), &pos(&site.m_at));
            }
            vec![error]
        }
    }
}
