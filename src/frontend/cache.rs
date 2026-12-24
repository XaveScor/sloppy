//! Each slot holds the last complete value. Test results only select tests,
//! never supply code or bypass validation of the current sources.
use super::*;
use std::collections::HashMap;
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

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

// Handles appear only in memory summaries. The same handle can be
// borrowed from a peer or the paired source pass. Retain just the bodies
// referenced by this entry's last committed graphs, like cache.Memory.
type Bodies = HashMap<u64, sM2_ir_Function>;

#[derive(Default)]
struct CheckedBodies {
    saved: Rc<Bodies>,
    pending: Bodies,
    peers: Vec<Rc<Bodies>>,
}

impl CheckedBodies {
    fn insert(&mut self, body: &sM2_ir_Function) -> u64 {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        self.pending.insert(id, body.clone());
        id
    }

    fn borrow_body(&mut self, id: u64) -> Option<sM2_ir_Function> {
        if let Some(body) = self.pending.get(&id) {
            return Some(body.clone());
        }
        let body = self
            .saved
            .get(&id)
            .or_else(|| self.peers.iter().find_map(|p| p.get(&id)))?;
        self.pending.insert(id, body.clone());
        Some(body.clone())
    }
}

pub struct Cache {
    bodies: CheckedBodies,
    dir: PathBuf,
    memory: Option<sM5_cache_Memory>,
    // Present only while analyzing one project entry. Keep committed Sloppy
    // snapshots alive for this transaction, never across LRU eviction.
    peers: Option<Rc<Vec<sM5_cache_Memory>>>,
    cwd: PathBuf,
    root: PathBuf,
    compiler: &'static str,
    stats: bool,
    pub invalid: bool,
    pub emit: bool,
    counts: Counts,
}

#[derive(Default)]
pub struct Counts {
    files: usize,
    parsed: usize,
    functions: usize,
    checked: usize,
    shared: usize,
    scopes: usize,
    resolved: usize,
    expanded: usize,
    units: usize,
    graphs: usize,
    validated: usize,
}

impl Cache {
    // A persistent session has its own incremental slots. It works with an
    // unwritable or disabled disk cache and never publishes into other sessions.
    pub fn memory(input: &Path, stats: bool) -> Self {
        let mut cache = Self::empty(input.to_owned(), stats);
        cache.memory = Some(fM5_cache_memory());
        cache
    }

    pub fn daemon(input: &Path, stats: bool) -> Self {
        let mut cache = Self::memory(input, stats);
        cache.emit = true;
        cache
    }

