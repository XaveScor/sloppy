//! Each slot holds the last complete value. Test results only select tests,
//! never supply code or bypass validation of the current sources.
use super::*;
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};

fn checksum(value: impl Hash) -> u64 {
    let mut state = DefaultHasher::new();
    value.hash(&mut state);
    state.finish()
}

fn directory(root: &Path, local_only: bool) -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("SLOPPY_CACHE_DIR") {
        return (!dir.is_empty()).then(|| PathBuf::from(dir));
    }
    for base in root.ancestors().skip(1) {
        let local = base.join(".astik/local");
        if local.is_dir() {
            return Some(local.join("cache/sloppy"));
        }
    }
    if local_only {
        return None;
    }
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".cache")))
        .map(|p| p.join("sloppy"))
}

pub struct Cache {
    dir: PathBuf,
    cwd: PathBuf,
    root: PathBuf,
    compiler: &'static str,
    stats: bool,
    pub invalid: bool,
    files: usize,
    parsed: usize,
    functions: usize,
    checked: usize,
    scopes: usize,
    resolved: usize,
    expanded: usize,
    units: usize,
    graphs: usize,
    validated: usize,
}

impl Cache {
    pub fn open(input: &Path, stats: bool) -> Option<Self> {
        Self::open_in(input, stats, false)
    }

    pub fn for_tests(suite: &Path) -> Option<Self> {
        let path = std::env::current_dir().ok()?.join(suite);
        let root = path.parent()?.canonicalize().ok()?.join(path.file_name()?);
        Self::open_in(&root, false, true)
    }

    fn open_in(input: &Path, stats: bool, local_only: bool) -> Option<Self> {
        // The intermediate bootstrap compiler is built without a cache ID.
        let compiler = option_env!("SLOPPY_CACHE_VERSION")?;
        let cwd = std::env::current_dir().ok()?;
        let root = cwd.join(input);
        let dir = directory(&root, local_only)?;
        fs::create_dir_all(&dir).ok()?;
        Some(Self {
            dir,
            cwd,
            root,
            compiler,
            stats,
            invalid: false,
            files: 0,
            parsed: 0,
            functions: 0,
            checked: 0,
            scopes: 0,
            resolved: 0,
            expanded: 0,
            units: 0,
            graphs: 0,
            validated: 0,
        })
    }

    fn slot(&self, kind: &str, key: impl Hash) -> PathBuf {
        self.dir.join(format!("{kind}-{:016x}", checksum(key)))
    }

    fn read(&self, slot: &Path, input: &[u8]) -> Option<Str> {
        let data = fs::read(slot).ok()?;
        let (tag, rest) = data.split_at_checked(8)?;
        let rest = rest.strip_prefix(&input.len().to_le_bytes())?;
        let payload = rest.strip_prefix(input)?;
        if tag != checksum((self.compiler, slot, input, payload)).to_le_bytes() {
            return None;
        }
        Some(Str {
            start: data.len() - payload.len(),
            end: data.len(),
            data: Bytes::Shared(Rc::new(data)),
        })
    }

    fn write(&self, slot: &Path, input: &[u8], value: &Str) -> std::io::Result<()> {
        let tmp = slot.with_extension(format!("{}.tmp", std::process::id()));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut output = options.open(&tmp)?;
        let result = (|| {
            let payload = value.bytes();
            output.write_all(&checksum((self.compiler, slot, input, payload)).to_le_bytes())?;
            output.write_all(&input.len().to_le_bytes())?;
            output.write_all(input)?;
            output.write_all(payload)?;
            fs::rename(&tmp, slot)
        })();
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result
    }

    pub fn tests(&self, context: &effects::Context) -> TestPlan<'_> {
        let slot = self.slot("tests", &self.root);
        let input = self.root.as_os_str().as_encoded_bytes();
        let prior = self.read(&slot, input).unwrap_or_else(|| "".into());
        let state = fM11_incremental_test_plan(context.1.clone(), prior);
        let mut hits = Vec::new();
        let mut pending = 0;
        for (index, f) in context.1.m_functions.iter().enumerate() {
            if f.m_item.m_testing {
                if state.m_cached[index] {
                    hits.push(f.m_item.m_name.text().to_owned());
                } else {
                    pending += 1;
                }
            }
        }
        TestPlan {
            cache: self,
            slot,
            state,
            hits,
            pending,
        }
    }

    pub(super) fn parse(
        &mut self,
        file: &str,
        input: &[u8],
        tests: bool,
        has_module: bool,
        parse: impl FnOnce() -> crate::ast::Result<sM3_ast_File>,
    ) -> crate::ast::Result<sM5_trees_Tree> {
        self.files += 1;
        let slot = self.slot("ast", (self.cwd.join(file), tests, has_module));
        if let Some(data) = self.read(&slot, input) {
            if let outM5_trees_load::Done(tree) = fM5_trees_load(data) {
                return Ok(tree);
            }
        }
        self.parsed += 1;
        let tree = fM5_trees_store(parse()?);
        let _ = self.write(&slot, input, &tree.m_data);
        Ok(tree)
    }

    // A malformed deferred body cannot be recovered from its header. Restart
    // this check from source, including any separate check of a test's source.
    pub(super) fn malformed(&mut self) -> crate::ast::Errors {
        self.invalid = true;
        "invalid cached tree".into()
    }

    pub(super) fn resolve(
        &mut self,
        file: &str,
        prefix: &str,
        input: &[u8],
        trees: Vec<sM5_trees_Tree>,
        rewrite: impl FnOnce(Vec<sM3_ast_File>) -> crate::ast::Result<Vec<sM3_ast_File>>,
    ) -> crate::ast::Result<Vec<sM5_trees_Tree>> {
        self.scopes += 1;
        let slot = self.slot("resolve", (self.cwd.join(file), prefix, trees.len()));
        if let Some(data) = self.read(&slot, input) {
            if let outM5_trees_unpack::Done(files) = fM5_trees_unpack(data) {
                if files.len() == trees.len() {
                    return Ok(Rc::unwrap_or_clone(files));
                }
            }
        }
        self.resolved += 1;
        let mut files = vec![];
        for tree in trees {
            let outM5_trees_complete::Done(file) = fM5_trees_complete(tree) else {
                return Err(self.malformed());
            };
            files.push(file);
        }
        let resolved = list(rewrite(files)?.into_iter().map(fM5_trees_store));
        let _ = self.write(&slot, input, &fM5_trees_pack(resolved.clone()));
        Ok(Rc::unwrap_or_clone(resolved))
    }

    pub(super) fn expansion(&self, tests: bool) -> Str {
        let slot = self.slot("expand", (&self.root, tests));
        self.read(&slot, &[]).unwrap_or_else(|| "".into())
    }

    pub(super) fn expanded(&mut self, tests: bool, count: usize, output: &s_Expanded) {
        self.units += count;
        self.expanded += output.m_expanded as usize;
        if output.m_expanded > 0 {
            let slot = self.slot("expand", (&self.root, tests));
            let _ = self.write(&slot, &[], &output.m_replay);
        }
    }

    pub(super) fn plan(
        &mut self,
        context: &effects::Context,
        bodies: Rc<Vec<sM5_trees_Body>>,
        tests: bool,
    ) -> Plan<'_> {
        let slot = self.slot("check", (&self.root, tests));
        let data = self.read(&slot, &[]).unwrap_or_else(|| "".into());
        let state = f_check_plan(context.1.clone(), bodies, data);
        let summaries = state.m_reuse.as_ref().clone();
        let graph = self.slot("effects", (&self.root, tests));
        Plan {
            cache: self,
            slot,
            graph,
            state,
            summaries,
            restored: vec![],
            changed: false,
        }
    }
}

