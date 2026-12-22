//! Resolve file-local names before type checking. Only direct imports are visible.
use crate::ast::*;
use crate::integer::IntKind;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

type Constants = BTreeMap<String, (IntKind, i128)>;

fn standard_root() -> Option<PathBuf> {
    std::env::var_os("SLOPPY_STD")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("std"))
        .canonicalize()
        .ok()
}

// Tests run in the source module and therefore get access to its private
// functions. A symlink must not grant this access to an unrelated suite.
pub fn check_suite(source: &Path, suite: &Path) -> Result<()> {
    let Some(base) = standard_root() else {
        return Ok(());
    };
    if source
        .canonicalize()
        .is_ok_and(|path| path.starts_with(&base))
    {
        let test = suite
            .canonicalize()
            .map_err(|e| format!("{}: {e}", suite.display()))?;
        if !test.starts_with(base) {
            return Err(Pos {
                file: suite.to_string_lossy().as_ref().into(),
                line: 1,
                column: 1,
            }
            .issue(
                "E0801",
                "standard library tests must be inside the trusted directory",
            ));
        }
    }
    Ok(())
}

#[derive(Default)]
struct Loader {
    active: BTreeSet<PathBuf>,
    base: PathBuf,
    standard: Option<PathBuf>,
    constants: Constants,
    exports: BTreeMap<String, BTreeSet<String>>,
    program: Program,
}

pub fn resolve(root: Program, path: &Path) -> Result<Program> {
    let mut loader = Loader {
        base: path.parent().unwrap_or(Path::new(".")).into(),
        standard: standard_root(),
        ..Loader::default()
    };
    loader.load(root, path, None)?;
    Ok(loader.program)
}

impl Loader {
    fn load(&mut self, mut unit: Program, path: &Path, id: Option<&str>) -> Result<()> {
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
        let root = id.is_none();
        let module = id.unwrap_or(&module).to_string();
        let canonical = path.canonicalize().unwrap_or_else(|_| path.to_owned());
        let trusted = self
            .standard
            .as_ref()
            .is_some_and(|base| canonical.starts_with(base));
        if id.is_some() && module.starts_with("std.") != trusted {
            return Err(unit
                .module
                .as_ref()
                .unwrap()
                .0
                .issue("E0601", "module outside its import root"));
        }
        if let Some(f) = unit.functions.iter().find(|f| f.external) {
            if let Some(adapter) =
                crate::ffi::adapter(&f.pos, &canonical, self.standard.as_deref())?
            {
                self.program.adapters.push(adapter);
            }
        }
        self.active.insert(canonical.clone());
        let mut imports = BTreeMap::new();
        for (pos, name) in &unit.imports {
            let alias = name.rsplit('.').next().unwrap().to_string();
            if imports
                .insert(alias.clone(), (pos.clone(), name.clone()))
                .is_some()
            {
                return Err(pos.issue("E0601", format!("duplicate import '{alias}'")));
            }
            if trusted && !name.starts_with("std.") {
                return Err(pos.issue("E0601", "standard modules may only import std modules"));
            }
            if !self.exports.contains_key(name) {
                let (base, rel) = if let Some(rel) = name.strip_prefix("std.") {
                    (
                        self.standard.as_ref().ok_or_else(|| {
                            pos.issue("E0601", "cannot locate std, set SLOPPY_STD")
                        })?,
                        rel,
                    )
                } else {
                    (&self.base, name.as_str())
                };
                let src = base
                    .join(rel.split('.').collect::<PathBuf>())
                    .with_extension("sloppy");
                let resolved = fs::canonicalize(&src)
                    .map_err(|e| pos.issue("E0601", format!("cannot import '{name}': {e}")))?;
                if self.active.contains(&resolved) {
                    return Err(pos.issue("E0601", format!("cyclic import of '{name}'")));
                }
                if name.starts_with("std.") && !resolved.starts_with(base) {
                    return Err(pos.issue("E0601", "module outside the standard library"));
                }
                let text = fs::read_to_string(&resolved)
                    .map_err(|e| pos.issue("E0601", format!("cannot import '{name}': {e}")))?;
                let mut dep = Program::default();
                crate::parser::parse(&mut dep, &src.to_string_lossy(), &text, false)?;
                if dep.module.is_none() {
                    return Err(pos.issue(
                        "E0601",
                        format!("expected module {name} in {}", src.display()),
                    ));
                }
                self.load(dep, &src, Some(name))?;
            }
        }
        let mut locals = BTreeSet::new();
        let mut public = BTreeSet::new();
        for (pos, name, visible) in unit
            .records
            .iter()
            .map(|r| (&r.pos, &r.name, r.public))
            .chain(unit.constants.iter().map(|c| (&c.pos, &c.name, c.public)))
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
        let prefix = if root {
            String::new()
        } else {
            format!("{module}.")
        };
        for c in &mut unit.constants {
            c.name.insert_str(0, &prefix);
            self.constants.insert(c.name.clone(), (c.kind, c.value));
        }
        let mut scope = Scope {
            constants: &self.constants,
            prefix,
            locals,
            public: &public,
            imports,
            generics: BTreeSet::new(),
            used: BTreeSet::new(),
            exports: &self.exports,
        };
        for n in &mut unit.nominal {
            scope.generics(&mut n.generics, n.public)?;
            for ty in &mut n.variants {
                scope.ty(&n.pos, ty, n.public)?;
            }
            n.name.insert_str(0, &scope.prefix);
        }
        for r in &mut unit.records {
            scope.generics(&mut r.generics, r.public)?;
            for field in &mut r.fields {
                scope.ty(&field.pos, &mut field.ty, r.public && !field.private)?;
            }
            if let Some(cleanup) = &mut r.cleanup {
                cleanup.insert_str(0, &scope.prefix);
            }
            r.name.insert_str(0, &scope.prefix);
        }
        for f in &mut unit.functions {
            scope.generics(&mut f.generics, f.public)?;
            for p in &mut f.params {
                scope.binding(&p.pos, &p.name)?;
                scope.ty(&p.pos, &mut p.ty, f.public)?;
            }
            scope.ty(&f.pos, &mut f.result, f.public)?;
            for (pos, ty) in &mut f.throws {
                scope.ty(pos, ty, f.public)?;
            }
            for e in f.requires.iter_mut().chain(&mut f.ensures) {
                scope.expr(e)?;
            }
            scope.block(&mut f.body)?;
            f.name.insert_str(0, &scope.prefix);
        }
        for (name, (pos, _)) in scope.imports {
            if !scope.used.contains(&name) {
                return Err(pos.issue("E0601", format!("unused import '{name}'")));
            }
        }
        self.active.remove(&canonical);
        self.exports.insert(module, public);
        if root {
            self.program.module = unit.module;
            self.program.imports = unit.imports;
        }
        self.program.constants.extend(unit.constants);
        self.program.records.extend(unit.records);
        self.program.nominal.extend(unit.nominal);
        self.program.functions.extend(unit.functions);
        Ok(())
    }
}

