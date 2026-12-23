//! Convert checked declarations to the Sloppy interface model.
use super::*;
use crate::ast::*;
use crate::types::Types;

fn number(n: crate::integer::Int) -> sM7_inspect_Number {
    sM7_inspect_Number {
        m_decimal: n.to_string().as_str().into(),
    }
}

fn expr(e: &Expr) -> sM7_inspect_Expr {
    use sM7_inspect_Expr::*;
    use Expression::*;
    match &e.kind {
        Bool(b) => V0(*b),
        Int(i) | Constant(_, i) => V1(number(*i)),
        Byte(b) => V2(*b),
        Str(data) => V3(super::Str::owned(data.clone())),
        Bytes(data) => V4(super::Str::owned(data.clone())),
        Var(n) => V5(sM7_inspect_Variable {
            m_name: n.as_str().into(),
        }),
        Field(a, k) => V6(Rc::new(sM7_inspect_Field {
            m_base: expr(a),
            m_name: k.as_str().into(),
        })),
        Unary(op, a) => V7(Rc::new(sM7_inspect_Unary {
            m_op: op.as_str().into(),
            m_operand: expr(a),
        })),
        Binary(op, a, b) => V8(Rc::new(sM7_inspect_Binary {
            m_left: expr(a),
            m_op: op.as_str().into(),
            m_right: expr(b),
        })),
        Call(name, args, _) => V9(sM7_inspect_Invocation {
            m_name: name.as_str().into(),
            m_labels: list(args.iter().map(|a| a.label.as_deref().unwrap_or("").into())),
            m_arguments_list: list(args.iter().map(|a| expr(&a.value))),
        }),
        _ => unreachable!("contract already validated"),
    }
}

fn bindings(items: &[Binding], env: &Types) -> Rc<Vec<sM7_inspect_Binding>> {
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
    env: &Types,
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

fn header(name: &str, public: bool, params: &[Generic], env: &Types) -> sM7_inspect_Header {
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

pub fn json(program: &Program, env: &Types) -> String {
    f_interface(sM7_inspect_Program {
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
            m_strict: f.strict,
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
            m_value: number(c.value),
        })),
    })
    .text()
    .to_owned()
}
