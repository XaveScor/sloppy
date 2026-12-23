//! Resolve file-local names before type checking. Only direct imports are visible.
use crate::ast::*;
use crate::frontend::cache::Cache;
use crate::parser::{self, Unit};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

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
struct Loader<'a> {
    cache: Option<&'a mut Cache>,
    active: BTreeSet<PathBuf>,
    base: PathBuf,
    standard: Option<PathBuf>,
    registry: parser::Registry,
    loaded: BTreeSet<String>,
    program: parser::Resolved,
}

#[cfg(test)]
pub fn resolve(root: Unit, path: &Path) -> Result<parser::Resolved> {
    resolve_with_cache(root, path, None)
}

pub fn resolve_with_cache(
    root: Unit,
    path: &Path,
    cache: Option<&mut Cache>,
) -> Result<parser::Resolved> {
    let mut loader = Loader {
        cache,
        base: path.parent().unwrap_or(Path::new(".")).into(),
        standard: standard_root(),
        ..Loader::default()
    };
    loader.load(root, path, None)?;
    Ok(loader.program)
}

impl Loader<'_> {
    fn load(&mut self, unit: Unit, path: &Path, id: Option<&str>) -> Result<()> {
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
        if let Some(pos) = &unit.external {
            if let Some(adapter) = crate::ffi::adapter(pos, &canonical, self.standard.as_deref())? {
                self.program.adapters.push(adapter);
            }
        }
        self.active.insert(canonical.clone());
        let mut imports = parser::Imports::new();
        for (pos, name) in &unit.imports {
            imports.add(pos, name)?;
            if trusted && !name.starts_with("std.") {
                return Err(pos.issue("E0601", "standard modules may only import std modules"));
            }
            if !self.loaded.contains(name) {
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
                let mut dep = Unit::default();
                parser::read_with_cache(
                    &mut dep,
                    &src.to_string_lossy(),
                    &text,
                    false,
                    self.cache.as_deref_mut(),
                )?;
                if dep.module.is_none() {
                    return Err(pos.issue(
                        "E0601",
                        format!("expected module {name} in {}", src.display()),
                    ));
                }
                self.load(dep, &src, Some(name))?;
            }
        }
        let prefix = if root {
            String::new()
        } else {
            format!("{module}.")
        };
        self.registry.resolve(
            unit,
            &prefix,
            imports,
            &mut self.program,
            self.cache.as_deref_mut(),
        )?;
        self.active.remove(&canonical);
        self.loaded.insert(module);
        Ok(())
    }
}
