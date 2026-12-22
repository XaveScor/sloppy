//! Adapt the Sloppy syntax tree to the mutable AST used by the Rust passes.
//! Both the compiler and formatter enter through the same Sloppy parser.
#![allow(
    dead_code,
    non_camel_case_types,
    non_snake_case,
    unused_parens,
    unused_braces,
    unused_labels,
    while_true,
    unused_mut,
    unused_variables,
    unreachable_code
)]
include!(concat!(env!("OUT_DIR"), "/parser.rs"));

use crate::ast::*;
use crate::integer::{IntKind, Interval};
use std::collections::BTreeSet;

impl Str {
    fn text(&self) -> &str {
        std::str::from_utf8(self.bytes()).expect("parser returned invalid text")
    }

    fn optional(&self) -> Option<String> {
        (!self.bytes().is_empty()).then(|| self.text().to_owned())
    }
}

fn integer(n: &sM3_ast_Integer) -> i128 {
    let value = i128::from(n.m_magnitude);
    if n.m_negative {
        -value
    } else {
        value
    }
}

fn named(n: &sM3_ast_Named) -> Type {
    let name = n.m_name.text().to_owned();
    if n.m_args.is_empty() {
        Type::Record(name)
    } else {
        Type::Applied(name, n.m_args.iter().map(ty).collect())
    }
}

fn ty(t: &sM3_ast_Type) -> Type {
    use sM3_ast_Type::*;
    match t {
        V0(p) => match p.m_name.text() {
            "bool" => Type::Bool,
            "bytes" => Type::bytes(),
            "str" => Type::Str,
            "void" => Type::Void,
            "Buffer" => Type::Buffer,
            name => IntKind::parse(name).unwrap().ty(),
        },
        V1(r) => Type::Number(
            IntKind::parse(r.m_name.text()).unwrap(),
            Some(Interval {
                lo: integer(&r.m_lo),
                hi: integer(&r.m_hi),
            }),
        ),
        V2(i) => Type::Index(
            match i.m_kind.text() {
                "$LastIndex" => IndexKind::LastIndex,
                "$Offset" => IndexKind::Offset,
                "$Index" => IndexKind::Index,
                _ => unreachable!(),
            },
            i.m_source.text().into(),
        ),
        V3(list) => Type::List(Box::new(ty(&list.m_item))),
        V4(n) => named(n),
        V5(loan) => Type::Borrow(Box::new(ty(&loan.m_target))),
    }
}

fn literal(lit: &sM3_ast_Literal) -> Expression {
    use sM3_ast_Literal::*;
    match lit {
        V0(n) => Expression::Int(integer(n)),
        V1(b) => Expression::Bool(*b),
        V2(s) => Expression::Str(s.to_vec()),
        V3(b) => Expression::Bytes(b.to_vec()),
        V4(b) => Expression::Byte(*b),
    }
}

struct Source(Rc<str>);

impl Source {
    fn pos(&self, at: &sM5_lexer_Cursor) -> Pos {
        Pos {
            file: self.0.clone(),
            line: at.m_line as usize,
            column: at.m_column as usize,
        }
    }

    fn read(
        &self,
        text: &str,
        tests: bool,
        has_module: bool,
        formatting: bool,
    ) -> Result<s_Parsed> {
        let source = Str::owned(text.as_bytes().to_vec());
        match f_parse(source, tests, has_module, formatting) {
            out_parse::Done(parsed) => Ok(parsed),
            out_parse::err_ParseError(e) => {
                let Bytes::Static(code) = e.m_code.data else {
                    unreachable!("diagnostic code must be a literal")
                };
                Err(self
                    .pos(&e.m_at)
                    .issue(std::str::from_utf8(code).unwrap(), e.m_message.text()))
            }
        }
    }

    fn bindings(&self, bindings: &[sM3_ast_Binding]) -> Vec<Binding> {
        bindings
            .iter()
            .map(|b| Binding {
                pos: self.pos(&b.m_at),
                private: b.m_hidden,
                name: b.m_name.text().into(),
                ty: ty(&b.m_ty),
            })
            .collect()
    }

    fn exceptions(&self, items: &[sM3_ast_Exception]) -> Vec<(Pos, Type)> {
        items
            .iter()
            .map(|e| (self.pos(&e.m_at), named(&e.m_ty)))
            .collect()
    }

    fn generics(&self, items: &[sM3_ast_Generic]) -> Vec<Generic> {
        items
            .iter()
            .map(|g| Generic {
                pos: self.pos(&g.m_at),
                name: g.m_name.text().into(),
                callback: match &g.m_callback {
                    sM3_ast_Callback::V0(_) => None,
                    sM3_ast_Callback::V1(p) => Some(Prototype {
                        params: self.bindings(&p.m_params),
                        result: ty(&p.m_output),
                        throws: self.exceptions(&p.m_exceptions),
                    }),
                },
            })
            .collect()
    }

