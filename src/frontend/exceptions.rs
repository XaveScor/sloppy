//! Exceptions have nominal payload types. Each throwing procedure returns a
//! closed set of alternatives. A local handler is a lexical jump, so leaving
//! a scope runs the same cleanup as returning from the procedure.
use super::*;
use crate::ast::*;
use crate::types::{rust_id, Types};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

// One throw (or call) can have both local and escaping alternatives.
#[derive(Default)]
pub struct Routes {
    local: BTreeMap<Pos, BTreeSet<Pos>>,
    pub unpacked: BTreeMap<Pos, Vec<Type>>,
    pub escapes: BTreeSet<Pos>,
}

impl Routes {
    pub fn handlers(&self, pos: &Pos) -> impl Iterator<Item = &Pos> {
        self.local.get(pos).into_iter().flatten()
    }
}

pub fn label(pos: &Pos) -> String {
    format!("'handler_{}_{}", pos.line, pos.column)
}

pub fn emit(code: &mut String, name: &str, ty: &Type, throws: &[String]) {
    if throws.is_empty() {
        return;
    }
    writeln!(
        code,
        "enum {} {{ Done({}),",
        rust_id("out", name),
        ty.rust()
    )
    .unwrap();
    for error in throws {
        writeln!(code, "{}({}),", rust_id("err", error), rust_id("s", error)).unwrap();
    }
    code.push_str("}\n");
}

// Sloppy resolves effects. The backend uses the selected targets both for
// native jumps and for the control-flow edges consumed by facts and ownership.
pub struct Context(pub(super) sM7_effects_Context);

pub struct Exceptions {
    flow: sM7_effects_Flow,
    handlers: Vec<Pos>,
    pub routes: Routes,
}

fn problem(pos: &Pos, e: sM7_effects_Problem) -> Errors {
    let Bytes::Static(code) = e.m_code.data else {
        unreachable!("diagnostic code must be a literal")
    };
    pos.issue(std::str::from_utf8(code).unwrap(), e.m_message.text())
}

fn payload(ty: &Type) -> sM7_effects_Payload {
    sM7_effects_Payload {
        m_name: ty.to_string().as_str().into(),
        m_named: matches!(ty, Type::Record(_)),
    }
}

impl Exceptions {
    pub fn new(ctx: &Context, f: &Function) -> Self {
        let declared = list(
            f.throws
                .iter()
                .map(|(_, ty)| ty.to_string().as_str().into()),
        );
        Self {
            flow: fM7_effects_begin(ctx.0.clone(), f.name.as_str().into(), declared),
            handlers: vec![],
            routes: Routes::default(),
        }
    }

    pub fn enter(&mut self, catches: &[Arm]) -> Result<usize> {
        let outer = self.handlers.len();
        match fM7_effects_enter(&mut self.flow, list(catches.iter().map(|c| payload(&c.ty)))) {
            outM7_effects_enter::Done(()) => {
                self.handlers.extend(catches.iter().map(|c| c.pos.clone()));
                Ok(outer)
            }
            outM7_effects_enter::errM7_effects_Problem(e) => {
                Err(problem(&catches[e.m_index as usize].pos, e))
            }
        }
    }

    pub fn leave(&mut self, outer: usize) -> Result<()> {
        match fM7_effects_leave(&mut self.flow, outer as u64) {
            outM7_effects_leave::Done(()) => {
                self.handlers.truncate(outer);
                Ok(())
            }
            outM7_effects_leave::errM7_effects_Problem(e) => {
                Err(problem(&self.handlers[e.m_index as usize], e))
            }
        }
    }

