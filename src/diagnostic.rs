use crate::ast::Pos;
use std::fmt::{self, Write};

pub fn quote(value: &str) -> String {
    let mut s = String::from("\"");
    for c in value.chars() {
        match c {
            '"' => s.push_str("\\\""),
            '\\' => s.push_str("\\\\"),
            '\n' => s.push_str("\\n"),
            '\r' => s.push_str("\\r"),
            '\t' => s.push_str("\\t"),
            '\0'..='\x1f' => write!(s, "\\u{:04x}", c as u32).unwrap(),
            _ => s.push(c),
        }
    }
    s.push('"');
    s
}

pub fn strings(items: &[String]) -> String {
    format!(
        "[{}]",
        items.iter().map(|x| quote(x)).collect::<Vec<_>>().join(",")
    )
}

pub fn explain(code: &str) -> Option<(&'static str, &'static [&'static str])> {
    Some(match code {
        "E0000" => (
            "The compiler could not complete the command.",
            &["Check the command arguments, file paths and Rust toolchain."],
        ),
        "E0001" => (
            "The source does not follow the grammar.",
            &["Check the token at the reported location."],
        ),
        "E0100" => (
            "The expression or declaration is invalid.",
            &["Check the expected type, scope and declaration."],
        ),
        "E0101" => (
            "An operation is invalid for all known inputs.",
            &["Check numeric limits, divisors, indices and exit codes."],
        ),
        "E0102" => (
            "Function arguments do not match the signature.",
            &["Use each parameter name exactly once for calls with multiple arguments."],
        ),
        "E0103" => (
            "The compiler cannot prove that an index or slice is in bounds.",
            &["Guard the bounds, use if let or let else with $Index, $LastIndex or $Offset, or state the required precondition."],
        ),
        "E0201" => (
            "A checked exception is not handled explicitly.",
            &["Catch the exception or use try at the call and declare the type in throws."],
        ),
        "E0202" => (
            "The exception declaration or handler is invalid.",
            &["Use distinct struct types and remove unused throws, redundant try or unreachable handlers."],
        ),
        "E0301" => (
            "The call does not match the function's async declaration.",
            &["Use await only on async calls inside an async function or test. To propagate an exception use try await."],
        ),
        "E0401" => (
            "A binding or write has no observable use.",
            &["Remove the dead write, use the value or replace var with let."],
        ),
        "E0402" => (
            "Control flow cannot reach a statement or branch.",
            &["Review the condition and earlier exits."],
        ),
        "E0501" => (
            "The function contract is invalid or disproved.",
            &["Check the call's preconditions and every return path."],
        ),
        "E0601" => (
            "Module resolution failed.",
            &["Check file names, direct imports, visibility and dependency cycles."],
        ),
        "E0701" => (
            "The previous move consumed this binding.",
            &["Use the new owner or borrow the resource in the earlier call."],
        ),
        "E0702" => (
            "A normal exit can leave a resource without an owner.",
            &["Close or transfer the resource on every normal path."],
        ),
        "E0703" => (
            "Linear values cannot be copied and ordinary values cannot be moved.",
            &["Use move on a linear binding or borrow a resource for one call."],
        ),
        "E0704" => (
            "A loan must be exclusive and end with the call.",
            &["Pass borrow explicitly on a resource or mutable aggregate. Do not move or store a loan."],
        ),
        "E0705" => (
            "This storage location cannot own a linear value.",
            &["Use let for an owned resource and pass it directly."],
        ),
        "E0706" => (
            "Continuing branches disagree about resource ownership.",
            &["Keep or consume the same resources on both paths."],
        ),
        "E0707" => (
            "A loop edge changes ownership of an outer resource.",
            &["Borrow the outer resource or acquire a separate resource inside the loop."],
        ),
        "E0801" => (
            "External functions require a trusted system module and a supported C ABI.",
            &["Declare a private external function in the configured standard library."],
        ),
        "E0901" => (
            "The generic declaration or specialization is invalid.",
            &["Supply explicit value types and synchronous callbacks with matching parameter modes, result and exceptions, without preconditions."],
        ),
        _ => return None,
    })
}

#[derive(Debug)]
struct Diagnostic {
    code: &'static str,
    pos: Option<Pos>,
    function: Option<String>,
    message: String,
    chain: Vec<String>,
    related: Vec<(&'static str, Pos)>,
}

#[derive(Debug)]
pub struct Errors(Vec<Diagnostic>);

impl Errors {
    pub fn new(code: &'static str, pos: Option<Pos>, message: String) -> Self {
        Self(vec![Diagnostic {
            code,
            pos,
            message,
            function: None,
            chain: vec![],
            related: vec![],
        }])
    }
    pub fn in_function(mut self, name: &str) -> Self {
        for d in &mut self.0 {
            d.function = Some(name.into());
        }
        self
    }
    pub fn via(mut self, chain: Vec<String>) -> Self {
        self.0[0].chain = chain;
        self
    }
    pub fn related(mut self, label: &'static str, pos: &Pos) -> Self {
        self.0[0].related.push((label, pos.clone()));
        self
    }
    pub fn collect(errors: Vec<Self>) -> Self {
        // A broken template can be reached through many specializations.
        // Report its own diagnostic once at the declaration site.
        let mut all: Vec<_> = errors.into_iter().flat_map(|e| e.0).collect();
        let template =
            |d: &Diagnostic| d.function.as_deref().is_some_and(crate::generics::symbolic);
        all.sort_by_key(|d| !template(d));
        let mut seen = std::collections::BTreeSet::new();
        all.retain(|d| {
            let site = (d.pos.clone(), d.code);
            if template(d) {
                seen.insert(site)
            } else {
                !seen.contains(&site)
            }
        });
        Self(all)
    }
    pub fn source_names(mut self) -> Self {
        for d in &mut self.0 {
            for text in d
                .function
                .iter_mut()
                .chain(&mut d.chain)
                .chain(std::iter::once(&mut d.message))
            {
                crate::generics::source_names(text);
            }
        }
        self
    }
    pub fn json(&self) -> String {
        let entries = self.0.iter().map(|d| {
            let (reason,hints) = explain(d.code).unwrap();
            let site = |p: &Pos| format!(
                "{{\"file\":{},\"line\":{},\"column\":{}}}",quote(&p.file),p.line,p.column);
            let location = d.pos.as_ref().map_or("null".into(),site);
            let related = d.related.iter().map(|(label, pos)| format!(
                "{{\"label\":{},\"location\":{}}}",quote(label),site(pos)
            )).collect::<Vec<_>>().join(",");
            let name = d.function.as_deref().map_or("null".into(),quote);
            let hints = hints.iter().map(|s|quote(s)).collect::<Vec<_>>().join(",");
            format!("{{\"code\":\"{}\",\"severity\":\"error\",\"function\":{name},\"message\":{},\"location\":{location},\"reason\":{},\"suggestions\":[{hints}],\"chain\":{},\"related\":[{related}]}}",
                d.code,quote(&d.message),quote(reason),strings(&d.chain))
        }).collect::<Vec<_>>();
        format!("[{}]", entries.join(","))
    }
}

impl From<String> for Errors {
    fn from(s: String) -> Self {
        Self::new("E0000", None, s)
    }
}
impl From<&str> for Errors {
    fn from(s: &str) -> Self {
        s.to_owned().into()
    }
}

impl fmt::Display for Errors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, d) in self.0.iter().enumerate() {
            if i > 0 {
                writeln!(f)?;
            }
            if let Some(pos) = &d.pos {
                write!(f, "{pos}: ")?;
            }
            write!(f, "{} {}", d.code, d.message)?;
            if d.chain.len() > 1 {
                write!(f, " via {}", d.chain.join(" -> "))?;
            }
            for (label, pos) in &d.related {
                write!(f, " ({label} at {pos})")?;
            }
        }
        Ok(())
    }
}
