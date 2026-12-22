//! Exceptions have nominal payload types. Each throwing procedure returns a
//! closed set of alternatives. A local handler is a lexical jump, so leaving
//! a scope runs the same cleanup as returning from the procedure.
use crate::ast::*;
use crate::types::{rust_id, Types};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

pub type Routes = BTreeMap<Pos, Vec<Pos>>;

#[derive(Default)]
pub struct Exceptions {
    handlers: Vec<(String, Pos)>,
    pub routes: Routes,
    // Only uncaught sources contribute to the function's throws clause.
    sources: Vec<(String, Option<String>)>,
}

pub fn label(pos: &Pos) -> String {
    format!("'handler_{}_{}", pos.line, pos.column)
}

impl Exceptions {
    pub fn enter(&mut self, types: &Types, catches: &[Catch]) -> Result<()> {
        let mut seen = BTreeSet::new();
        for c in catches {
            types.exception(&c.pos, &c.ty)?;
            if !seen.insert(&c.ty) {
                return Err(c
                    .pos
                    .issue("E0202", format!("duplicate catch for '{}'", c.ty)));
            }
            self.handlers.push((c.ty.clone(), c.pos.clone()));
        }
        Ok(())
    }

    pub fn leave(&mut self, catches: &[Catch]) {
        self.handlers.truncate(self.handlers.len() - catches.len());
    }

    fn handler(&self, ty: &str) -> Option<&Pos> {
        self.handlers
            .iter()
            .rev()
            .find(|(t, _)| t == ty)
            .map(|(_, p)| p)
    }

    pub fn raise(
        &mut self,
        f: &Function,
        pos: &Pos,
        ty: &str,
        value: &str,
        callee: Option<&str>,
    ) -> Result<String> {
        if let Some(target) = self.handler(ty).cloned() {
            let jump = format!("break {} ({value})", label(&target));
            self.routes.entry(pos.clone()).or_default().push(target);
            return Ok(jump);
        }
        if !f.throws.iter().any(|(_, n)| n == ty) {
            let mut error = pos.issue(
                "E0201",
                format!("unhandled exception '{ty}' in '{}'", f.name),
            );
            if let Some(name) = callee {
                error = error.via(vec![f.name.clone(), name.into()]);
            }
            return Err(error);
        }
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
// the known set from explicit throws and the fallible built-ins.
pub fn validate(functions: &[(&Function, Exceptions)]) -> Vec<Errors> {
    let mut known = BTreeSet::new();
    loop {
        let before = known.len();
        for (f, exceptions) in functions {
            for (ty, source) in &exceptions.sources {
                if source
                    .as_ref()
                    .is_none_or(|n| crate::types::builtin(n) || known.contains(&(n, ty)))
                {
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
