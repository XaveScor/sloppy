//! Emit closed Result alternatives and forward unhandled errors.
use super::*;
use crate::ast::*;
use crate::types::{rust_id, Types};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

#[derive(Default)]
pub struct Routes {
    pub unpacked: BTreeMap<Pos, Vec<Type>>,
    pub escapes: BTreeSet<Pos>,
}

pub fn emit(code: &mut String, name: &str, ty: &Type, failures: &[String]) {
    if failures.is_empty() {
        return;
    }
    writeln!(
        code,
        "enum {} {{ Done({}),",
        rust_id("out", name),
        ty.rust()
    )
    .unwrap();
    for error in failures {
        writeln!(code, "{}({}),", rust_id("err", error), rust_id("s", error)).unwrap();
    }
    code.push_str("}\n");
}

pub struct Context(
    pub(super) sM7_effects_Context,
    pub(super) sM8_generics_Output,
    pub(super) Rc<Vec<sM5_trees_Body>>,
    pub contracts::Context,
);

pub struct Effects {
    flow: sM7_effects_Flow,
    pub(super) index: usize,
    pub routes: Routes,
}

fn problem(pos: &Pos, e: sM7_effects_Problem) -> Errors {
    pos.issue(e.m_code.diagnostic_literal(), e.m_message.text())
}

fn payload(ty: &Type) -> sM7_effects_Payload {
    sM7_effects_Payload {
        m_name: ty.to_string().as_str().into(),
        m_named: matches!(ty, Type::Record(_)),
    }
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
        let declared = list(
            f.failures
                .iter()
                .map(|(_, ty)| ty.to_string().as_str().into()),
        );
        Self {
            index,
            flow: fM7_effects_begin(ctx.0.clone(), f.name.as_str().into(), declared),
            routes: Routes::default(),
        }
    }

    fn jump(&mut self, f: &Function, pos: &Pos, name: &str, value: &str) -> String {
        self.routes.escapes.insert(pos.clone());
        format!(
            "return {}::{}({value})",
            rust_id("out", &f.name),
            rust_id("err", name)
        )
    }

    pub fn return_error(
        &mut self,
        types: &Types,
        f: &Function,
        pos: &Pos,
        ty: &Type,
        value: &str,
    ) -> Result<String> {
        match fM7_effects_raise(&mut self.flow, payload(ty)) {
            outM7_effects_raise::Done(()) => (),
            outM7_effects_raise::errM7_effects_Problem(e) => return Err(problem(pos, e)),
        };
        Ok(self.error_value(types, f, pos, ty, value))
    }

    fn error_value(
        &mut self,
        types: &Types,
        f: &Function,
        pos: &Pos,
        ty: &Type,
        value: &str,
    ) -> String {
        let Type::Record(name) = ty else {
            unreachable!()
        };
        let Some(variants) = types.nominal.get(name) else {
            return self.jump(f, pos, name, value);
        };
        let mut code = format!("match {value} {{");
        for (i, v) in variants.iter().enumerate() {
            let inner = if v.indirect {
                "Rc::unwrap_or_clone(error)"
            } else {
                "error"
            };
            let jump = self.error_value(types, f, pos, &v.ty, inner);
            write!(code, "{}::V{i}(error) => {jump},", ty.rust()).unwrap();
        }
        code.push('}');
        code
    }

    pub fn forward(&mut self, f: &Function, pos: &Pos, name: &str, error: &str) -> Result<String> {
        match fM7_effects_call(
            &mut self.flow,
            name.into(),
            true,
            list(std::iter::once(error.into())),
        ) {
            outM7_effects_call::Done(()) => (),
            outM7_effects_call::errM7_effects_Problem(e) => return Err(problem(pos, e)),
        };
        Ok(self.jump(f, pos, error, "error"))
    }

    pub fn call(
        &mut self,
        f: &Function,
        pos: &Pos,
        name: &str,
        explicit: bool,
        failures: &[String],
        code: String,
    ) -> Result<String> {
        if failures.is_empty() && !explicit {
            return Ok(code);
        }
        let errors = list(failures.iter().map(|n| n.as_str().into()));
        match fM7_effects_call(&mut self.flow, name.into(), explicit, errors) {
            outM7_effects_call::Done(()) => (),
            outM7_effects_call::errM7_effects_Problem(e) => {
                let chained = e.m_code.text() == "E0201";
                let error = problem(pos, e);
                return Err(if chained {
                    error.via(vec![f.name.clone(), name.into()])
                } else {
                    error
                });
            }
        };
        let out = rust_id("out", name);
        let mut result = format!("match {code} {{ {out}::Done(value) => value,");
        for ty in failures {
            let jump = self.jump(f, pos, ty, "error");
            write!(result, "{out}::{}(error) => {jump},", rust_id("err", ty)).unwrap();
        }
        result.push('}');
        Ok(format!("({result})"))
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
        .map(|_| fM7_effects_graph(ctx.0.clone(), summaries.clone()));
    if let (Some(p), Some(key)) = (plan.as_deref_mut(), &graph) {
        if p.effects_known(key) {
            return vec![];
        }
    }
    let unused = fM7_effects_unused(ctx.0.clone(), summaries);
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
