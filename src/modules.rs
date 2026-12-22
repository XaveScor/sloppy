//! Resolve file-local names before type checking. Only direct imports are visible.
use crate::ast::*;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

#[derive(Default)]
struct Loader {
    active: BTreeSet<String>,
    exports: BTreeMap<String, BTreeSet<String>>,
    program: Program,
}

pub fn resolve(root: Program, path: &Path) -> Result<Program> {
    let mut loader = Loader::default();
    loader.load(root, path, true)?;
    Ok(loader.program)
}

impl Loader {
    fn load(&mut self, mut unit: Program, path: &Path, root: bool) -> Result<()> {
        let module = unit
            .module
            .as_ref()
            .map(|(_, n)| n.clone())
            .unwrap_or_default();
        if let Some((pos, name)) = &unit.module {
            if path.file_stem().and_then(|s| s.to_str()) != Some(name) {
                return Err(pos.issue("E0601", format!("module name '{name}' must match its file")));
            }
        }
        self.active.insert(module.clone());
        let mut imports = BTreeMap::new();
        for (pos, name) in &unit.imports {
            if imports.insert(name.clone(), pos.clone()).is_some() {
                return Err(pos.issue("E0601", format!("duplicate import '{name}'")));
            }
            if self.active.contains(name) {
                return Err(pos.issue("E0601", format!("cyclic import of '{name}'")));
            }
            if !self.exports.contains_key(name) {
                let src = path.with_file_name(format!("{name}.sloppy"));
                let text = std::fs::read_to_string(&src)
                    .map_err(|e| pos.issue("E0601", format!("cannot import '{name}': {e}")))?;
                let mut dep = Program::default();
                crate::parser::parse(&mut dep, &src.to_string_lossy(), &text, false)?;
                if dep.module.is_none() {
                    return Err(pos.issue(
                        "E0601",
                        format!("expected module {name} in {}", src.display()),
                    ));
                }
                self.load(dep, &src, false)?;
            }
        }
        let mut locals = BTreeSet::new();
        let mut public = BTreeSet::new();
        for (pos, name, visible) in unit
            .records
            .iter()
            .map(|r| (&r.pos, &r.name, r.public))
            .chain(unit.nominal.iter().map(|n| (&n.pos, &n.name, n.public)))
            .chain(unit.functions.iter().map(|f| (&f.pos, &f.name, f.public)))
        {
            if !locals.insert(name.clone())
                || imports.contains_key(name)
                || crate::types::builtin(name)
            {
                return Err(pos.issue(
                    "E0601",
                    format!("duplicate or reserved declaration '{name}'"),
                ));
            }
            if visible {
                public.insert(name.clone());
            }
        }
        let mut scope = Scope {
            prefix: if root {
                String::new()
            } else {
                format!("{module}.")
            },
            locals,
            public: &public,
            imports,
            used: BTreeSet::new(),
            exports: &self.exports,
        };
        for n in &mut unit.nominal {
            scope.ty(&n.pos, &mut n.base, n.public)?;
            n.name.insert_str(0, &scope.prefix);
        }
        for r in &mut unit.records {
            for field in &mut r.fields {
                scope.ty(&field.pos, &mut field.ty, r.public)?;
            }
            r.name.insert_str(0, &scope.prefix);
        }
        for f in &mut unit.functions {
            for p in &mut f.params {
                scope.ty(&p.pos, &mut p.ty, f.public)?;
            }
            scope.ty(&f.pos, &mut f.result, f.public)?;
            for e in f.requires.iter_mut().chain(&mut f.ensures) {
                scope.expr(e)?;
            }
            scope.block(&mut f.body)?;
            f.name.insert_str(0, &scope.prefix);
        }
        for (name, pos) in scope.imports {
            if !scope.used.contains(&name) {
                return Err(pos.issue("E0601", format!("unused import '{name}'")));
            }
        }
        self.active.remove(&module);
        self.exports.insert(module, public);
        if root {
            self.program.module = unit.module;
            self.program.imports = unit.imports;
        }
        self.program.records.extend(unit.records);
        self.program.nominal.extend(unit.nominal);
        self.program.functions.extend(unit.functions);
        Ok(())
    }
}

struct Scope<'a> {
    prefix: String,
    locals: BTreeSet<String>,
    public: &'a BTreeSet<String>,
    imports: BTreeMap<String, Pos>,
    used: BTreeSet<String>,
    exports: &'a BTreeMap<String, BTreeSet<String>>,
}

impl Scope<'_> {
    fn name(&mut self, pos: &Pos, name: &mut String, public: bool) -> Result<()> {
        if let Some((module, member)) = name.split_once('.') {
            if !self.imports.contains_key(module) {
                return Err(pos.issue("E0601", format!("unknown module '{module}'")));
            }
            if !self.exports[module].contains(member) {
                return Err(pos.issue("E0601", format!("private or unknown declaration '{name}'")));
            }
            self.used.insert(module.to_string());
        } else if self.locals.contains(name) {
            if public && !self.public.contains(name) {
                return Err(pos.issue(
                    "E0601",
                    format!("private type '{name}' exposed in public interface"),
                ));
            }
            name.insert_str(0, &self.prefix);
        } else if !self.prefix.is_empty() && !crate::types::builtin(name) {
            // A dependency must never accidentally resolve a name in the entry file.
            name.insert_str(0, &self.prefix);
        }
        Ok(())
    }
    fn ty(&mut self, pos: &Pos, ty: &mut Type, public: bool) -> Result<()> {
        match ty {
            Type::Record(n) => self.name(pos, n, public),
            Type::List(t) | Type::Borrow(t) => self.ty(pos, t, public),
            _ => Ok(()),
        }
    }
    fn expr(&mut self, e: &mut Expr) -> Result<()> {
        use Expression::*;
        match &mut e.kind {
            Call(n, args) => {
                self.name(&e.pos, n, false)?;
                for a in args {
                    self.expr(&mut a.value)?;
                }
            }
            New(n, _, fields) => {
                self.name(&e.pos, n, false)?;
                for (_, value) in fields {
                    self.expr(value)?;
                }
            }
            Field(a, _) | Unary(_, a) | Move(a) | Borrow(a) => self.expr(a)?,
            Binary(_, a, b) | Index(a, b) => {
                self.expr(a)?;
                self.expr(b)?;
            }
            List(xs) => {
                for x in xs {
                    self.expr(x)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    fn block(&mut self, b: &mut Block) -> Result<()> {
        use Statement::*;
        for s in b {
            match &mut s.kind {
                Bind(_, _, ty, e) => {
                    self.ty(&s.pos, ty, false)?;
                    self.expr(e)?;
                }
                Assign(a, b) | Push(a, b) => {
                    self.expr(a)?;
                    self.expr(b)?;
                }
                Call(e) | Return(Some(e)) => self.expr(e)?,
                If(e, yes, no) => {
                    self.expr(e)?;
                    self.block(yes)?;
                    self.block(no)?;
                }
                While(e, body) => {
                    self.expr(e)?;
                    self.block(body)?;
                }
                For(_, _, e, end, body) => {
                    self.expr(e)?;
                    if let Some(end) = end {
                        self.expr(end)?;
                    }
                    self.block(body)?;
                }
                _ => {}
            }
        }
        Ok(())
    }
}
