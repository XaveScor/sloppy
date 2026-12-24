//! Discovery and lifetime of the background copy of this executable.
use super::{serve, transport, Request};
use crate::ast::Result;
use std::env;
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

pub(super) const IDLE_SECS: u64 = 900;
const START_TIMEOUT: Duration = Duration::from_secs(5);

extern "C" {
    fn geteuid() -> u32;
    fn setsid() -> i32;
}

fn directory(path: &Path, create: bool) -> io::Result<bool> {
    if create {
        match fs::DirBuilder::new().mode(0o700).create(path) {
            Ok(()) => (),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e),
        }
    }
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() && m.uid() == unsafe { geteuid() } && m.mode() & 0o077 == 0 => Ok(true),
        Ok(_) => Err(io::Error::other(format!(
            "unsafe daemon directory {}",
            path.display()
        ))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn discover(dir: &Path, source: bool) -> io::Result<PathBuf> {
    let cwd = env::current_dir()?;
    let dir = cwd.join(dir).canonicalize()?;
    if !dir.is_dir() {
        return Err(io::Error::other("expected a project directory"));
    }
    for base in dir.ancestors() {
        if base.join(".astik").is_dir() || base.join(".git").exists() {
            return Ok(base.to_owned());
        }
    }
    Ok(if source && dir.starts_with(&cwd) {
        cwd
    } else {
        dir
    })
}

pub(super) struct Endpoint {
    root: PathBuf,
    standard: PathBuf,
    base: PathBuf,
    dir: PathBuf,
    pub socket: PathBuf,
}

impl Endpoint {
    pub fn new(dir: &Path, source: bool) -> Result<Self> {
        let root = discover(dir, source).map_err(|e| format!("{}: {e}", dir.display()))?;
        let standard = match env::var_os("SLOPPY_STD") {
            Some(p) if p.is_empty() => PathBuf::new(),
            Some(p) => env::current_dir().map_err(|e| e.to_string())?.join(p),
            None => Path::new(env!("CARGO_MANIFEST_DIR")).join("std"),
        };
        // Keep paths below sockaddr_un's limit even for deeply nested projects.
        // Incompatible compilers and different std trees cannot share sessions.
        let mut id = DefaultHasher::new();
        (&root, &standard, env!("SLOPPY_CACHE_VERSION")).hash(&mut id);
        let base = PathBuf::from(format!("/tmp/sloppy-{}", unsafe { geteuid() }));
        let dir = base.join(format!("{:016x}", id.finish()));
        let socket = dir.join("socket");
        Ok(Self {
            root,
            standard,
            base,
            dir,
            socket,
        })
    }

    fn exists(&self) -> Result<bool> {
        for path in [&self.base, &self.dir] {
            if !directory(path, false).map_err(|e| e.to_string())? {
                return Ok(false);
            }
        }
        match fs::symlink_metadata(&self.socket) {
            Ok(m)
                if m.file_type().is_socket()
                    && m.uid() == unsafe { geteuid() }
                    && m.mode() & 0o077 == 0 =>
            {
                Ok(true)
            }
            Ok(_) => Err(format!("invalid daemon socket {}", self.socket.display()).into()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e.to_string().into()),
        }
    }

    pub fn status(&self) -> Result<Option<String>> {
        if !self.exists()? {
            return Ok(None);
        }
        match transport::exchange(&self.socket, b"status\0".to_vec()) {
            Ok(reply) if reply.starts_with("running pid ") => Ok(Some(reply)),
            Ok(_) => Err("unexpected daemon response".into()),
            Err(_) => Ok(None),
        }
    }

    // Only cold starts and explicit shutdowns serialize. The server itself
    // never takes this lock, so clients can wait for readiness while holding it.
    fn gate(&self) -> Result<transport::Lock> {
        directory(&self.base, true).map_err(|e| e.to_string())?;
        let start = Instant::now();
        loop {
            match transport::lock(&self.base) {
                Ok(lock) => return Ok(lock),
                Err(e) if start.elapsed() >= START_TIMEOUT => return Err(e),
                Err(_) => thread::sleep(Duration::from_millis(10)),
            }
        }
    }

    pub fn start(&self, idle: u64) -> Result<String> {
        let _gate = self.gate()?;
        if let Some(status) = self.status()? {
            return Ok(status);
        }
        directory(&self.dir, true).map_err(|e| e.to_string())?;
        let mut child = Command::new(env::current_exe().map_err(|e| e.to_string())?)
            .args(["daemon", "__run"])
            .arg(idle.to_string())
            .current_dir(&self.root)
            .env_clear()
            .env("SLOPPY_STD", &self.standard)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("cannot start daemon: {e}"))?;
        let start = Instant::now();
        loop {
            if let Some(status) = self.status()? {
                return Ok(status);
            }
            if let Some(code) = child.try_wait().map_err(|e| e.to_string())? {
                return Err(format!("daemon exited during startup ({code})").into());
            }
            if start.elapsed() >= START_TIMEOUT {
                return Err("timed out starting daemon".into());
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    pub fn stop(&self) -> Result<()> {
        let _gate = self.gate()?;
        if !self.exists()? {
            return Ok(());
        }
        if self.status()?.is_some() {
            super::stop(&self.socket)?;
        } else {
            // Never remove a busy server's socket just because it did not reply.
            let _lease = transport::lock(&self.dir)?;
            self.clear_stale()?;
        }
        Ok(())
    }

    fn clear_stale(&self) -> Result<()> {
        if self.exists()? {
            fs::remove_file(&self.socket).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub fn run(&self, idle: u64) -> Result<()> {
        if unsafe { setsid() } < 0 {
            return Err(io::Error::last_os_error().to_string().into());
        }
        // A lease spans bind, all queries and unlink. SIGKILL leaves a socket
        // behind but releases the lease. Never replace a regular file or link.
        let _lease = transport::lock(&self.dir)?;
        self.clear_stale()?;
        let result = serve(
            &self.root,
            &self.socket,
            false,
            Some(Duration::from_secs(idle)),
        );
        let _ = fs::remove_dir(&self.dir);
        result
    }
}

pub(crate) fn automatic(
    file: &Path,
    request: Request<'_>,
    json: bool,
    stats: bool,
) -> Result<Option<String>> {
    let endpoint = Endpoint::new(file.parent().unwrap_or(Path::new(".")), true)?;
    if endpoint.exists()? {
        if let Ok(code) = super::request(&endpoint.socket, file, request, json, stats) {
            return Ok(code);
        }
    }
    // The previous server may have exited between discovery and connect.
    // Analysis requests are read-only and can be retried once.
    endpoint.start(IDLE_SECS)?;
    super::request(&endpoint.socket, file, request, json, stats)
}