    fn expr(&self, e: &sM3_ast_Expr) -> Expr {
        use sM3_ast_Expression::*;
        use Expression as E;
        let boxed = |v| Box::new(self.expr(v));
        let kind = match &e.m_kind {
            V0(lit) => literal(lit),
            V1(v) => E::Var(v.m_name.text().into()),
            V2(items) => E::List(items.iter().map(|item| self.expr(item)).collect()),
            V3(m) => E::Move(boxed(&m.m_value)),
            V4(b) => E::Borrow(boxed(&b.m_value)),
            V5(n) => E::New(
                named(&n.m_ty),
                n.m_fields
                    .iter()
                    .map(|f| (f.m_label.text().into(), self.expr(&f.m_value)))
                    .collect(),
            ),
            V6(c) => E::Call(
                c.m_name.text().into(),
                c.m_types.iter().map(ty).collect(),
                c.m_args
                    .iter()
                    .map(|a| Arg {
                        label: a.m_label.optional(),
                        value: self.expr(&a.m_value),
                    })
                    .collect(),
                CallMode {
                    propagate: c.m_propagate,
                    awaited: c.m_awaited,
                },
            ),
            V7(f) => E::Field(boxed(&f.m_base), f.m_name.text().into()),
            V8(i) => E::Index(boxed(&i.m_base), boxed(&i.m_index)),
            V9(u) => E::Unary(u.m_op.text().into(), boxed(&u.m_value)),
            V10(b) => E::Binary(b.m_op.text().into(), boxed(&b.m_left), boxed(&b.m_right)),
            V11(s) => E::Slice(
                boxed(&s.m_base),
                self.optional_expr(&s.m_start).map(Box::new),
                self.optional_expr(&s.m_end).map(Box::new),
                s.m_inclusive,
            ),
            V12(c) => E::Choice(
                boxed(&c.m_value),
                self.cases(&c.m_cases, |action| {
                    let sM3_ast_Consequence::V0(e) = action else {
                        unreachable!()
                    };
                    self.expr(e)
                }),
            ),
        };
        Expr {
            pos: self.pos(&e.m_at),
            kind,
        }
    }

    fn optional_expr(&self, value: &sM3_ast_OptionalExpr) -> Option<Expr> {
        match value {
            sM3_ast_OptionalExpr::V0(_) => None,
            sM3_ast_OptionalExpr::V1(e) => Some(self.expr(e)),
        }
    }

    fn cases<T>(
        &self,
        cases: &[sM3_ast_Case],
        action: impl Fn(&sM3_ast_Consequence) -> T,
    ) -> Vec<Case<T>> {
        cases
            .iter()
            .map(|case| Case {
                pos: self.pos(&case.m_at),
                selector: match &case.m_selector {
                    sM3_ast_Selector::V0(b) => {
                        Selector::Variant(b.m_name.text().into(), ty(&b.m_ty))
                    }
                    sM3_ast_Selector::V1(items) if items.is_empty() => Selector::Else,
                    sM3_ast_Selector::V1(items) => Selector::Values(
                        items
                            .iter()
                            .map(|p| Pattern {
                                start: self.expr(&p.m_start),
                                end: self.optional_expr(&p.m_end),
                                inclusive: p.m_inclusive,
                            })
                            .collect(),
                    ),
                },
                action: action(&case.m_action),
            })
            .collect()
    }

    fn arms(&self, items: &[sM3_ast_Arm]) -> Vec<Arm> {
        items
            .iter()
            .map(|a| Arm {
                pos: self.pos(&a.m_at),
                name: a.m_name.text().into(),
                ty: ty(&a.m_ty),
                body: self.block(&a.m_body),
            })
            .collect()
    }