pub struct TestPlan<'a> {
    cache: &'a Cache,
    slot: PathBuf,
    state: sM11_incremental_Tests,
    pub hits: Vec<String>,
    pub pending: usize,
}

impl TestPlan<'_> {
    pub fn cached(&self, index: usize) -> bool {
        self.state.m_cached[index]
    }

    // Markers live beside the fresh test binary, outside the fixture tree.
    // Never infer success from test output or a sibling's exit status.
    pub fn marker(&self, index: usize) -> Option<String> {
        self.state.m_record[index].then(|| format!("passed-{index}"))
    }

    pub fn publish(self, scratch: &Path) {
        let passed = list((0..self.state.m_record.len()).map(|i| {
            self.marker(i)
                .is_some_and(|name| scratch.join(name).is_file())
        }));
        let data = fM11_incremental_test_results(self.state, passed);
        if data.len() > 0 {
            let input = self.cache.root.as_os_str().as_encoded_bytes();
            let _ = self.cache.write(&self.slot, input, &data);
        }
    }
}

impl Drop for Cache {
    fn drop(&mut self) {
        if self.stats {
            eprintln!(
                "cache: parsed {}/{} files, checked {}/{} functions, resolved {}/{} modules, expanded {}/{} files, validated {}/{} effect graphs",
                self.parsed, self.files, self.checked, self.functions, self.resolved, self.scopes, self.expanded, self.units, self.validated, self.graphs
            );
        }
    }
}

pub struct Plan<'a> {
    cache: &'a mut Cache,
    slot: PathBuf,
    graph: PathBuf,
    state: sM11_incremental_Plan,
    summaries: Vec<Str>,
    restored: Vec<Option<effects::Effects>>,
    changed: bool,
}

impl Plan<'_> {
    pub(super) fn restore_body(
        &mut self,
        body: &sM5_trees_Body,
        f: &mut sM3_ast_Function,
    ) -> crate::ast::Result<()> {
        if body.m_statements.len() > 0 {
            let outM5_trees_restore::Done(statements) = fM5_trees_restore(body.clone()) else {
                return Err(self.cache.malformed());
            };
            f.m_body = statements;
        }
        Ok(())
    }

    pub(super) fn effects_known(&mut self, graph: &Str) -> bool {
        self.cache.graphs += 1;
        if self
            .cache
            .read(&self.graph, &[])
            .is_some_and(|prior| &prior == graph)
        {
            return true;
        }
        self.cache.validated += 1;
        false
    }

    pub(super) fn save_effects(&self, graph: &Str) {
        let _ = self.cache.write(&self.graph, &[], graph);
    }

    pub(super) fn prepare(
        &mut self,
        ctx: &effects::Context,
        f: &crate::ast::Function,
        index: usize,
    ) -> bool {
        let data = &self.summaries[index];
        let mut hit = None;
        if !f.external && data.len() > 0 {
            let mut effects = effects::Effects::new(ctx, f, index);
            if effects.restore(data.clone()) {
                hit = Some(effects);
            }
        }
        let reused = hit.is_some();
        self.restored.push(hit);
        reused
    }

    pub fn reuse(&mut self, index: usize) -> Option<effects::Effects> {
        self.cache.functions += 1;
        let hit = self.restored[index].take();
        if hit.is_none() {
            self.cache.checked += 1;
            self.changed = true;
        }
        hit
    }

    pub fn record(&mut self, effects: &effects::Effects) {
        self.summaries[effects.index] = effects.save();
    }

    pub fn publish(self) {
        if self.changed {
            let data = fM11_incremental_save(self.state, Rc::new(self.summaries));
            let _ = self.cache.write(&self.slot, &[], &data);
        }
    }
}
