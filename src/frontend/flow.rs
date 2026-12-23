//! Attach inferred bindings and error exits to the original Sloppy tree.
use super::*;
use crate::ast::*;
use crate::types::Types;

fn literal(value: Str) -> &'static str {
    let Bytes::Static(bytes) = value.data else {
        unreachable!("expected a diagnostic literal")
    };
    std::str::from_utf8(bytes).unwrap()
}

pub fn check(
    ctx: &effects::Context,
    f: &Function,
    types: &Types,
    effects: &effects::Effects,
) -> Vec<Errors> {
    let input = sM4_flow_Input {
        m_exits: list(effects.routes.escapes.iter().map(|pos| sM4_flow_Exit {
            m_line: pos.line as u64,
            m_column: pos.column as u64,
        })),
        m_registry: ctx.0.m_registry.clone(),
        m_nominal: ctx.1.m_nominal.clone(),
        m_unpacked: list(
            effects
                .routes
                .unpacked
                .iter()
                .map(|(pos, items)| sM4_flow_Unpack {
                    m_line: pos.line as u64,
                    m_column: pos.column as u64,
                    m_items: list(items.iter().map(|ty| sM4_flow_Kind {
                        m_owned: types.resource(ty),
                        m_tracked: types.resource(ty)
                            || types.aggregate(ty)
                            || matches!(ty, Type::Borrow(_)),
                    })),
                }),
        ),
    };
    let pos = |at: &sM5_lexer_Cursor| Pos {
        file: f.pos.file.clone(),
        line: at.m_line as usize,
        column: at.m_column as usize,
    };
    let tree = &ctx.1.m_functions[effects.index].m_item;
    match f_check_flow(input, tree.clone()) {
        out_check_flow::Done(errors) => errors
            .iter()
            .map(|e| pos(&e.m_at).issue("E0401", e.m_message.text()))
            .collect(),
        out_check_flow::errM9_ownership_Problem(e) => {
            let mut error = pos(&e.m_at).issue(literal(e.m_code), e.m_message.text());
            for site in e.m_related.iter() {
                error = error.related(literal(site.m_label.clone()), &pos(&site.m_at));
            }
            vec![error]
        }
    }
}
