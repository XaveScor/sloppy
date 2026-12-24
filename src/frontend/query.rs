//! Pass checked bindings and the expanded program to compiler.Session.
use super::*;
use crate::ast::Result;

#[derive(Clone, Default)]
pub struct Bindings {
    pub(super) inferred: Rc<Vec<sM5_query_Inferred>>,
    pub(super) body: Option<sM2_ir_Function>,
}

pub struct Checked {
    session: sM8_compiler_Session,
    pub module: Option<compile::Module>,
    pub adapters: Vec<std::path::PathBuf>,
}

impl Checked {
    pub fn new(
        program: &parser::Resolved,
        ctx: effects::Context,
        bindings: Vec<Bindings>,
        module: Option<compile::Module>,
    ) -> Self {
        let session = fM8_compiler_checked(
            program.files(),
            ctx.program,
            ctx.graph.m_registry.clone(),
            list(bindings.into_iter().map(|b| b.inferred)),
            ctx.bodies,
            inspect::declarations(&program.interface(), &ctx.graph.m_registry),
        );
        Self {
            session,
            module,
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
