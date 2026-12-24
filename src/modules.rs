//! Resolve file-local names before type checking. Only direct imports are visible.
use crate::ast::*;
use crate::frontend::cache::Cache;
use crate::parser::{self, Unit};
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
    pub(crate) standard: Option<PathBuf>,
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
    parser::load(root, path, cache, inputs)
}

impl Inputs {
    pub(crate) fn adapter(&mut self, pos: Pos, path: PathBuf) -> Result<Option<PathBuf>> {
        let adapter = crate::ffi::adapter(&pos, &path, self.standard.as_deref())?;
        self.external.push((pos, path, adapter.clone()));
        Ok(adapter)
    }
}
