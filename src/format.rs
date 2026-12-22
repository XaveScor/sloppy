use crate::ast::{Program, Result};
use crate::{lexer, parser};
use std::fmt::Write;

#[derive(Clone, Copy, PartialEq)]
enum Group {
    Block,
    Fields,
    Inline,
    Wrapped,
}

#[derive(Default)]
struct Printer {
    out: String,
    line: String,
    depth: usize,
}

impl Printer {
    fn flush(&mut self) {
        if !self.line.is_empty() {
            writeln!(
                self.out,
                "{}{}",
                "    ".repeat(self.depth),
                self.line.trim_end()
            )
            .unwrap();
            self.line.clear();
        }
    }
    fn gap(&mut self) {
        self.flush();
        if !self.out.is_empty() && !self.out.ends_with("\n\n") {
            self.out.push('\n');
        }
    }
    fn add(&mut self, s: &str, space: bool) {
        if space && !self.line.is_empty() {
            self.line.push(' ');
        }
        self.line.push_str(s);
    }
}

fn lengths(tokens: &[&str]) -> Vec<usize> {
    let mut lengths = vec![0; tokens.len()];
    let mut stack = vec![];
    let mut total = 0;
    for (i, token) in tokens.iter().enumerate() {
        if *token != "," || !matches!(tokens.get(i + 1), Some(&")" | &"]" | &"}")) {
            total += token.len() + 1;
        }
        match *token {
            "(" | "{" | "[" => stack.push((i, total)),
            ")" | "}" | "]" => {
                if let Some((j, from)) = stack.pop() {
                    lengths[j] = total - from;
                }
            }
            _ => {}
        }
    }
    lengths
}

pub fn format(file: &str, source: &str, tests: bool) -> Result<String> {
    parser::parse(&mut Program::default(), file, source, tests)?;
    let parts = lexer::spellings(file, source)?;
    let widths = lengths(&parts);
    let mut p = Printer::default();
    let mut prev = "";
    let mut prefix = false;
    let mut decl = false;
    let mut result = false;
    let mut contract = false;
    let mut index_type = false;
    let mut new = false;
    let mut groups = vec![];
    for (i, &t) in parts.iter().enumerate() {
        let next = parts.get(i + 1).copied().unwrap_or("");
        if t.starts_with("//") {
            p.flush();
            p.add(t, false);
            p.flush();
            continue;
        }
        let expr_end =
            matches!(prev, ")" | "]" | "}")
                || (prev.as_bytes().first().is_some_and(|c| {
                    c.is_ascii_alphanumeric() || matches!(c, b'_' | b'"' | b'\'')
                }) && !matches!(
                    prev,
                    "return"
                        | "in"
                        | "if"
                        | "while"
                        | "for"
                        | "else"
                        | "requires"
                        | "ensures"
                        | "move"
                        | "borrow"
                ));
        let unary = t == "!" || t == "~" || (t == "-" && !expr_end);
        let space = !prefix
            && !index_type
            && !matches!(prev, "(" | "[" | "." | "..")
            && !matches!(t, ")" | "]" | "," | ";" | ":" | "." | "..");
        if matches!(t, "$Index" | "$LastIndex") {
            index_type = true;
        } else if t == ">" {
            index_type = false;
        }
        match t {
            "{" => {
                if contract && groups.is_empty() {
                    p.flush();
                    p.depth -= 1;
                    contract = false;
                }
                let group = if new {
                    new = false;
                    if widths[i] <= 72 {
                        Group::Inline
                    } else {
                        Group::Fields
                    }
                } else if decl {
                    decl = false;
                    Group::Fields
                } else {
                    Group::Block
                };
                groups.push(group);
                p.add(t, true);
                if group != Group::Inline {
                    p.flush();
                    p.depth += 1;
                }
            }
            "(" | "[" => {
                let adjacent =
                    expr_end || prev == "effects" || prev == "requires" || prev == "ensures";
                p.add(t, space && !adjacent);
                let wrap = widths[i] > 88
                    && parts[i + 1..]
                        .iter()
                        .take_while(|s| !matches!(**s, ")" | "]" | ";"))
                        .any(|s| *s == ",");
                if wrap {
                    p.flush();
                    p.depth += 1;
                }
                groups.push(if wrap { Group::Wrapped } else { Group::Inline });
            }
            "}" | ")" | "]" => {
                let group = groups.pop().unwrap();
                if group != Group::Inline {
                    if group == Group::Fields && !matches!(prev, "{" | ",") {
                        p.add(",", false);
                    }
                    p.flush();
                    p.depth -= 1;
                }
                p.add(t, t == "}" && prev != "{");
                if t == "}"
                    && (group == Group::Block
                        || groups.is_empty()
                        || matches!(groups.last(), Some(Group::Block))
                            && !matches!(
                                next,
                                ";" | "." | "," | ")" | "]" | "[" | "+" | "-" | "==" | "!="
                            ))
                    && next != "else"
                {
                    if groups.is_empty() {
                        result = false;
                        p.gap();
                    } else {
                        p.flush();
                    }
                }
            }
            "," => {
                if !matches!(next, ")" | "]" | "}") || groups.last() == Some(&Group::Fields) {
                    p.add(t, false);
                }
                if matches!(groups.last(), Some(Group::Fields | Group::Wrapped)) {
                    p.flush();
                }
            }
            ";" => {
                p.add(t, false);
                if groups.is_empty() && next != "import" {
                    p.gap();
                } else {
                    p.flush();
                }
            }
            _ => {
                if t == "result" && groups.is_empty() && matches!(prev, "" | "pub" | "}" | ";") {
                    result = true;
                }
                if matches!(t, "requires" | "ensures") && groups.is_empty() {
                    p.flush();
                    if !contract {
                        p.depth += 1;
                        contract = true;
                    }
                }
                if t == "struct"
                    || t == "resource"
                    || (result
                        && matches!(t, "success" | "failure")
                        && next == "{"
                        && !new
                        && groups.last() == Some(&Group::Block))
                {
                    decl = true;
                }
                if t == "new" {
                    new = true;
                }
                p.add(t, space);
            }
        }
        prev = t;
        prefix = unary;
    }
    p.flush();
    let formatted = if p.out.is_empty() {
        String::new()
    } else {
        format!("{}\n", p.out.trim_end())
    };
    // Never write a transformation that changes the token stream beyond optional commas.
    let normalize = |s: &str| -> Result<Vec<String>> {
        let parts: Vec<_> = lexer::spellings(file, s)?
            .into_iter()
            .filter(|t| !t.starts_with("//"))
            .collect();
        Ok(parts
            .iter()
            .enumerate()
            .filter(|(i, t)| **t != "," || !matches!(parts.get(i + 1), Some(&")" | &"]" | &"}")))
            .map(|(_, t)| t.to_string())
            .collect())
    };
    if normalize(&formatted)? != normalize(source)? {
        return Err(format!("{file}: formatting changed tokens").into());
    }
    Ok(formatted)
}