    fn block(&self, body: &[sM3_ast_Stmt]) -> Block {
        use sM3_ast_Statement::*;
        use Statement as S;
        body.iter()
            .map(|s| {
                let kind = match &s.m_kind {
                    V0(t) => S::Throw(self.expr(&t.m_value)),
                    V1(t) => S::Try(self.block(&t.m_body), self.arms(&t.m_arms)),
                    V2(m) => S::Match(self.expr(&m.m_value), self.arms(&m.m_arms), None),
                    V3(b) => S::Bind(
                        b.m_mutable,
                        b.m_name.text().into(),
                        ty(&b.m_ty),
                        self.expr(&b.m_value),
                    ),
                    V4(a) => S::Assign(
                        self.expr(&a.m_target),
                        match a.m_op.text() {
                            "=" => Assignment::Set,
                            "+=" => Assignment::Add,
                            "-=" => Assignment::Subtract,
                            _ => unreachable!(),
                        },
                        self.expr(&a.m_value),
                    ),
                    V5(p) => S::Assign(
                        self.expr(&p.m_target),
                        Assignment::Push,
                        self.expr(&p.m_item),
                    ),
                    V6(c) => S::Call(self.expr(&c.m_value)),
                    V7(i) => S::If(
                        self.expr(&i.m_condition),
                        self.block(&i.m_yes),
                        self.block(&i.m_no),
                    ),
                    V8(w) => S::While(self.expr(&w.m_condition), self.block(&w.m_body)),
                    V9(f) => S::For(
                        f.m_index.optional(),
                        f.m_name.text().into(),
                        self.expr(&f.m_value),
                        self.optional_expr(&f.m_end),
                        f.m_inclusive,
                        self.block(&f.m_body),
                    ),
                    V10(r) => S::Return(self.optional_expr(&r.m_value)),
                    V11(sM3_ast_Break {}) => S::Break,
                    V12(sM3_ast_Continue {}) => S::Continue,
                    V13(i) => S::Match(
                        self.expr(&i.m_value),
                        self.arms(std::slice::from_ref(&i.m_yes)),
                        Some(self.block(&i.m_no)),
                    ),
                    V14(g) => S::Guard(
                        g.m_binding.m_name.text().into(),
                        ty(&g.m_binding.m_ty),
                        self.expr(&g.m_value),
                        self.block(&g.m_failure),
                    ),
                    V15(c) => S::Select(
                        self.expr(&c.m_value),
                        self.cases(&c.m_cases, |action| {
                            let sM3_ast_Consequence::V1(body) = action else {
                                unreachable!()
                            };
                            self.block(body)
                        }),
                    ),
                };
                Stmt {
                    pos: self.pos(&s.m_at),
                    kind,
                }
            })
            .collect()
    }

    fn append(&self, program: &mut Program, unit: &sM3_ast_File) {
        let header = |h: &sM3_ast_Header| (self.pos(&h.m_at), h.m_name.text().into());
        if let sM3_ast_Module::V1(h) = &unit.m_header {
            program.module = Some(header(h));
        }
        program.imports.extend(unit.m_imports.iter().map(header));
        program
            .constants
            .extend(unit.m_constants.iter().map(|c| Constant {
                pos: self.pos(&c.m_at),
                public: c.m_public,
                name: c.m_name.text().into(),
                kind: IntKind::parse(c.m_base.text()).unwrap(),
                value: integer(&c.m_value),
            }));
        program
            .nominal
            .extend(unit.m_nominal.iter().map(|n| Nominal {
                pos: self.pos(&n.m_at),
                public: n.m_public,
                name: n.m_name.text().into(),
                generics: self.generics(&n.m_generics),
                variants: n.m_variants.iter().map(ty).collect(),
            }));
        program
            .records
            .extend(unit.m_records.iter().map(|r| Record {
                pos: self.pos(&r.m_at),
                public: r.m_public,
                name: r.m_name.text().into(),
                generics: self.generics(&r.m_generics),
                resource: r.m_linear,
                cleanup: r.m_cleanup.optional(),
                fields: self.bindings(&r.m_fields),
            }));
        program
            .functions
            .extend(unit.m_functions.iter().map(|f| Function {
                pos: self.pos(&f.m_at),
                public: f.m_public,
                name: f.m_name.text().into(),
                generics: self.generics(&f.m_generics),
                asynchronous: f.m_asynchronous,
                external: f.m_external,
                test: f.m_testing,
                params: self.bindings(&f.m_params),
                result: ty(&f.m_output),
                throws: self.exceptions(&f.m_exceptions),
                requires: f.m_pre.iter().map(|e| self.expr(e)).collect(),
                ensures: f.m_post.iter().map(|e| self.expr(e)).collect(),
                body: self.block(&f.m_body),
            }));
    }
}

pub fn parse(program: &mut Program, file: &str, text: &str, tests: bool) -> Result<()> {
    let source = Source(file.into());
    let parsed = source.read(text, tests, program.module.is_some(), false)?;
    source.append(program, &parsed.m_file);
    Ok(())
}

type Spellings<'a> = (Vec<(Pos, &'a str)>, BTreeSet<Pos>);

pub fn spellings<'a>(file: &str, text: &'a str, tests: bool) -> Result<Spellings<'a>> {
    let source = Source(file.into());
    let parsed = source.read(text, tests, false, true)?;
    let raw = parsed
        .m_spelling
        .iter()
        .map(|span| {
            let part = &text[span.m_start.m_offset as usize..span.m_end as usize];
            (source.pos(&span.m_start), part)
        })
        .collect();
    let angles = parsed.m_angles.iter().map(|at| source.pos(at)).collect();
    Ok((raw, angles))
}
