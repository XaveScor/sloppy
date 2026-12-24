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

// Track both the spelling used by the loader and the canonical target. A
// symlink can change module identity or trust without changing a single byte.
pub struct Inputs {
    project: Option<PathBuf>,
    standard: Option<PathBuf>,
    files: Vec<(PathBuf, PathBuf, String)>,
    external: Vec<(Pos, PathBuf, Option<PathBuf>)>,
}

impl Inputs {
    pub fn new() -> Self {
        Self::in_project(None)
    }

    pub fn in_project(project: Option<&Path>) -> Self {
        Self {
            project: project.map(Path::to_owned),
            standard: standard_root(),
            files: vec![],
            external: vec![],
        }
    }

    pub fn read(
        &mut self,
        path: &Path,
        canonical: PathBuf,
        standard: bool,
    ) -> std::io::Result<&str> {
        // The loader independently confines std.* imports to the configured
        // standard library. All other files, including suite sources, are local.
        if let Some(root) = &self.project {
            if !standard && !canonical.starts_with(root) {
                return Err(std::io::Error::other("source outside the project"));
            }
            if !canonical.is_file() {
                return Err(std::io::Error::other("expected a regular file"));
            }
        }
        let text = fs::read_to_string(&canonical)?;
        self.files.push((path.to_owned(), canonical, text));
        Ok(&self.files.last().unwrap().2)
    }

    pub fn current(&self) -> bool {
        self.standard == standard_root()
            && self.files.iter().all(|(path, canonical, text)| {
                path.canonicalize().is_ok_and(|p| &p == canonical)
                    && (self.project.is_none() || canonical.is_file())
                    && fs::read(canonical).is_ok_and(|bytes| bytes == text.as_bytes())
            })
            && self.external.iter().all(|(pos, path, old)| {
                crate::ffi::adapter(pos, path, self.standard.as_deref())
                    .is_ok_and(|current| &current == old)
            })
    }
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

struct Loader<'a> {
    cache: Option<&'a mut Cache>,
    inputs: &'a mut Inputs,
    active: BTreeSet<PathBuf>,
    base: PathBuf,
    standard: Option<PathBuf>,
    registry: parser::Registry,
    loaded: BTreeSet<String>,
    program: parser::Resolved,
}

#[cfg(test)]
pub fn resolve(root: Unit, path: &Path) -> Result<parser::Resolved> {
    resolve_with_cache(root, path, None, &mut Inputs::new())
}

pub fn resolve_with_cache(
    root: Unit,
    path: &Path,
    cache: Option<&mut Cache>,
    inputs: &mut Inputs,
) -> Result<parser::Resolved> {
    let mut loader = Loader {
        cache,
        base: path.parent().unwrap_or(Path::new(".")).into(),
        standard: inputs.standard.clone(),
        inputs,
        active: BTreeSet::new(),
        registry: parser::Registry::default(),
        loaded: BTreeSet::new(),
        program: parser::Resolved::default(),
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
            let adapter = crate::ffi::adapter(pos, &canonical, self.standard.as_deref())?;
            self.inputs
                .external
                .push((pos.clone(), canonical.clone(), adapter.clone()));
            if let Some(adapter) = adapter {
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
                let text = self
                    .inputs
                    .read(&src, resolved, name.starts_with("std."))
                    .map_err(|e| pos.issue("E0601", format!("cannot import '{name}': {e}")))?;
                let mut dep = Unit::default();
                parser::read_with_cache(
                    &mut dep,
                    &src.to_string_lossy(),
                    text,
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