    fn jump(
        &mut self,
        types: &Types,
        f: &Function,
        pos: &Pos,
        name: &str,
        value: &str,
        target: &sM7_effects_Target,
    ) -> String {
        match target {
            sM7_effects_Target::V0(_) => {
                self.routes.escapes.insert(pos.clone());
                format!(
                    "return {}::{}({value})",
                    rust_id("out", &f.name),
                    rust_id("err", name)
                )
            }
            sM7_effects_Target::V1(local) => {
                let handler = &self.handlers[local.m_index as usize];
                self.routes
                    .local
                    .entry(pos.clone())
                    .or_default()
                    .insert(handler.clone());
                let mut wrapped = value.to_owned();
                for step in local.m_path.iter().rev() {
                    let owner = step.m_name.text();
                    let i = step.m_variant as usize;
                    if types.nominal[owner][i].indirect {
                        wrapped = format!("Rc::new({wrapped})");
                    }
                    wrapped = format!("{}::V{i}({wrapped})", rust_id("s", owner));
                }
                format!("break {} ({wrapped})", label(handler))
            }
        }
    }

    pub fn throw(
        &mut self,
        types: &Types,
        f: &Function,
        pos: &Pos,
        ty: &Type,
        value: &str,
    ) -> Result<String> {
        let targets = match fM7_effects_raise(&mut self.flow, payload(ty)) {
            outM7_effects_raise::Done(targets) => targets,
            outM7_effects_raise::errM7_effects_Problem(e) => return Err(problem(pos, e)),
        };
        let mut leaves = targets.iter();
        let code = self.throw_value(types, f, pos, ty, value, &mut leaves);
        assert!(leaves.next().is_none());
        Ok(code)
    }

    fn throw_value(
        &mut self,
        types: &Types,
        f: &Function,
        pos: &Pos,
        ty: &Type,
        value: &str,
        targets: &mut std::slice::Iter<'_, sM7_effects_Target>,
    ) -> String {
        let Type::Record(name) = ty else {
            unreachable!()
        };
        let Some(variants) = types.nominal.get(name) else {
            return self.jump(types, f, pos, name, value, targets.next().unwrap());
        };
        let mut code = format!("match {value} {{");
        for (i, v) in variants.iter().enumerate() {
            let inner = if v.indirect {
                "Rc::unwrap_or_clone(error)"
            } else {
                "error"
            };
            let jump = self.throw_value(types, f, pos, &v.ty, inner, targets);
            write!(code, "{}::V{i}(error) => {jump},", ty.rust()).unwrap();
        }
        code.push('}');
        code
    }

    pub fn forward(
        &mut self,
        types: &Types,
        f: &Function,
        pos: &Pos,
        name: &str,
        error: &str,
    ) -> Result<String> {
        let targets = match fM7_effects_call(
            &mut self.flow,
            name.into(),
            true,
            list(std::iter::once(error.into())),
        ) {
            outM7_effects_call::Done(t) => t,
            outM7_effects_call::errM7_effects_Problem(e) => return Err(problem(pos, e)),
        };
        Ok(self.jump(types, f, pos, error, "error", &targets[0]))
    }

    pub fn call(
        &mut self,
        types: &Types,
        f: &Function,
        pos: &Pos,
        name: &str,
        explicit: bool,
        throws: &[String],
        code: String,
    ) -> Result<String> {
        if throws.is_empty() && !explicit {
            return Ok(code);
        }
        let errors = list(throws.iter().map(|n| n.as_str().into()));
        let targets = match fM7_effects_call(&mut self.flow, name.into(), explicit, errors) {
            outM7_effects_call::Done(targets) => targets,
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
        for (i, ty) in throws.iter().enumerate() {
            let jump = self.jump(types, f, pos, ty, "error", &targets[i]);
            write!(result, "{out}::{}(error) => {jump},", rust_id("err", ty)).unwrap();
        }
        result.push('}');
        Ok(format!("({result})"))
    }
}

pub fn validate(ctx: &Context, functions: &[(&Function, Exceptions)]) -> Vec<Errors> {
    let summaries = list(functions.iter().map(|(_, e)| e.flow.m_summary.clone()));
    fM7_effects_unused(ctx.0.clone(), summaries)
        .iter()
        .map(|e| {
            let f = functions[e.m_function as usize].0;
            f.throws[e.m_index as usize]
                .0
                .issue("E0202", e.m_message.text())
                .in_function(&f.name)
        })
        .collect()
}
