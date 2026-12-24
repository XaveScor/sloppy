//! Rust backend for expression IR. Children are evaluated in the order
//! selected by the frontend. No syntax-based type inference happens here.
use super::*;
use crate::ast::{Pos, Result, Selector, Type};
use crate::check::{runtime_site, Checker, Env, Place};
use crate::integer::Interval;
use crate::types::rust_id;
use sM2_ir_Node as Node;
use sM2_ir_Operation::{
    V0 as Literal, V1 as Read, V10 as Bounded, V11 as Convert, V12 as Inject, V13 as Extract,
    V14 as Remap, V15 as Invoke, V16 as Builtin, V17 as Data, V18 as Test, V19 as Saved,
    V2 as Take, V20 as Address, V21 as Branch, V22 as Statements, V3 as Array, V4 as Tuple,
    V5 as Record, V6 as Field, V7 as Index, V8 as Unary, V9 as Binary,
};
use std::fmt::Write;
use typed::decode;

fn position(file: &Rc<str>, at: &sM5_lexer_Cursor) -> Pos {
    Pos {
        file: if at.m_file.bytes().is_empty() {
            file.clone()
        } else {
            at.m_file.text().into()
        },
        line: at.m_line as usize,
        column: at.m_column as usize,
    }
}

fn index(file: &Rc<str>, node: &Node, code: &str) -> String {
    let site = runtime_site(&position(file, &node.m_at), "index out of bounds");
    format!("usize::try_from({code}).expect({site})")
}

fn binary(pos: &Pos, op: &sM2_ir_Binary, string: bool, a: &str, b: &str) -> String {
    let token = op.m_op.text();
    let method = match token {
        "+" if string => return format!("concat({a}, {b})"),
        "+" => "add",
        "-" => "sub",
        "*" => "mul",
        "/" => "div",
        "%" => "rem",
        _ => return format!("(({a}) {token} ({b}))"),
    };
    let rhs = if op.m_guard_zero {
        format!(
            "{{ let divisor = {b}; assert!(divisor != 0, {}); divisor }}",
            runtime_site(pos, "division by zero")
        )
    } else {
        b.into()
    };
    if op.m_wrapping {
        format!("({a}).wrapping_{method}({rhs})")
    } else {
        format!(
            "({a}).checked_{method}({rhs}).expect({})",
            runtime_site(pos, "integer overflow")
        )
    }
}

fn data(file: &Rc<str>, pos: &Pos, op: &sM2_ir_Data, node: &Node, codes: &[String]) -> String {
    let mut setup = String::new();
    let mut start = false;
    let mut end = false;
    for ((label, input), code) in op.m_labels.iter().zip(node.m_inputs.iter()).zip(codes) {
        let label = label.text();
        start |= label == "start";
        end |= label == "end";
        let part = if matches!(label, "start" | "end") {
            index(file, input, code)
        } else {
            code.clone()
        };
        write!(setup, "let part_{label} = {part};").unwrap();
    }
    let site = runtime_site(pos, "");
    let body = match op.m_name.text() {
        "contains_byte" => "part_data.bytes().contains(&part_needle)".into(),
        "find_byte" => format!("f_find_byte(part_data, part_needle, part_start, {site})"),
        "slice" => {
            if !start {
                setup.push_str("let part_start = 0;");
            }
            if !end {
                setup.push_str("let part_end = part_data.len();");
            }
            let error = runtime_site(pos, "slice out of bounds");
            if op.m_inclusive {
                write!(setup,"assert!(part_start <= part_end && part_end < part_data.len(), {error}); let part_end = part_end + 1;").unwrap();
            }
            if decode(&node.m_ty).storage().is_bytes() {
                format!("f_slice(part_data, part_start, part_end, {site})")
            } else {
                format!("Rc::new(part_data.get(part_start..part_end).expect({error}).to_vec())")
            }
        }
        _ => unreachable!(),
    };
    format!("{{ {setup} {body} }}")
}

