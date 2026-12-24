//! ABI at the boundary between statement checking and Sloppy expression IR.
use super::*;
use crate::ast::{Expr, Pos, Refinement, Result, Type};
use crate::check::{Checker, Env, Place, Value};
use crate::integer::IntKind;
use crate::types::Types;
use contracts::{cursor, problem};
use sM6_typing_Request as Request;

pub(crate) struct Table(sM7_symbols_Table);

fn encode(t: &Type) -> sM2_ir_Type {
    use sM2_ir_Type::*;
    match t {
        Type::Number(k) => V1(sM3_ast_Primitive {
            m_name: k.name().into(),
        }),
        Type::Bool | Type::Void | Type::Str | Type::Buffer => V1(sM3_ast_Primitive {
            m_name: t.to_string().as_str().into(),
        }),
        Type::Record(n) | Type::Param(n) => V2(sM2_ir_Name {
            m_name: n.as_str().into(),
            m_parameter: matches!(t, Type::Param(_)),
        }),
        Type::List(item) => V3(Rc::new(sM2_ir_List {
            m_item: encode(item),
        })),
        Type::Tuple(items) => V4(list(items.iter().map(encode))),
        Type::Borrow(item) => V5(Rc::new(sM2_ir_Loan {
            m_target: encode(item),
        })),
        Type::Refined(r) => V6(Rc::new(sM2_ir_Refined {
            m_base: encode(&r.base),
            m_local: r.local,
            m_layer: contracts::layer(r),
        })),
        Type::Applied(..) => unreachable!("unexpanded generic type"),
    }
}

pub(super) fn decode(t: &sM2_ir_Type) -> Type {
    use sM2_ir_Type::*;
    match t {
        V0(_) => unreachable!("missing IR type"),
        V1(p) => match p.m_name.text() {
            "bool" => Type::Bool,
            "void" => Type::Void,
            "str" => Type::Str,
            "Buffer" => Type::Buffer,
            n => IntKind::parse(n).unwrap().ty(),
        },
        V2(n) if n.m_parameter => Type::Param(n.m_name.text().into()),
        V2(n) => Type::Record(n.m_name.text().into()),
        V3(l) => Type::List(Box::new(decode(&l.m_item))),
        V4(items) => Type::Tuple(items.iter().map(decode).collect()),
        V5(l) => Type::Borrow(Box::new(decode(&l.m_target))),
        V6(r) => {
            let layer = &r.m_layer;
            let file = layer.m_file.text().into();
            Type::Refined(Rc::new(Refinement {
                name: layer.m_name.text().into(),
                binder: layer.m_binder.text().into(),
                base: decode(&r.m_base),
                local: r.m_local,
                conditions: layer
                    .m_conditions
                    .iter()
                    .map(|e| parser::predicate(&file, e))
                    .collect(),
            }))
        }
    }
}

impl Types {
    // Includes the prelude, instantiated callbacks and anonymous Result sums.
    fn table(&self) -> sM7_symbols_Table {
        self.symbols
            .get_or_init(|| {
                let records = list(self.records.iter().map(|(name, fields)| {
                    sM7_symbols_Record {
                        m_name: name.as_str().into(),
                        m_linear: self.resources.contains_key(name),
                        m_cleanup_fn: self
                            .resources
                            .get(name)
                            .and_then(|c| c.as_deref())
                            .unwrap_or("")
                            .into(),
                        m_fields: list(fields.iter().map(|(field, ty)| sM7_symbols_Member {
                            m_name: field.as_str().into(),
                            m_ty: encode(ty),
                            m_hidden: self.private.get(name).is_some_and(|p| p.contains(field)),
                        })),
                    }
                }));
                let sums = list(self.nominal.iter().map(|(name, variants)| sM7_symbols_Sum {
                    m_name: name.as_str().into(),
                    m_variants: list(variants.iter().map(|v| sM7_symbols_Alternative {
                        m_ty: encode(&v.ty),
                        m_indirect: v.indirect,
                    })),
                }));
                let functions =
                    list(
                        self.signatures
                            .iter()
                            .map(|(name, sig)| sM7_symbols_Signature {
                                m_name: name.as_str().into(),
                                m_asynchronous: sig.asynchronous,
                                m_labels: list(sig.labels.iter().map(|s| s.as_str().into())),
                                m_params: list(sig.params.iter().map(encode)),
                                m_output: encode(&sig.result),
                                m_failures: list(sig.failures.iter().map(|s| s.as_str().into())),
                            }),
                    );
                Table(fM7_symbols_collect(
                    records,
                    sums,
                    functions,
                    list(self.refinements.values().map(encode)),
                ))
            })
            .0
            .clone()
    }

