use crate::ast::*;
use crate::check::Output;
use crate::diagnostic::{quote, strings};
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
        Int(i) => i.to_string(),
        Byte(b) => literal(&[*b], '\''),
        Str(bytes) => literal(bytes, '"'),
        Bytes(bytes) => format!("b{}", literal(bytes, '"')),
        Var(n) => n.clone(),
        Field(a, k) => format!("{}.{k}", contract(a)),
        Unary(op, a) => format!("{op}({})", contract(a)),
        Binary(op, a, b) => format!("({} {op} {})", contract(a), contract(b)),
        Call(_, args) => format!("len({})", contract(&args[0].value)),
        _ => unreachable!("contract already validated"),
    }
}

fn fields(items: &[Binding]) -> String {
    let entries = items
        .iter()
        .map(|p| {
            format!(
                "{{\"name\":{},\"type\":{}}}",
                quote(&p.name),
                quote(&p.ty.to_string())
            )
        })
        .collect::<Vec<_>>();
    format!("[{}]", entries.join(","))
}

pub fn json(program: &Program, output: &Output) -> String {
    let mut functions = vec![];
    for f in &program.functions {
        if f.test || (!f.public && f.name.contains('.')) {
            continue;
        }
        let origins = output.origins[&f.name]
            .iter()
            .map(|(name, sources)| format!("{}:{}", quote(name), strings(sources)))
            .collect::<Vec<_>>()
            .join(",");
        let contracts = |items: &[Expr]| strings(&items.iter().map(contract).collect::<Vec<_>>());
        functions.push(format!(
            "{{\"name\":{},\"public\":{},\"params\":{},\"return\":{},\"effects\":{},\"requires\":{},\"ensures\":{},\"origins\":{{{origins}}}}}",
            quote(&f.name),f.public,fields(&f.params),quote(&f.result.to_string()),
            strings(&f.effects.iter().map(|(_,n)|n.clone()).collect::<Vec<_>>()),contracts(&f.requires),contracts(&f.ensures)));
    }
    let mut types = vec![];
    for n in &program.nominal {
        if !n.public && n.name.contains('.') {
            continue;
        }
        types.push(format!(
            "{{\"name\":{},\"public\":{},\"base\":{}}}",
            quote(&n.name),
            n.public,
            quote(&n.base.to_string())
        ));
    }
    for r in &program.records {
        if !r.public && r.name.contains('.') {
            continue;
        }
        let properties = if let Some(split) = r.split {
            format!(
                "\"success\":{},\"failure\":{}",
                fields(&r.fields[..split]),
                fields(&r.fields[split..])
            )
        } else {
            format!("\"fields\":{}", fields(&r.fields))
        };
        types.push(format!(
            "{{\"name\":{},\"public\":{},{properties}}}",
            quote(&r.name),
            r.public
        ));
    }
    format!(
        "{{\"module\":{},\"imports\":{},\"types\":[{}],\"functions\":[{}]}}",
        program
            .module
            .as_ref()
            .map_or("null".into(), |(_, n)| quote(n)),
        strings(
            &program
                .imports
                .iter()
                .map(|(_, n)| n.clone())
                .collect::<Vec<_>>()
        ),
        types.join(","),
        functions.join(",")
    )
}
