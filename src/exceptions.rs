//! Exceptions have nominal payload types. Each throwing procedure returns a
//! closed set of alternatives. A local handler is a lexical jump, so leaving
//! a scope runs the same cleanup as returning from the procedure.
use crate::ast::*;
use crate::types::{rust_id, Types};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

// One throw (or call) can have both local and escaping alternatives.
#[derive(Default)]
pub struct Routes {
    local: BTreeMap<Pos, BTreeSet<Pos>>,
    pub escapes: BTreeSet<Pos>,
}

impl Routes {
    pub fn handlers(&self, pos: &Pos) -> impl Iterator<Item = &Pos> {
        self.local.get(pos).into_iter().flatten()
    }
}

#[derive(Default)]
pub struct Exceptions {
    handlers: Vec<(ExceptionCase, Pos)>,
    pub routes: Routes,
    // Only uncaught sources contribute to the function's throws clause.
    sources: Vec<(String, Option<String>)>,
}

pub fn label(pos: &Pos) -> String {
    format!("'handler_{}_{}", pos.line, pos.column)
}

// An exception set is a name for its leaf structures. Keep the injection
// path so a grouped catch can bind the original nominal value.
pub struct ExceptionCase {
    pub name: String,
    path: Vec<(String, bool)>,
}

impl ExceptionCase {
    fn wrap(&self, value: &str) -> String {
        self.path
            .iter()
            .rev()
            .fold(value.to_owned(), |v, (tag, indirect)| {
                if *indirect {
                    format!("{tag}(Rc::new({v}))")
                } else {
                    format!("{tag}({v})")
                }
            })
    }
}

impl Types {
    pub fn exception_cases(&self, pos: &Pos, ty: &Type) -> Result<Vec<ExceptionCase>> {
        let mut cases = vec![];
        let mut pending = vec![(ty, vec![])];
        let mut seen = BTreeSet::new();
        while let Some((current, path)) = pending.pop() {
            let Type::Record(name) = current else {
                return Err(pos.issue(
                    "E0202",
                    format!("exception must be a struct, got '{current}'"),
                ));
            };
            if !seen.insert(name) {
                return Err(pos.issue("E0202", format!("duplicate exception '{name}' in '{ty}'")));
            }
            if let Some(variants) = self.nominal.get(name) {
                for (i, v) in variants.iter().enumerate().rev() {
                    let mut next = path.clone();
                    next.push((format!("{}::V{i}", current.rust()), v.indirect));
                    pending.push((&v.ty, next));
                }
            } else if self.records.contains_key(name) && !self.resources.contains_key(name) {
                cases.push(ExceptionCase {
                    name: name.clone(),
                    path,
                });
            } else {
                return Err(pos.issue("E0202", format!("exception must be a struct, got '{name}'")));
            }
        }
        Ok(cases)
    }
}

impl Exceptions {
    pub fn enter(&mut self, types: &Types, catches: &[Arm]) -> Result<usize> {
        let outer = self.handlers.len();
        let mut seen = BTreeSet::new();
        for c in catches {
            for case in types.exception_cases(&c.pos, &c.ty)? {
                if !seen.insert(case.name.clone()) {
                    return Err(c
                        .pos
                        .issue("E0202", format!("duplicate catch for '{}'", case.name)));
                }
                self.handlers.push((case, c.pos.clone()));
            }
        }
        Ok(outer)
    }

    pub fn leave(&mut self, outer: usize) {
        self.handlers.truncate(outer);
    }

    fn handler(&self, ty: &str) -> Option<&(ExceptionCase, Pos)> {
        self.handlers.iter().rev().find(|(case, _)| case.name == ty)
    }

    pub fn throw(
        &mut self,
        types: &Types,
        f: &Function,
        pos: &Pos,
        ty: &Type,
        value: &str,
    ) -> Result<String> {
        types.exception_cases(pos, ty)?;
        self.throw_value(types, f, pos, ty, value)
    }

    fn throw_value(
        &mut self,
        types: &Types,
        f: &Function,
        pos: &Pos,
        ty: &Type,
        value: &str,
    ) -> Result<String> {
        let Type::Record(name) = ty else {
            unreachable!()
        };
        let Some(variants) = types.nominal.get(name) else {
            return self.raise(f, pos, name, value, None);
        };
        let mut code = format!("match {value} {{");
        for (i, v) in variants.iter().enumerate() {
            let inner = if v.indirect {
                "Rc::unwrap_or_clone(error)"
            } else {
                "error"
            };
            let jump = self.throw_value(types, f, pos, &v.ty, inner)?;
            write!(code, "{}::V{i}(error) => {jump},", ty.rust()).unwrap();
        }
        code.push('}');
        Ok(code)
    }