    pub fn borrow_from<'a>(&mut self, peers: impl Iterator<Item = &'a Cache>) {
        let mut modules = vec![];
        for peer in peers {
            if let Some(memory) = &peer.memory {
                modules.push(memory.clone());
                self.bodies.peers.push(peer.bodies.saved.clone());
            }
        }
        self.peers = Some(Rc::new(modules));
    }

    pub fn finish(&mut self, success: bool) {
        self.peers = None;
        self.bodies.peers.clear();
        if success {
            self.bodies.saved = Rc::new(std::mem::take(&mut self.bodies.pending));
        } else {
            self.bodies.pending.clear();
        }
        if let Some(memory) = &mut self.memory {
            fM5_cache_finish(memory, success);
        }
    }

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
        let mut cache = Self::empty(root, stats);
        cache.dir = dir;
        cache.cwd = cwd;
        cache.compiler = compiler;
        Some(cache)
    }

    fn empty(root: PathBuf, stats: bool) -> Self {
        Self {
            bodies: CheckedBodies::default(),
            dir: PathBuf::new(),
            memory: None,
            peers: None,
            cwd: PathBuf::new(),
            root,
            compiler: "",
            stats,
            invalid: false,
            emit: false,
            counts: Counts::default(),
        }
    }

    fn slot(&self, kind: &str, key: impl Hash) -> PathBuf {
        self.dir.join(format!("{kind}-{:016x}", checksum(key)))
    }

    fn read(&mut self, slot: &Path, input: &[u8]) -> Option<Str> {
        if let Some(memory) = &mut self.memory {
            let key = slot.to_str().unwrap().into();
            return match fM5_cache_lookup(memory, key, Str::owned(input.to_vec())) {
                outM5_cache_lookup::Done(value) => Some(value),
                _ => None,
            };
        }
        self.read_disk(slot, input)
    }

    fn module(&mut self, slot: &Path, input: &[u8]) -> Option<Str> {
        if let (Some(memory), Some(peers)) = (&mut self.memory, &self.peers) {
            let key = slot.to_str().unwrap().into();
            return match fM5_cache_lookup_shared(
                memory,
                peers.clone(),
                key,
                Str::owned(input.to_vec()),
            ) {
                outM5_cache_lookup_shared::Done(value) => Some(value),
                _ => None,
            };
        }
        self.read(slot, input)
    }

    fn read_disk(&self, slot: &Path, input: &[u8]) -> Option<Str> {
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

    fn write(&mut self, slot: &Path, input: &[u8], value: &Str) -> std::io::Result<()> {
        if let Some(memory) = &mut self.memory {
            let key = slot.to_str().unwrap().into();
            fM5_cache_store(memory, key, Str::owned(input.to_vec()), value.clone());
            return Ok(());
        }
        self.write_disk(slot, input, value)
    }

    fn write_disk(&self, slot: &Path, input: &[u8], value: &Str) -> std::io::Result<()> {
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

    pub(super) fn tests(self, context: &sM8_pipeline_Input, backend: compile::Backend) -> TestPlan {
        let inputs =
            fM11_incremental_test_inputs(context.m_program.clone(), context.m_bodies.clone());
        self.test_plan(inputs, backend)
            .expect("invalid compiler test graph")
    }

    pub fn remote_tests(
        self,
        inputs: Vec<u8>,
        backend: compile::Backend,
    ) -> crate::ast::Result<TestPlan> {
        self.test_plan(Str::owned(inputs), backend)
    }

    fn test_plan(self, inputs: Str, backend: compile::Backend) -> crate::ast::Result<TestPlan> {
        let slot = self.slot("tests", (&self.root, backend));
        let input = self.root.as_os_str().as_encoded_bytes();
        let prior = self.read_disk(&slot, input).unwrap_or_else(|| "".into());
        let outM11_incremental_test_plan::Done(state) = fM11_incremental_test_plan(inputs, prior)
        else {
            return Err("invalid test dependency graph".into());
        };
        let mut hits = Vec::new();
        let mut pending = 0;
        for (index, name) in state.m_names.iter().enumerate() {
            if name.len() > 0 {
                if state.m_cached[index] {
                    hits.push(
                        std::str::from_utf8(name.bytes())
                            .map_err(|_| "invalid test name")?
                            .to_owned(),
                    );
                } else {
                    pending += 1;
                }
            }
        }
        Ok(TestPlan {
            cache: self,
            slot,
            state,
            hits,
            pending,
        })
    }

    pub(super) fn parse(
        &mut self,
        file: &str,
        input: &[u8],
        tests: bool,
        has_module: bool,
        parse: impl FnOnce() -> crate::ast::Result<sM3_ast_File>,
    ) -> crate::ast::Result<sM5_trees_Tree> {
        self.counts.files += 1;
        let slot = self.slot("ast", (self.cwd.join(file), tests, has_module));
        if let Some(data) = self.module(&slot, input) {
            if let outM5_trees_load::Done(tree) = fM5_trees_load(data) {
                return Ok(tree);
            }
        }
        self.counts.parsed += 1;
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
        self.counts.scopes += 1;
        let slot = self.slot("resolve", (self.cwd.join(file), prefix, trees.len()));
        if let Some(data) = self.module(&slot, input) {
            if let outM5_trees_unpack::Done(files) = fM5_trees_unpack(data) {
                if files.len() == trees.len() {
                    return Ok(Rc::unwrap_or_clone(files));
                }
            }
        }
        self.counts.resolved += 1;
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

    pub(super) fn expansion(&mut self, tests: bool) -> Str {
        let slot = self.slot("expand", (&self.root, tests));
        self.read(&slot, &[]).unwrap_or_else(|| "".into())
    }

    pub(super) fn expanded(&mut self, tests: bool, count: usize, output: &s_Expanded) {
        self.counts.units += count;
        self.counts.expanded += output.m_expanded as usize;
        if output.m_expanded > 0 {
            let slot = self.slot("expand", (&self.root, tests));
            let _ = self.write(&slot, &[], &output.m_replay);
        }
    }

    pub(super) fn plan(
        &mut self,
        context: &sM8_pipeline_Input,
        tests: bool,
        files: impl Iterator<Item = Str>,
    ) -> Plan<'_> {
        let (slot, paths) = if self.emit {
            (
                PathBuf::from(if tests { "suite" } else { "check" }),
                list(files),
            )
        } else {
            (self.slot("check", (&self.root, tests)), Rc::default())
        };
        let data = self.read(&slot, &[]).unwrap_or_else(|| "".into());
        let paired = if tests && self.emit {
            self.read(Path::new("check"), &[])
                .unwrap_or_else(|| "".into())
        } else {
            "".into()
        };
        let state = f_check_plan(
            context.m_program.clone(),
            context.m_bodies.clone(),
            data,
            paths,
            paired,
            self.peers.clone().unwrap_or_default(),
        );
        self.counts.shared += state.m_shared as usize;
        let changed = state.m_shared > 0 || (tests && self.emit);
        let summaries = state.m_reuse.as_ref().clone();
        let graph = self.slot("effects", (&self.root, tests));
        Plan {
            cache: self,
            slot,
            graph,
            state,
            summaries,
            restored: Rc::default(),
            changed,
        }
    }
}

pub struct TestPlan {
    cache: Cache,
    slot: PathBuf,
    state: sM11_incremental_Tests,
    pub hits: Vec<String>,
    pub pending: usize,
}

impl TestPlan {
    pub fn is_test(&self, index: usize, selector: Option<&[u8]>) -> bool {
        self.state
            .m_names
            .get(index)
            .is_some_and(|name| name.len() > 0 && selector.is_none_or(|s| s == name.bytes()))
    }

    pub fn cached(&self, index: usize) -> bool {
        self.state.m_cached[index]
    }

    // Markers live beside the fresh test binary, outside the fixture tree.
    // Never infer success from test output or a sibling's exit status.
    pub fn marker(&self, index: usize) -> Option<String> {
        self.state.m_record[index].then(|| format!("passed-{index}"))
    }

    pub fn publish_rust(self, scratch: &Path) {
        let passed = (0..self.state.m_record.len())
            .filter(|&i| {
                self.marker(i)
                    .is_some_and(|name| scratch.join(name).is_file())
            })
            .collect::<Vec<_>>();
        self.publish(passed);
    }

    pub fn publish(self, passed: Vec<usize>) {
        let mut results = vec![false; self.state.m_record.len()];
        for index in passed {
            results[index] = true;
        }
        let data = fM11_incremental_test_results(self.state, Rc::new(results));
        if data.len() > 0 {
            let input = self.cache.root.as_os_str().as_encoded_bytes();
            let _ = self.cache.write_disk(&self.slot, input, &data);
        }
    }
}

impl Counts {
    pub fn collect(&mut self, cache: &mut Cache) {
        let c = std::mem::take(&mut cache.counts);
        self.files += c.files;
        self.parsed += c.parsed;
        self.functions += c.functions;
        self.checked += c.checked;
        self.shared += c.shared;
        self.scopes += c.scopes;
        self.resolved += c.resolved;
        self.expanded += c.expanded;
        self.units += c.units;
        self.graphs += c.graphs;
        self.validated += c.validated;
    }

    pub fn report(&self) -> String {
        format!(
            "cache: parsed {}/{} files, checked {}/{} functions, resolved {}/{} modules, expanded {}/{} files, validated {}/{} effect graphs",
            self.parsed, self.files, self.checked, self.functions, self.resolved, self.scopes, self.expanded, self.units, self.validated, self.graphs
        )
    }

    pub fn shared(&self) -> usize {
        self.shared
    }
}

impl Drop for Cache {
    fn drop(&mut self) {
        if self.stats {
            eprintln!("{}", self.counts.report());
        }
    }
}

pub struct Plan<'a> {
    cache: &'a mut Cache,
    slot: PathBuf,
    graph: PathBuf,
    state: sM11_incremental_Plan,
    summaries: Vec<Str>,
    restored: Rc<Vec<sM8_pipeline_Fact>>,
    changed: bool,
}

