use crate::ast::Result;
use crate::parser;
use std::collections::BTreeSet;
use std::fmt::Write;

#[derive(Clone, Copy, PartialEq)]
enum Group {
    Block,
    Cases,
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
    let tokens = |s| -> Result<_> {
        let (raw, angles) = parser::spellings(file, s, tests)?;
        let mut parts = vec![];
        let mut brackets = BTreeSet::new();
        for (mut pos, mut part) in raw {
            // Only the parser knows which characters in >> or >= close a type.
            while !part.is_empty() && angles.contains(&pos) {
                brackets.insert(parts.len());
                parts.push(&part[..1]);
                part = &part[1..];
                pos.column += 1;
            }
            if !part.is_empty() {
                parts.push(part.trim_end());
            }
        }
        Ok((parts, brackets))
    };
    let (parts, angles) = tokens(source)?;
    let widths = lengths(&parts);
    // A comma separates alternatives until the arrow, then ends the arm.
    let mut cases = BTreeSet::new();
    let mut braces = vec![];
    for (i, token) in parts.iter().enumerate() {
        match *token {
            "{" => braces.push(i),
            "}" => {
                braces.pop();
            }
            "=>" => {
                cases.insert(*braces.last().unwrap());
            }
            _ => {}
        }
    }
    let mut actions = BTreeSet::new();
    let mut p = Printer::default();
    let mut prev = "";
    let mut prefix = false;
    let mut decl = false;
    let mut contract = false;
    let mut prev_angle = false;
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
                        | "throw"
                        | "try"
                        | "await"
                        | "catch"
                        | "match"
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
        let angle = angles.contains(&i);
        let space = !prefix
            && !angle
            && !(prev_angle && prev == "<")
            && !matches!(prev, "(" | "[" | "." | ".." | "..=")
            && !matches!(t, ")" | "]" | "," | ";" | ":" | ".." | "..=")
            && (t != "." || matches!(prev, "{" | "," | "borrow" | "move"));
        match t {
            "<" if angle => {
                groups.push(Group::Inline);
                p.add(t, false);
            }
            ">" if angle => {
                groups.pop();
                p.add(t, false);
            }
            "{" => {
                if contract && groups.is_empty() {
                    p.flush();
                    p.depth -= 1;
                    contract = false;
                }
                let group = if cases.contains(&i) {
                    Group::Cases
                } else if new {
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
                let adjacent = expr_end
                    || prev == "requires"
                    || prev == "ensures"
                    || (prev_angle && prev == ">");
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
                actions.remove(&groups.len());
                let group = groups.pop().unwrap();
                if group != Group::Inline {
                    if matches!(group, Group::Fields | Group::Cases) && !matches!(prev, "{" | ",") {
                        p.add(",", false);
                    }
                    p.flush();
                    p.depth -= 1;
                }
                p.add(t, t == "}" && prev != "{");
                if t == "}"
                    && (group == Group::Block && !matches!(groups.last(), Some(Group::Cases))
                        || groups.is_empty()
                        || matches!(groups.last(), Some(Group::Block))
                            && !matches!(
                                next,
                                ";" | "." | "," | ")" | "]" | "[" | "+" | "-" | "==" | "!="
                            ))
                    && !matches!(next, "else" | "catch")
                {
                    if groups.is_empty() {
                        p.gap();
                    } else {
                        p.flush();
                    }
                }
            }
            "=>" => {
                actions.insert(groups.len());
                p.add(t, true);
            }
            "," => {
                if !matches!(next, ")" | "]" | "}")
                    || matches!(groups.last(), Some(Group::Fields | Group::Cases))
                {
                    p.add(t, false);
                }
                if actions.remove(&groups.len())
                    || matches!(groups.last(), Some(Group::Fields | Group::Wrapped))
                {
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
                if matches!(t, "requires" | "ensures") && groups.is_empty() {
                    p.flush();
                    if !contract {
                        p.depth += 1;
                        contract = true;
                    }
                }
                if matches!(t, "struct" | "resource") {
                    decl = true;
                }
                if t == "new" {
                    new = true;
                }
                p.add(t, space);
            }
        }
        prev = t;
        prev_angle = angle;
        prefix = unary;
    }
    p.flush();
    let formatted = if p.out.is_empty() {
        String::new()
    } else {
        format!("{}\n", p.out.trim_end())
    };
    // Never write a transformation that changes the token stream beyond optional commas.
    let normalize = |raw: Vec<&str>| -> Vec<String> {
        let parts: Vec<_> = raw.into_iter().filter(|t| !t.starts_with("//")).collect();
        parts
            .iter()
            .enumerate()
            .filter(|(i, t)| **t != "," || !matches!(parts.get(i + 1), Some(&")" | &"]" | &"}")))
            .map(|(_, t)| t.to_string())
            .collect()
    };
    if normalize(tokens(&formatted)?.0) != normalize(parts) {
        return Err(format!("{file}: formatting changed tokens").into());
    }
    Ok(formatted)
}
