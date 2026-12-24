//! Supply the types known only during body checking to Sloppy's query pass.
use super::*;
use crate::ast::{Result, Type};

// Anonymous refinements have internal names such as <element>. Inferred
// values use their underlying types, while named refinements stay nominal.
fn inferred_type(ty: &Type) -> Type {
    match ty {
        Type::Refined(r) if r.local || r.name == "<element>" => inferred_type(&r.base),
        Type::List(item) => Type::List(Box::new(inferred_type(item))),
        Type::Tuple(parts) => Type::Tuple(parts.iter().map(inferred_type).collect()),
        other => other.clone(),
    }
}

pub struct Request {
    files: Rc<Vec<sM3_ast_File>>,
    symbol: Str,
    target: Str,
    inferred: Vec<sM5_query_Inferred>,
}

impl Request {
    pub fn new(program: &parser::Resolved, symbol: &str) -> Self {
        let files = program.files();
        let target = fM5_query_target(files.clone(), symbol.into());
        Self {
            files,
            symbol: symbol.into(),
            target,
            inferred: vec![],
        }
    }

    pub fn target(&self) -> &str {
        self.target.text()
    }

    pub fn record(&mut self, name: &str, ty: &Type, resource: bool) {
        self.inferred.push(sM5_query_Inferred {
            m_name: name.into(),
            m_ty: inferred_type(ty).to_string().as_str().into(),
            m_linear: resource,
        });
    }

    pub fn render(self, ctx: &effects::Context, locals: bool, json: bool) -> Result<String> {
        match f_query_type(sM5_query_Input {
            m_files: self.files,
            m_program: ctx.1.clone(),
            m_registry: ctx.0.m_registry.clone(),
            m_symbol: self.symbol,
            m_target: self.target,
            m_inferred: Rc::new(self.inferred),
            m_locals: locals,
            m_machine: json,
        }) {
            out_query_type::Done(data) => Ok(data.text().to_owned()),
            out_query_type::errM5_query_Problem(e) => Err(e.m_message.text().into()),
        }
    }
}