impl Plan<'_> {
    pub(super) fn prepare(&mut self, ctx: &mut sM8_pipeline_Input) -> crate::ast::Result<()> {
        let mut restored = vec![];
        for (index, def) in ctx.m_program.m_functions.iter().enumerate() {
            if def.m_item.m_external {
                continue;
            }
            self.cache.counts.functions += 1;
            let data = &self.summaries[index];
            if data.len() > 0 {
                if let outM8_pipeline_restore::Done(mut hit) =
                    fM8_pipeline_restore(ctx.clone(), index as u64, data.clone())
                {
                    let needs_body =
                        self.cache.emit && !fM8_generics_symbolic(def.m_item.m_name.clone());
                    if needs_body {
                        if let Some(body) = self.cache.bodies.borrow_body(hit.m_handle) {
                            hit.m_body = Rc::new(vec![body]);
                        }
                    }
                    if !needs_body || !hit.m_body.is_empty() {
                        restored.push(hit);
                        continue;
                    }
                }
            }
            self.cache.counts.checked += 1;
            self.changed = true;
        }
        self.restored = Rc::new(restored);
        if let outM8_pipeline_materialize::errM5_cache_Invalid(_) =
            fM8_pipeline_materialize(ctx, self.restored.clone())
        {
            return Err(self.cache.malformed());
        }
        Ok(())
    }

    pub(super) fn inputs(&mut self) -> (Rc<Vec<sM8_pipeline_Fact>>, Str) {
        (
            self.restored.clone(),
            self.cache
                .read(&self.graph, &[])
                .unwrap_or_else(|| "".into()),
        )
    }

    pub(super) fn finish(mut self, analysis: &sM8_pipeline_Analysis) {
        if analysis.m_graph.len() > 0 {
            self.cache.counts.graphs += 1;
            self.cache.counts.validated += usize::from(analysis.m_validated);
        }
        if !analysis.m_errors.is_empty() {
            return;
        }
        if analysis.m_validated {
            let _ = self.cache.write(&self.graph, &[], &analysis.m_graph);
        }
        if self.changed {
            for fact in analysis.m_facts.iter().filter(|f| f.m_fresh) {
                let handle = fact
                    .m_body
                    .first()
                    .map_or(0, |body| self.cache.bodies.insert(body));
                self.summaries[fact.m_index as usize] = fM8_compiler_save_summary(
                    fact.m_summary.clone(),
                    fact.m_inferred.clone(),
                    handle,
                );
            }
            let data = fM11_incremental_save(self.state, Rc::new(self.summaries));
            let _ = self.cache.write(&self.slot, &[], &data);
        }
    }
}