    pub(crate) fn validate_local_type(&self, pos: &Pos, ty: &Type) -> Result<()> {
        match fM7_symbols_validate(self.table(), cursor(pos), encode(ty)) {
            outM7_symbols_validate::Done(()) => Ok(()),
            outM7_symbols_validate::errM9_predicate_Problem(e) => Err(problem(&pos.file, e)),
        }
    }
}

impl Checker<'_> {
    fn tree(&mut self, env: &Env, e: &Expr, request: Request) -> Result<sM2_ir_Node> {
        let scope = sM6_typing_Scope {
            m_table: self.types.table(),
            m_ctx: self.types.contracts.0.clone(),
            m_locals: list(env.iter().map(|v| sM7_symbols_Local {
                m_name: v.name.as_str().into(),
                m_ty: encode(&v.ty),
                m_mutable: v.mutable,
            })),
            m_caller: self.f.name.as_str().into(),
            m_declared: self.effects.flow.m_summary.m_declared.clone(),
            m_file: e.pos.file.as_ref().into(),
            m_pure_fn: self.f.pure,
            m_asynchronous: self.f.asynchronous,
            m_strict: self.checking_constraint,
            m_in_attempt: self.in_attempt,
            m_in_group: self.in_group,
        };
        match f_lower_expression(scope, &mut self.facts.0, e.original(), request) {
            out_lower_expression::Done(node) => Ok(node),
            out_lower_expression::errM9_predicate_Problem(err) => Err(problem(&e.pos.file, err)),
        }
    }

    fn render_value(&mut self, env: &Env, e: &Expr, request: Request) -> Result<Value> {
        let node = self.tree(env, e, request)?;
        Ok(Value {
            code: self.emit_expr(env, &e.pos.file, &node)?,
            ty: decode(&node.m_ty),
            range: node.m_range.m_known.then(|| node.m_range.m_bounds.into()),
        })
    }

    pub(crate) fn expr(&mut self, env: &Env, e: &Expr) -> Result<Value> {
        self.render_value(env, e, Request::V0(sM6_typing_Plain {}))
    }
    pub(crate) fn guarded_value(
        &mut self,
        env: &Env,
        pos: &Pos,
        e: &Expr,
        ty: &Type,
    ) -> Result<Value> {
        self.render_value(
            env,
            e,
            Request::V9(sM6_typing_Guard {
                m_at: cursor(pos),
                m_ty: encode(ty),
            }),
        )
    }
    pub(crate) fn typed(&mut self, env: &Env, e: &Expr, t: &Type) -> Result<Value> {
        self.render_value(
            env,
            e,
            Request::V1(sM6_typing_Destination { m_ty: encode(t) }),
        )
    }
    pub(crate) fn inferred_value(&mut self, env: &Env, e: &Expr) -> Result<Value> {
        self.render_value(env, e, Request::V2(sM6_typing_Infer {}))
    }
    pub(crate) fn integer_value(&mut self, env: &Env, e: &Expr) -> Result<Value> {
        self.render_value(env, e, Request::V3(sM6_typing_Integer {}))
    }
    pub(crate) fn unpack_value(&mut self, env: &Env, e: &Expr) -> Result<Value> {
        self.render_value(env, e, Request::V4(sM6_typing_Unpack {}))
    }
    pub(crate) fn destination(&mut self, env: &Env, e: &Expr) -> Result<Place> {
        let node = self.tree(env, e, Request::V5(sM6_typing_Target {}))?;
        self.emit_place(env, &e.pos.file, &node)
    }
    pub(crate) fn update(
        &mut self,
        env: &Env,
        lhs: &Expr,
        op: &str,
        rhs: &Expr,
        t: &Type,
    ) -> Result<Value> {
        self.render_value(
            env,
            rhs,
            Request::V6(sM6_typing_Update {
                m_lhs: lhs.original(),
                m_op: op.into(),
                m_ty: encode(t),
            }),
        )
    }
    pub(crate) fn discard(&mut self, env: &Env, e: &Expr) -> Result<String> {
        let node = self.tree(env, e, Request::V8(sM6_typing_Discard {}))?;
        let code = self.emit_expr(env, &e.pos.file, &node)?;
        match fM6_typing_check_discard(node.m_at, node.m_ty) {
            outM6_typing_check_discard::Done(()) => Ok(code),
            outM6_typing_check_discard::errM9_predicate_Problem(err) => {
                Err(problem(&e.pos.file, err))
            }
        }
    }
    pub(crate) fn exit_value(&mut self, env: &Env, pos: &Pos, e: &Expr) -> Result<Value> {
        self.render_value(
            env,
            e,
            Request::V7(sM6_typing_Exit {
                m_at: cursor(pos),
                m_ty: encode(&self.f.result),
            }),
        )
    }
}