struct Scope<'a> {
    generics: BTreeSet<String>,
    prefix: String,
    locals: BTreeSet<String>,
    public: &'a BTreeSet<String>,
    imports: BTreeMap<String, (Pos, String)>,
    constants: &'a Constants,
    used: BTreeSet<String>,
    exports: &'a BTreeMap<String, BTreeSet<String>>,
}

impl Scope<'_> {
    fn generics(&mut self, params: &mut [Generic], public: bool) -> Result<()> {
        self.generics.clear();
        for param in params.iter() {
            let n = &param.name;
            if self.locals.contains(n)
                || self.imports.contains_key(n)
                || crate::types::builtin(n)
                || !self.generics.insert(n.clone())
            {
                return Err(param.pos.issue(
                    "E0901",
                    format!("duplicate or reserved generic parameter '{n}'"),
                ));
            }
        }
        for param in params {
            if let Some(callback) = &mut param.callback {
                for b in &mut callback.params {
                    self.ty(&b.pos, &mut b.ty, public)?;
                }
                self.ty(&param.pos, &mut callback.result, public)?;
                for (pos, ty) in &mut callback.throws {
                    self.ty(pos, ty, public)?;
                }
            }
        }
        Ok(())
    }

    fn binding(&self, pos: &Pos, name: &str) -> Result<()> {
        if self.generics.contains(name) {
            return Err(pos.issue(
                "E0901",
                format!("binding shadows generic parameter '{name}'"),
            ));
        }
        if self
            .constants
            .contains_key(&format!("{}{name}", self.prefix))
            || self.imports.contains_key(name)
        {
            return Err(pos.issue(
                "E0601",
                format!("binding shadows an import or constant '{name}'"),
            ));
        }
        Ok(())
    }
    fn name(&mut self, pos: &Pos, name: &mut String, public: bool) -> Result<()> {
        if let Some((module, member)) = name.split_once('.') {
            if !self.imports.contains_key(module) {
                return Err(pos.issue("E0601", format!("unknown module '{module}'")));
            }
            let id = &self.imports[module].1;
            if !self.exports[id].contains(member) {
                return Err(pos.issue("E0601", format!("private or unknown declaration '{name}'")));
            }
            self.used.insert(module.to_string());
            *name = format!("{id}.{member}");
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
            Type::Record(n) if self.generics.contains(n) => {
                *ty = Type::Param(n.clone());
                Ok(())
            }
            Type::Applied(n, args) => {
                self.name(pos, n, public)?;
                for arg in args {
                    self.ty(pos, arg, public)?;
                }
                Ok(())
            }
            Type::Record(n) => self.name(pos, n, public),
            Type::List(t) | Type::Borrow(t) => self.ty(pos, t, public),
            _ => Ok(()),
        }
    }
    fn expr(&mut self, e: &mut Expr) -> Result<()> {
        use Expression::*;
        // Resolve references to typed constants so contracts and range analysis
        // see both the exact integer and its declared width.
        let constant = match &e.kind {
            Var(name) => self.constants.get(&format!("{}{name}", self.prefix)),
            Field(base, field) if matches!(&base.kind, Var(m) if self.imports.contains_key(m)) => {
                let Var(m) = &base.kind else { unreachable!() };
                let mut name = format!("{m}.{field}");
                self.name(&e.pos, &mut name, false)?;
                Some(
                    self.constants
                        .get(&name)
                        .ok_or_else(|| e.pos.error("expected a constant"))?,
                )
            }
            _ => None,
        };
        if let Some(&(kind, value)) = constant {
            e.kind = Constant(kind, value);
            return Ok(());
        }
        match &mut e.kind {
            Call(n, types, args, _) => {
                if !self.generics.contains(n) {
                    self.name(&e.pos, n, false)?;
                }
                for ty in types {
                    self.ty(&e.pos, ty, false)?;
                }
                for a in args {
                    self.expr(&mut a.value)?;
                }
            }
            New(ty, fields) => {
                self.ty(&e.pos, ty, false)?;
                for (_, value) in fields {
                    self.expr(value)?;
                }
            }
            Field(a, _) | Unary(_, a) | Move(a) | Borrow(a) => self.expr(a)?,
            Slice(base, start, end, _) => {
                self.expr(base)?;
                for e in start.iter_mut().chain(end) {
                    self.expr(e)?;
                }
            }
            Choice(value, cases) => {
                self.expr(value)?;
                for case in cases {
                    self.selector(&case.pos, &mut case.selector)?;
                    self.expr(&mut case.action)?;
                }
            }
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
    fn selector(&mut self, pos: &Pos, selector: &mut Selector) -> Result<()> {
        match selector {
            Selector::Variant(name, ty) => {
                self.binding(pos, name)?;
                self.ty(pos, ty, false)?;
            }
            Selector::Values(items) => {
                for item in items {
                    self.expr(&mut item.start)?;
                    if let Some(end) = &mut item.end {
                        self.expr(end)?;
                    }
                }
            }
            Selector::Else => {}
        }
        Ok(())
    }

    fn arms(&mut self, arms: &mut [Arm]) -> Result<()> {
        for a in arms {
            self.binding(&a.pos, &a.name)?;
            self.ty(&a.pos, &mut a.ty, false)?;
            self.block(&mut a.body)?;
        }
        Ok(())
    }

    fn block(&mut self, b: &mut Block) -> Result<()> {
        use Statement::*;
        for s in b {
            match &mut s.kind {
                Bind(_, name, ty, e) => {
                    self.binding(&s.pos, name)?;
                    self.ty(&s.pos, ty, false)?;
                    self.expr(e)?;
                }
                Guard(name, ty, value, failure) => {
                    self.binding(&s.pos, name)?;
                    self.ty(&s.pos, ty, false)?;
                    self.expr(value)?;
                    self.block(failure)?;
                }
                Select(value, cases) => {
                    self.expr(value)?;
                    for case in cases {
                        self.selector(&case.pos, &mut case.selector)?;
                        self.block(&mut case.action)?;
                    }
                }
                Assign(a, _, b) => {
                    self.expr(a)?;
                    self.expr(b)?;
                }
                Call(e) | Return(Some(e)) | Throw(e) => self.expr(e)?,
                Try(body, arms) => {
                    self.block(body)?;
                    self.arms(arms)?;
                }
                Match(expr, arms, fallback) => {
                    self.expr(expr)?;
                    self.arms(arms)?;
                    if let Some(body) = fallback {
                        self.block(body)?;
                    }
                }
                If(e, yes, no) => {
                    self.expr(e)?;
                    self.block(yes)?;
                    self.block(no)?;
                }
                While(e, body) => {
                    self.expr(e)?;
                    self.block(body)?;
                }
                For(i, name, e, end, _, body) => {
                    self.binding(&s.pos, name)?;
                    if let Some(i) = i {
                        self.binding(&s.pos, i)?;
                    }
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
