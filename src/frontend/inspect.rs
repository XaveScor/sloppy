//! Convert checked declarations to the Sloppy interface model.
use super::*;
use crate::ast::*;

impl sM5_types_Registry {
    fn resource(&self, ty: &Type) -> bool {
        matches!(ty, Type::Buffer)
            || matches!(ty, Type::Record(n) if fM3_stdM3_set_contains(self.m_resources.clone(), n.as_str().into()))
    }
}

fn number(n: &sM3_ast_Integer) -> sM7_inspect_Number {
    sM7_inspect_Number {
        m_decimal: fM7_actions_decimal(n.clone()),
    }
}

fn expr(e: &Expr) -> sM7_inspect_Expr {
    contract(&e.tree.0)
}

fn contract(e: &sM3_ast_Expr) -> sM7_inspect_Expr {
    use sM3_ast_Expression as E;
    use sM3_ast_Literal as L;
    use sM7_inspect_Expr::*;
    match &e.m_kind {
        E::V0(lit) => match lit {
            L::V0(n) => V1(number(n)),
            L::V1(b) => V0(*b),
            L::V2(s) => V3(s.clone()),
            L::V3(b) => V4(b.clone()),
            L::V4(b) => V2(*b),
        },
        E::V13(c) => V1(number(&c.m_value)),
        E::V1(v) => V5(sM7_inspect_Variable {
            m_name: v.m_name.clone(),
        }),
        E::V7(f) => V6(Rc::new(sM7_inspect_Field {
            m_base: contract(&f.m_base),
            m_name: f.m_name.clone(),
        })),
        E::V9(u) => V7(Rc::new(sM7_inspect_Unary {
            m_op: u.m_op.clone(),
            m_operand: contract(&u.m_value),
        })),
        E::V10(b) => V8(Rc::new(sM7_inspect_Binary {
            m_left: contract(&b.m_left),
            m_op: b.m_op.clone(),
            m_right: contract(&b.m_right),
        })),
        E::V6(c) => V9(sM7_inspect_Invocation {
            m_name: c.m_name.clone(),
            m_labels: list(c.m_arguments_list.iter().map(|a| a.m_label.clone())),
            m_arguments_list: list(c.m_arguments_list.iter().map(|a| contract(&a.m_value))),
        }),
        _ => unreachable!("contract already validated"),
    }
}

fn bindings(items: &[Binding], env: &sM5_types_Registry) -> Rc<Vec<sM7_inspect_Binding>> {
    list(items.iter().map(|p| {
        let (ty, loan) = match &p.ty {
            Type::Borrow(t) => (t.as_ref(), true),
            ty => (ty, false),
        };
        sM7_inspect_Binding {
            m_name: p.name.as_str().into(),
            m_ty: ty.to_string().as_str().into(),
            m_hidden: p.private,
            m_linear: env.resource(ty),
            m_loan: loan,
        }
    }))
}

fn signature(
    params: &[Binding],
    result: &Type,
    failures: &[(Pos, Type)],
    env: &sM5_types_Registry,
) -> sM7_inspect_Signature {
    sM7_inspect_Signature {
        m_params: bindings(params, env),
        m_output: if failures.is_empty() {
            result.to_string()
        } else {
            format!(
                "Result<{result}, {}>",
                failures
                    .iter()
                    .map(|(_, ty)| ty.to_string())
                    .collect::<Vec<_>>()
                    .join(" | ")
            )
        }
        .as_str()
        .into(),
    }
}

fn header(
    name: &str,
    public: bool,
    params: &[Generic],
    env: &sM5_types_Registry,
) -> sM7_inspect_Header {
    sM7_inspect_Header {
        m_name: name.into(),
        m_exported: public,
        m_generics: list(params.iter().map(|p| sM7_inspect_Parameter {
            m_name: p.name.as_str().into(),
            m_kind: match &p.callback {
                Some(cb) => sM7_inspect_ParameterKind::V1(signature(
                    &cb.params,
                    &cb.result,
                    &cb.failures,
                    env,
                )),
                None => sM7_inspect_ParameterKind::V0(sM7_inspect_TypeParameter {}),
            },
        })),
    }
}

pub(super) fn declarations(program: &Program, env: &sM5_types_Registry) -> sM7_inspect_Program {
    sM7_inspect_Program {
        m_name: program
            .module
            .as_ref()
            .map_or("", |(_, n)| n.as_str())
            .into(),
        m_imports: list(program.imports.iter().map(|(_, n)| n.as_str().into())),
        m_nominal: list(program.nominal.iter().map(|n| sM7_inspect_Nominal {
            m_header: header(&n.name, n.public, &n.generics, env),
            m_binder: match &n.refinement {
                Some(Type::Refined(r)) => r.binder.as_str().into(),
                _ => "".into(),
            },
            m_conditions: match &n.refinement {
                Some(Type::Refined(r)) => list(r.conditions.iter().map(expr)),
                _ => list(std::iter::empty()),
            },
            m_variants: list(n.variants.iter().map(|v| v.ty.to_string().as_str().into())),
        })),
        m_records: list(program.records.iter().map(|r| sM7_inspect_Record {
            m_header: header(&r.name, r.public, &r.generics, env),
            m_linear: r.resource,
            m_fields: bindings(&r.fields, env),
        })),
        m_functions: list(program.functions.iter().map(|f| sM7_inspect_Function {
            m_header: header(&f.name, f.public, &f.generics, env),
            m_asynchronous: f.asynchronous,
            m_testing: f.test,
            m_is_pure: f.pure,
            m_outputs: list(f.outputs.iter().map(|n| n.as_str().into())),
            m_external: f.external,
            m_signature: signature(&f.params, &f.result, &f.failures, env),
            m_linear: env.resource(&f.result),
            m_pre: list(f.requires.iter().map(expr)),
            m_post: list(f.ensures.iter().map(expr)),
        })),
        m_constants: list(program.constants.iter().map(|c| sM7_inspect_Constant {
            m_name: c.name.as_str().into(),
            m_exported: c.public,
            m_ty: c.kind.name().into(),
            m_value: number(&c.value.0),
        })),
    }
}
