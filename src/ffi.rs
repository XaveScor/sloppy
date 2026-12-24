//! Private declarations in the configured std tree are the trust boundary.
use crate::ast::{Pos, Result};
use std::path::{Path, PathBuf};

pub fn adapter(pos: &Pos, source: &Path, root: Option<&Path>) -> Result<Option<PathBuf>> {
    let Some(base) = root.filter(|base| source.starts_with(base)) else {
        return Err(pos.issue(
            "E0801",
            "extern declarations require a trusted standard library module",
        ));
    };
    for suffix in [std::env::consts::OS, std::env::consts::FAMILY, ""] {
        let ext = if suffix.is_empty() {
            "c".into()
        } else {
            format!("{suffix}.c")
        };
        let candidate = source.with_extension(ext);
        if candidate.is_file() {
            let adapter = candidate.canonicalize().map_err(|e| pos.error(e))?;
            if !adapter.starts_with(base) {
                return Err(pos.issue("E0801", "native adapter outside the standard library"));
            }
            return Ok(Some(adapter));
        }
    }
    Ok(None)
}
