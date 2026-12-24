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

pub struct Effects {
    pub(super) flow: sM7_effects_Flow,
    pub(super) index: usize,
    pub(super) exits: Rc<Vec<sM4_flow_Exit>>,
    pub(super) unpacked: Rc<Vec<sM4_flow_Unpack>>,
}

impl Effects {
    pub(super) fn save(&self, bindings: &query::Bindings) -> Str {
        fM8_compiler_save_summary(
            self.flow.m_summary.clone(),
            bindings.inferred.clone(),
            bindings.code.as_str().into(),
        )
    }

    pub(super) fn restore(&mut self, data: Str) -> Option<query::Bindings> {
        match fM8_compiler_restore_summary(&mut self.flow, data) {
            outM8_compiler_restore_summary::Done(values) => Some(query::Bindings {
                inferred: values.m_inferred,
                code: std::str::from_utf8(values.m_code.bytes()).ok()?.to_owned(),
            }),
            _ => None,
        }
    }

    pub fn new(ctx: &Context, f: &Function, index: usize) -> Self {
        let declared = fM7_symbols_errors(ctx.program.m_functions[index].m_item.m_failures.clone());
        Self {
            index,
            flow: fM7_effects_begin(ctx.graph.clone(), f.name.as_str().into(), declared),
            exits: Default::default(),
            unpacked: Default::default(),
        }
    }
}

pub fn validate(
    ctx: &Context,
    functions: &[(&Function, Effects)],
    mut plan: Option<&mut cache::Plan<'_>>,
) -> Vec<Errors> {
    let summaries = list(functions.iter().map(|(_, e)| e.flow.m_summary.clone()));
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
            let f = functions[e.m_function as usize].0;
            f.failures[e.m_index as usize]
                .0
                .issue("E0202", e.m_message.text())
                .in_function(&f.name)
        })
        .collect()
}
