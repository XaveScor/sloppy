//! Host cache and diagnostic adapters for Sloppy error summaries.
use super::*;
use crate::ast::*;

pub struct Context {
    pub(super) indirect: Rc<Vec<sM6_layout_Indirect>>,
    pub(super) graph: sM7_effects_Context,
    pub(super) program: sM8_generics_Output,
    pub(super) bodies: Rc<Vec<sM5_trees_Body>>,
    pub(super) contracts: sM9_contracts_Context,
    pub(super) paths: Rc<Vec<Str>>,
}

impl Context {
    pub(super) fn position(&self, index: usize, at: &sM5_lexer_Cursor) -> Pos {
        let path = if at.m_file.bytes().is_empty() {
            &self.paths[self.program.m_functions[index].m_file as usize]
        } else {
            &at.m_file
        };
        Pos {
            file: path.text().into(),
            line: at.m_line as usize,
            column: at.m_column as usize,
        }
    }
}

pub struct Effects {
    pub(super) flow: sM7_effects_Flow,
    pub(super) index: usize,
    pub(super) exits: Rc<Vec<sM4_flow_Exit>>,
    pub(super) unpacked: Rc<Vec<sM4_flow_Unpack>>,
}

impl Effects {
    pub(super) fn save(&self, bindings: &query::Bindings, handle: u64) -> Str {
        fM8_compiler_save_summary(
            self.flow.m_summary.clone(),
            bindings.inferred.clone(),
            handle,
        )
    }

    pub(super) fn restore(&mut self, data: Str) -> Option<sM8_compiler_Summary> {
        match fM8_compiler_restore_summary(&mut self.flow, data) {
            outM8_compiler_restore_summary::Done(values) => Some(values),
            _ => None,
        }
    }

    pub fn new(ctx: &Context, index: usize) -> Self {
        let f = &ctx.program.m_functions[index].m_item;
        let declared = fM7_symbols_errors(f.m_failures.clone());
        Self {
            index,
            flow: fM7_effects_begin(ctx.graph.clone(), f.m_name.clone(), declared),
            exits: Default::default(),
            unpacked: Default::default(),
        }
    }
}

pub fn validate(
    ctx: &Context,
    functions: &[Effects],
    mut plan: Option<&mut cache::Plan<'_>>,
) -> Vec<Errors> {
    let summaries = list(functions.iter().map(|e| e.flow.m_summary.clone()));
    let graph = plan
        .as_ref()
        .map(|_| fM7_effects_graph(ctx.graph.clone(), summaries.clone()));
    if let (Some(p), Some(key)) = (plan.as_deref_mut(), &graph) {
        if p.effects_known(key) {
            return vec![];
        }
    }
    let unused = fM7_effects_unused(ctx.graph.clone(), summaries);
    if unused.is_empty() {
        if let (Some(p), Some(key)) = (plan, graph) {
            p.save_effects(&key);
        }
    }
    unused
        .iter()
        .map(|e| {
            let index = functions[e.m_function as usize].index;
            let f = &ctx.program.m_functions[index].m_item;
            ctx.position(index, &f.m_failures[e.m_index as usize].m_at)
                .issue("E0202", e.m_message.text())
                .in_function(f.m_name.text())
        })
        .collect()
}