    fn raise(
        &mut self,
        f: &Function,
        pos: &Pos,
        ty: &str,
        value: &str,
        callee: Option<&str>,
    ) -> Result<String> {
        if let Some((case, target)) = self.handler(ty) {
            let jump = format!("break {} ({})", label(target), case.wrap(value));
            let target = target.clone();
            self.routes
                .local
                .entry(pos.clone())
                .or_default()
                .insert(target);
            return Ok(jump);
        }
        if !f
            .throws
            .iter()
            .any(|(_, n)| matches!(n, Type::Record(name) if name == ty))
        {
            let mut error = pos.issue(
                "E0201",
                format!("unhandled exception '{ty}' in '{}'", f.name),
            );
            if let Some(name) = callee {
                error = error.via(vec![f.name.clone(), name.into()]);
            }
            return Err(error);
        }
        self.routes.escapes.insert(pos.clone());
        self.sources.push((ty.into(), callee.map(String::from)));
        Ok(format!(
            "return {}::{}({value})",
            rust_id("out", &f.name),
            rust_id("err", ty)
        ))
    }

    pub fn call(
        &mut self,
        f: &Function,
        pos: &Pos,
        name: &str,
        explicit: bool,
        throws: &[String],
        code: String,
    ) -> Result<String> {
        if throws.is_empty() {
            if explicit {
                return Err(pos.issue("E0202", format!("'{name}' does not throw")));
            }
            return Ok(code);
        }
        if !explicit {
            let missing: Vec<_> = throws
                .iter()
                .map(String::as_str)
                .filter(|ty| self.handler(ty).is_none())
                .collect();
            if !missing.is_empty() {
                return Err(pos
                    .issue(
                        "E0201",
                        format!(
                            "call to '{name}' requires try or a matching catch for {}",
                            missing.join(", ")
                        ),
                    )
                    .via(vec![f.name.clone(), name.into()]));
            }
        }
        let out = rust_id("out", name);
        let mut result = format!("match {code} {{ {out}::Done(value) => value,");
        for ty in throws {
            let jump = self.raise(f, pos, ty, "error", Some(name))?;
            write!(result, "{out}::{}(error) => {jump},", rust_id("err", ty)).unwrap();
        }
        result.push('}');
        Ok(format!("({result})"))
    }
}

// A cycle of forwarding calls alone cannot justify a declaration. Grow
// the known set from explicit throws, fallible built-ins and the contracts
// of abstract callbacks. Specializations use the actual callback's body.
pub fn validate(
    functions: &[(&Function, Exceptions)],
    callbacks: &BTreeMap<String, Prototype>,
) -> Vec<Errors> {
    let mut known = BTreeSet::new();
    loop {
        let before = known.len();
        for (f, exceptions) in functions {
            for (ty, source) in &exceptions.sources {
                if source.as_ref().is_none_or(|n| {
                    crate::types::builtin(n)
                        || callbacks.contains_key(n)
                        || known.contains(&(n, ty))
                }) {
                    known.insert((&f.name, ty));
                }
            }
        }
        if known.len() == before {
            break;
        }
    }
    let mut errors = vec![];
    for (f, _) in functions {
        for (pos, ty) in &f.throws {
            let Type::Record(ty) = ty else { unreachable!() };
            if !known.contains(&(&f.name, ty)) {
                errors.push(
                    pos.issue("E0202", format!("unused exception '{ty}' in '{}'", f.name))
                        .in_function(&f.name),
                );
            }
        }
    }
    errors
}

pub fn emit(code: &mut String, name: &str, ty: &Type, throws: &[String]) {
    if throws.is_empty() {
        return;
    }
    writeln!(
        code,
        "enum {} {{ Done({}),",
        rust_id("out", name),
        ty.rust()
    )
    .unwrap();
    for error in throws {
        writeln!(code, "{}({}),", rust_id("err", error), rust_id("s", error)).unwrap();
    }
    code.push_str("}\n");
}
