//! The server serializes calls. A session can borrow the other entries' last
//! committed graphs during an analysis without retaining the entries themselves.
use super::{Cache, Path, PathBuf, Request, Result, Session};
use crate::frontend::cache::Counts;

// Bound retained expanded trees, inputs, failed checks and module snapshots.
// Entries are loaded on demand, so the project can contain any number of files.
const MAX_ENTRIES: usize = 16;

pub struct Project {
    root: PathBuf,
    entries: Vec<Session>,
    analyses: usize,
    hits: usize,
    counts: Counts,
}

impl Project {
    pub fn new(root: &Path) -> Result<Self> {
        let root = root
            .canonicalize()
            .map_err(|e| format!("{}: {e}", root.display()))?;
        if !root.is_dir() {
            return Err("expected a project directory".into());
        }
        Ok(Self {
            root,
            entries: Vec::new(),
            analyses: 0,
            hits: 0,
            counts: Counts::default(),
        })
    }

    pub fn stats(&self) -> String {
        format!(
            "project: entries {}, analyses {}, hits {}, shared {} functions, {}",
            self.entries.len(),
            self.analyses,
            self.hits,
            self.counts.shared(),
            self.counts.report()
        )
    }

    pub fn request(&mut self, path: &Path, shown: &Path, request: Request<'_>) -> Result<String> {
        let name = path.file_name().ok_or("expected a file name")?;
        // Resolve the directory, not the final symlink: its spelling determines
        // the module name, import base, and the source paired with a test.
        let full = self.root.join(path);
        let base = full
            .parent()
            .ok_or("expected a file name")?
            .canonicalize()
            .map_err(|e| format!("{}: {e}", shown.display()))?;
        if !base.starts_with(&self.root) {
            return Err("source outside the project".into());
        }
        let file = base.join(name);
        let previous = self.entries.iter().position(|s| s.path == file);
        let mut entry = match previous {
            Some(i) => self.entries.remove(i),
            None => Session::new(&file, Some(Cache::daemon(&file, false)))?,
        };
        let result = entry.request_in(request, Some(&self.root), &self.entries);
        self.analyses += std::mem::take(&mut entry.analyses);
        self.hits += std::mem::take(&mut entry.hits);
        if let Some(cache) = &mut entry.cache {
            self.counts.collect(cache);
        }
        // A new missing path must not evict an actual program. Retain earlier
        // good summaries through a temporary load error in a known entry.
        if entry.current.is_some() || previous.is_some() {
            self.entries.insert(0, entry);
            self.entries.truncate(MAX_ENTRIES);
        }
        result.map_err(|e| e.rebase(&base, shown.parent().unwrap_or(Path::new(""))))
    }
}
