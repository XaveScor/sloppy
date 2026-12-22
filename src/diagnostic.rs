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
        "E0201" => (
            "An operation or callee requires an undeclared effect.",
            &[
                "Check the call chain and prove bounds where applicable.",
                "Declare the effect if it is intended.",
            ],
        ),
        "E0202" => (
            "The declared effect set is not exact.",
            &["Remove unknown, duplicate or unused effects and omit empty clauses."],
        ),
        "E0301" => (
            "The selected result branch is not established.",
            &["Check .ok on the same immutable binding, or forward the result."],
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
    pub fn collect(errors: Vec<Self>) -> Self {
        Self(errors.into_iter().flat_map(|e| e.0).collect())
    }
    pub fn json(&self) -> String {
        let entries = self.0.iter().map(|d| {
            let (reason,hints) = explain(d.code).unwrap();
            let location = d.pos.as_ref().map_or("null".into(),|p| format!(
                "{{\"file\":{},\"line\":{},\"column\":{}}}",quote(&p.file),p.line,p.column));
            let name = d.function.as_deref().map_or("null".into(),quote);
            let hints = hints.iter().map(|s|quote(s)).collect::<Vec<_>>().join(",");
            format!("{{\"code\":\"{}\",\"severity\":\"error\",\"function\":{name},\"message\":{},\"location\":{location},\"reason\":{},\"suggestions\":[{hints}],\"chain\":{}}}",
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
        }
        Ok(())
    }
}
