use crate::ast::*;
use crate::diagnostic::{quote, strings};
use crate::types::Types;
use std::fmt::Write;

fn literal(bytes: &[u8], delim: char) -> String {
    let mut s = delim.to_string();
    for &b in bytes {
        if b.is_ascii_graphic() && b != b'\\' && b != delim as u8 {
            s.push(b as char);
        } else {
            write!(s, "\\x{b:02x}").unwrap();
        }
    }
    s.push(delim);
    s
}

fn contract(e: &Expr) -> String {
    use Expression::*;
    match &e.kind {
        Bool(b) => b.to_string(),
        Int(i) | Constant(_, i) => i.to_string(),
        Byte(b) => literal(&[*b], '\''),
        Str(bytes) => literal(bytes, '"'),
        Bytes(bytes) => format!("b{}", literal(bytes, '"')),
        Var(n) => n.clone(),
        Field(a, k) => format!("{}.{k}", contract(a)),
        Unary(op, a) => format!("{op}({})", contract(a)),
        Binary(op, a, b) => format!("({} {op} {})", contract(a), contract(b)),
        Call(_, _, args, _) => format!("len({})", contract(&args[0].value)),
        _ => unreachable!("contract already validated"),
    }
}

fn fields(items: &[Binding], env: &Types) -> String {
    let entries = items
        .iter()
        .map(|p| {
            let (ty, extra) = match &p.ty {
                Type::Borrow(t) if env.resource(t) => {
                    (t.as_ref(), r#","linear":true,"mode":"borrow""#)
                }
                Type::Borrow(t) => (t.as_ref(), r#","mode":"borrow""#),
                ty if env.resource(ty) => (ty, r#","linear":true,"mode":"move""#),
                ty => (ty, ""),
            };
            format!(
                "{{\"name\":{},\"type\":{}{extra}}}",
                quote(&p.name),
                quote(&ty.to_string())
            )
        })
        .collect::<Vec<_>>();
    format!("[{}]", entries.join(","))
}

fn generics(params: &[Generic], env: &Types) -> String {
    if params.is_empty() {
        return String::new();
    }
    let entries = params
        .iter()
        .map(|p| {
            let extra = p
                .callback
                .as_ref()
                .map(|proto| {
                    let effects = if proto.throws.is_empty() {
                        String::new()
                    } else {
                        format!(
                            ",\"throws\":{}",
                            strings(
                                &proto
                                    .throws
                                    .iter()
                                    .map(|(_, t)| t.to_string())
                                    .collect::<Vec<_>>()
                            )
                        )
                    };
                    format!(
                        ",\"params\":{},\"return\":{}{effects}",
                        fields(&proto.params, env),
                        quote(&proto.result.to_string())
                    )
                })
                .unwrap_or_default();
            format!("{{\"name\":{}{extra}}}", quote(&p.name))
        })
        .collect::<Vec<_>>();
    format!(",\"generics\":[{}]", entries.join(","))
}

pub fn json(program: &Program, env: &Types) -> String {
    let mut functions = vec![];
    for f in &program.functions {
        if f.test || f.external || (!f.public && f.name.contains('.')) {
            continue;
        }
        let contracts = |items: &[Expr]| strings(&items.iter().map(contract).collect::<Vec<_>>());
        let linear = if env.resource(&f.result) {
            r#","return_linear":true"#
        } else {
            ""
        };
        let asynchronous = if f.asynchronous {
            r#","async":true"#
        } else {
            ""
        };
        functions.push(format!(
            "{{\"name\":{},\"public\":{}{asynchronous}{},\"params\":{},\"return\":{}{linear},\"throws\":{},\"requires\":{},\"ensures\":{}}}",
            quote(&f.name),
            f.public,
            generics(&f.generics, env),
            fields(&f.params, env),
            quote(&f.result.to_string()),
            strings(&f.throws.iter().map(|(_, n)| n.to_string()).collect::<Vec<_>>()),
            contracts(&f.requires),
            contracts(&f.ensures)
        ));
    }
    let mut types = vec![];
    for n in &program.nominal {
        if !n.public && n.name.contains('.') {
            continue;
        }
        let variants = n
            .variants
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>();
        let definition = if let [base] = variants.as_slice() {
            format!("\"base\":{}", quote(base))
        } else {
            format!("\"variants\":{}", strings(&variants))
        };
        types.push(format!(
            "{{\"name\":{},\"public\":{}{},{definition}}}",
            quote(&n.name),
            n.public,
            generics(&n.generics, env)
        ));
    }
    for r in &program.records {
        if !r.public && r.name.contains('.') {
            continue;
        }
        let properties = if r.resource {
            r#""resource":true,"linear":true,"opaque":true"#.into()
        } else {
            let visible = r
                .fields
                .iter()
                .filter(|f| !f.private)
                .cloned()
                .collect::<Vec<_>>();
            let opaque = if visible.len() != r.fields.len() {
                r#""opaque":true,"#
            } else {
                ""
            };
            format!("{opaque}\"fields\":{}", fields(&visible, env))
        };
        types.push(format!(
            "{{\"name\":{},\"public\":{}{},{properties}}}",
            quote(&r.name),
            r.public,
            generics(&r.generics, env)
        ));
    }
    let mut extra = String::new();
    if !program.constants.is_empty() {
        let constants = program
            .constants
            .iter()
            .filter(|c| c.public || !c.name.contains('.'))
            .map(|c| {
                format!(
                    "{{\"name\":{},\"type\":{},\"value\":{}}}",
                    quote(&c.name),
                    quote(c.kind.name()),
                    c.value
                )
            })
            .collect::<Vec<_>>();
        write!(extra, ",\"constants\":[{}]", constants.join(",")).unwrap();
    }
    format!(
        "{{\"module\":{},\"imports\":{},\"types\":[{}],\"functions\":[{}]{extra}}}",
        program
            .module
            .as_ref()
            .map_or("null".into(), |(_, n)| quote(n)),
        strings(
            &program
                .imports
                .iter()
                .map(|(_, n)| n.to_string())
                .collect::<Vec<_>>()
        ),
        types.join(","),
        functions.join(",")
    )
}