impl Checker<'_> {
    pub(super) fn emit_place(&mut self, env: &Env, file: &Rc<str>, node: &Node) -> Result<Place> {
        let Address(place) = &node.m_op else {
            unreachable!()
        };
        let mut setup = String::new();
        let mut target = format!(
            "&mut {}v_{}",
            if place.m_through_loan { "*" } else { "" },
            place.m_root.text()
        );
        let mut indices = node.m_inputs.iter();
        for (k, step) in place.m_steps.iter().enumerate() {
            if let Some(name) = step.m_field.optional() {
                target = format!("&mut (*({target})).m_{name}");
            } else {
                let child = indices.next().unwrap();
                let code = self.emit_expr(env, file, child)?;
                write!(setup, "let idx_{k} = {};", index(file, child, &code)).unwrap();
                let make_mut = if decode(&step.m_ty) == Type::BYTE {
                    "Str::make_mut"
                } else {
                    "Rc::make_mut"
                };
                let error = runtime_site(&position(file, &step.m_at), "index out of bounds");
                target = format!("{make_mut}({target}).get_mut(idx_{k}).expect({error})");
            }
        }
        Ok(Place {
            setup,
            target,
            ty: decode(&node.m_ty),
        })
    }

    fn emit_call(
        &mut self,
        env: &Env,
        file: &Rc<str>,
        node: &Node,
        handled: bool,
    ) -> Result<String> {
        let Invoke(op) = &node.m_op else {
            unreachable!()
        };
        let pos = position(file, &node.m_at);
        let name = op.m_name.text();
        let mut args = Vec::new();
        let mut temporaries = Vec::new();
        for (i, child) in node.m_inputs.iter().enumerate() {
            let code = self.emit_expr(env, file, child)?;
            if node.m_inputs.len() > 1 {
                temporaries.push(format!("let arg_{i} = {code};"));
                args.push(format!("arg_{i}"));
            } else {
                args.push(code);
            }
        }
        let values = op
            .m_order
            .iter()
            .map(|&i| args[i as usize].as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let id = rust_id("f", name);
        let mut code = if op.m_asynchronous {
            format!("Box::pin({id}(events, {values})).await")
        } else if name == "assert" {
            format!(
                "assert!({values}, \"{{}}\", {})",
                runtime_site(&pos, "assertion failed")
            )
        } else {
            format!("{id}({values})")
        };
        if !temporaries.is_empty() {
            code = format!("{{ {} {code} }}", temporaries.join(" "));
        }
        if handled || !op.m_propagate {
            return Ok(code);
        }
        Ok(self.effects.propagate(self.f, &pos, op, code))
    }

    pub(super) fn emit_expr(&mut self, env: &Env, file: &Rc<str>, node: &Node) -> Result<String> {
        let inputs = &node.m_inputs;
        if let Branch(b) = &node.m_op {
            return self.emit_branch(env, file, node, b);
        }
        // Check-only clients need error exits and nested statement checks
        // but do not need a Rust spelling for the expression.
        if !self.emit {
            for child in inputs.iter() {
                self.emit_expr(env, file, child)?;
            }
            if let Invoke(op) = &node.m_op {
                if op.m_propagate {
                    self.effects.record_call(&position(file, &node.m_at), op);
                }
            }
            return Ok(String::new());
        }
        let pos = position(file, &node.m_at);
        match &node.m_op {
            Invoke(_) => return self.emit_call(env, file, node, false),
            Address(_) => {
                let Place { setup, target, .. } = self.emit_place(env, file, node)?;
                return Ok(format!("{{ {setup} {target} }}"));
            }
            _ => {}
        }
        let args = inputs
            .iter()
            .map(|n| self.emit_expr(env, file, n))
            .collect::<Result<Vec<_>>>()?;
        let ty = || decode(&node.m_ty);
        Ok(match &node.m_op {
            Literal(lit) => match lit {
                sM3_ast_Literal::V0(n) => format!(
                    "{}{}{}",
                    if n.m_negative { "-" } else { "" },
                    n.m_magnitude.text(),
                    ty().rust()
                ),
                sM3_ast_Literal::V1(b) => b.to_string(),
                sM3_ast_Literal::V2(s) | sM3_ast_Literal::V3(s) => {
                    format!("Str::literal(&{:?})", s.bytes())
                }
                sM3_ast_Literal::V4(b) => format!("{b}u8"),
            },
            Read(r) if r.m_through_loan => format!("(*v_{}).clone()", r.m_name.text()),
            Read(r) => format!("v_{}.clone()", r.m_name.text()),
            Take(t) => format!("v_{}", t.m_name.text()),
            Saved(_) => "old".into(),
            Array(_) => {
                let ctor = if ty().storage().is_bytes() {
                    "Str::owned"
                } else {
                    "Rc::new"
                };
                let elements = args.iter().map(|a| format!("{a},")).collect::<String>();
                format!("{ctor}(vec![{elements}])")
            }
            Tuple(_) => format!("({})", args.join(",")),
            Record(r) => {
                let mut code = format!("{} {{", ty().rust());
                for (key, v) in r.m_fields.iter().zip(args) {
                    write!(code, "m_{}: {v},", key.text()).unwrap();
                }
                code.push('}');
                code
            }
            Field(f) if inputs.is_empty() => {
                format!("v_{}.m_{}.clone()", f.m_root.text(), f.m_name.text())
            }
            Field(f) => format!("({}).m_{}", args[0], f.m_name.text()),
            Index(_) => {
                let i = index(file, &inputs[1], &args[1]);
                let error = runtime_site(&pos, "index out of bounds");
                if decode(&inputs[0].m_ty).storage().string() {
                    format!("({}).bytes().get({i}).copied().expect({error})", args[0])
                } else {
                    format!("({}).get({i}).cloned().expect({error})", args[0])
                }
            }
            Unary(op) if op.m_op.text() != "-" => format!("(!({}))", args[0]),
            Unary(op) if op.m_wrapping => format!("({}).wrapping_neg()", args[0]),
            Unary(_) => format!(
                "({}).checked_neg().expect({})",
                args[0],
                runtime_site(&pos, "integer overflow")
            ),
            Binary(op) => binary(&pos, op, ty().storage().string(), &args[0], &args[1]),
            Bounded(b) => {
                let valid: Interval = node.m_range.m_bounds.clone().into();
                let limits: Interval = b.m_limits.clone().into();
                let msg = runtime_site(
                    &pos,
                    &format!("integer out of range {}..={}", limits.lo, limits.hi),
                );
                format!("bounded({}, {}, {}, {msg})", args[0], valid.lo, valid.hi)
            }
            Convert(_) => {
                let target = ty();
                if target.numeric() && decode(&inputs[0].m_ty).base() != target.base() {
                    format!("(({}) as {})", args[0], target.rust())
                } else {
                    args[0].clone()
                }
            }
            Inject(v) => {
                let payload = if v.m_indirect {
                    format!("Rc::new({})", args[0])
                } else {
                    args[0].clone()
                };
                format!("{}::V{}({payload})", ty().rust(), v.m_tag)
            }
            Extract(_) => format!(
                "{{ let {}::V0(value) = {}; value }}",
                decode(&inputs[0].m_ty).rust(),
                args[0]
            ),
            Remap(r) => {
                let mut code = format!("match {} {{", args[0]);
                for (i, j) in r.m_tags.iter().enumerate() {
                    write!(
                        code,
                        "{}::V{i}(v)=>{}::V{j}(v),",
                        decode(&inputs[0].m_ty).rust(),
                        ty().rust()
                    )
                    .unwrap();
                }
                code.push('}');
                code
            }
            Builtin(b) => match b.m_name.text() {
                "release" => format!("drop({})", args[0]),
                "text" => format!("f_text({})", args[0]),
                "len" => format!("(({}).len() as u64)", args[0]),
                "lower" => format!("f_lower({})", args[0]),
                "panic" => format!(
                    "panic!(\"{{}}: {{}}\", {}, String::from_utf8_lossy(({}).bytes()))",
                    runtime_site(&pos, ""),
                    args[0]
                ),
                _ => unreachable!(),
            },
            Data(op) => data(file, &pos, op, node, &args),
            Test(t) => format!(
                "{{let v_{}={}; {}}}",
                t.m_binder.text(),
                args[0],
                args[1..].join(" && ")
            ),
            Invoke(_) | Address(_) | Branch(_) | Statements(_) => unreachable!(),
        })
    }

    // Result handlers begin after every attempted call. Successful
    // temporaries are dropped in reverse acquisition order on failure.
    fn attempt_prefix(
        &mut self,
        file: &Rc<str>,
        calls: &[Node],
        codes: &[String],
        domain: &Type,
        missing: &[usize],
        void: bool,
    ) -> Result<String> {
        let group = calls.len() > 1;
        let statuses = match domain {
            Type::Tuple(items) => items.as_slice(),
            t => std::slice::from_ref(t),
        };
        let pack = |parts: Vec<String>| {
            if group {
                format!("({})", parts.join(","))
            } else {
                parts[0].clone()
            }
        };
        let ids = |prefix: &str| pack((0..calls.len()).map(|i| format!("{prefix}{i}")).collect());
        let mut setup = String::new();
        let mut patterns = vec![];
        for (i, call) in calls.iter().enumerate() {
            let Invoke(op) = &call.m_op else {
                unreachable!()
            };
            writeln!(setup, "let outcome{i}={};", codes[i]).unwrap();
            patterns.push(format!("{}::Done(ok{i})", rust_id("out", op.m_name.text())));
        }
        let done = pack(patterns);
        let mut code = format!(
            "{{ {setup} match {} {{ {done}=>{}, {}=>{{",
            ids("outcome"),
            if group && void {
                "()".into()
            } else {
                ids("ok")
            },
            ids("failed")
        );
        for (i, call) in calls.iter().enumerate().rev() {
            let Invoke(op) = &call.m_op else {
                unreachable!()
            };
            let name = op.m_name.text();
            let out = rust_id("out", name);
            let status = statuses[i].rust();
            write!(code, "let status{i}: {status}=match failed{i} {{").unwrap();
            if group {
                write!(
                    code,
                    "{out}::Done(value)=>{{drop(value); {status}::V0(s_Success{{}})}},"
                )
                .unwrap();
            } else {
                write!(code, "{out}::Done(_)=>unreachable!(),").unwrap();
            }
            for (j, error) in op.m_failures.iter().enumerate() {
                let err = error.text();
                write!(code, "{out}::{}(error)=>", rust_id("err", err)).unwrap();
                if missing.contains(&j) {
                    let jump =
                        self.effects
                            .forward(self.f, &position(file, &call.m_at), name, err)?;
                    write!(code, "{jump},").unwrap();
                } else {
                    write!(code, "{status}::V{}(error),", j + usize::from(group)).unwrap();
                }
            }
            code.push_str("};");
        }
        write!(code, "match {} {{", ids("status")).unwrap();
        Ok(code)
    }

    fn emit_branch(
        &mut self,
        env: &Env,
        file: &Rc<str>,
        node: &Node,
        b: &sM2_ir_Branch,
    ) -> Result<String> {
        let pos = position(file, &node.m_at);
        let (subjects, arms) = node.m_inputs.split_at(b.m_count as usize);
        let handled = !matches!(b.m_status, sM2_ir_Type::V0(_));
        let domain = if handled {
            decode(&b.m_status)
        } else {
            decode(&subjects[0].m_ty)
        };
        let cases = parser::branch_cases(file, self.types, &b.m_cases);
        let group = handled && subjects.len() > 1;
        let (headers, missing) =
            self.product_headers(&pos, &domain, &cases, group, handled && !group)?;
        let void = decode(&node.m_ty) == Type::Void;
        let (mut code, tail) = if handled {
            let codes = subjects
                .iter()
                .map(|n| self.emit_call(env, file, n, true))
                .collect::<Result<Vec<_>>>()?;
            (
                self.attempt_prefix(file, subjects, &codes, &domain, &missing, void)?,
                "_=>unreachable!(), } } } }",
            )
        } else {
            let subject = self.emit_expr(env, file, &subjects[0])?;
            let tail = if matches!(domain, Type::Tuple(_))
                && !cases
                    .iter()
                    .any(|c| matches!(c.selector, Selector::Else | Selector::Capture(_)))
            {
                "_ => unreachable!(), }"
            } else {
                "}"
            };
            (format!("match ({subject}) {{"), tail)
        };
        let mut continuation = self.facts.clone();
        for ((case, header), action) in cases.iter().zip(headers).zip(arms) {
            self.facts.clone_from(&continuation);
            let mut inner = env.clone();
            for (name, ty) in &header.bindings {
                self.bind_pattern(&mut inner, &case.pos, name, ty)?;
            }
            let body = if let Statements(block) = &action.m_op {
                self.facts = facts::Facts(block.m_entry.clone());
                let attempt = std::mem::replace(&mut self.in_attempt, block.m_in_attempt);
                let outer = std::mem::replace(&mut self.in_group, block.m_in_group);
                let statements = parser::block(file, self.types, &block.m_body);
                let result = self.block(&mut inner, &statements, self.depth);
                self.in_group = outer;
                self.in_attempt = attempt;
                let (body, falls) = result?;
                if falls && !handled {
                    return Err(case.pos.error("match expression block must exit"));
                }
                if falls && !void {
                    return Err(case.pos.error("handler must yield a value or exit"));
                }
                if falls {
                    for (name, _) in &header.bindings {
                        self.facts.forget(name);
                    }
                    continuation.intersect(&self.facts);
                }
                body
            } else {
                self.emit_expr(&inner, file, action)?
            };
            if handled {
                write!(code, "{}{body}}},", header.code).unwrap();
            } else {
                writeln!(code, "{} {body} }},", header.code).unwrap();
            }
        }
        self.facts = continuation;
        code.push_str(tail);
        Ok(code)
    }
}
