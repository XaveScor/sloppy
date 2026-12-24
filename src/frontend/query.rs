//! Bridge from the host body checker to compiler.Session.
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

#[derive(Clone, Default)]
pub struct Bindings {
    pub(super) inferred: Rc<Vec<sM5_query_Inferred>>,
    pub code: String,
}

impl Bindings {
    pub fn record(&mut self, name: &str, ty: &Type, resource: bool) {
        Rc::make_mut(&mut self.inferred).push(sM5_query_Inferred {
            m_name: name.into(),
            m_ty: inferred_type(ty).to_string().as_str().into(),
            m_linear: resource,
        });
    }
}

pub struct Checked {
    session: sM8_compiler_Session,
    pub code: String,
    pub main: bool,
    pub entries: Vec<(usize, String)>,
    pub adapters: Vec<std::path::PathBuf>,
}

impl Checked {
    pub fn new(
        program: &parser::Resolved,
        ctx: effects::Context,
        types: &crate::types::Types,
        bindings: Vec<Bindings>,
        code: String,
        entries: Vec<(usize, String)>,
    ) -> Self {
        let session = fM8_compiler_checked(
            program.files(),
            ctx.1,
            ctx.0.m_registry,
            list(bindings.into_iter().map(|b| b.inferred)),
            ctx.2,
            inspect::declarations(&program.interface(), types),
        );
        Self {
            session,
            code,
            entries,
            main: types.signatures.contains_key("main"),
            adapters: program.adapters.clone(),
        }
    }

    pub fn test_inputs(&mut self) -> Vec<u8> {
        fM8_compiler_test_inputs(&mut self.session).bytes().to_vec()
    }

    pub fn inspect(&mut self) -> String {
        fM8_compiler_interface(&mut self.session).text().to_owned()
    }

    pub fn type_query(
        &mut self,
        symbol: &str,
        locals: bool,
        json: bool,
        cache: Option<&mut cache::Cache>,
    ) -> Result<String> {
        match f_query_type(&mut self.session, symbol.into(), locals, json) {
            out_query_type::Done(data) => Ok(data.text().to_owned()),
            out_query_type::errM5_query_Problem(e) => Err(e.m_message.text().into()),
            out_query_type::errM5_cache_Invalid(_) => Err(cache.unwrap().malformed()),
        }
    }
}
