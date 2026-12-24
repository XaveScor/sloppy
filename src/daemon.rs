//! Serve one file or an entire project on a Unix socket.
mod auto;
mod transport;
pub(crate) mod unit;

pub(crate) use auto::automatic;

use crate::ast::{Errors, Result};
use crate::compiler::{Project, Request, Session};
use crate::frontend::{cache::Cache, compile::Backend};
use std::env;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const HELP: &str = "Usage:
  sloppy daemon start [DIRECTORY] [--idle-timeout SECONDS]
  sloppy daemon status [DIRECTORY]
  sloppy daemon stop [DIRECTORY]
  sloppy daemon serve [DIRECTORY | FILE.sloppy] --socket PATH [--cache-stats]
  sloppy daemon stop --socket PATH

check, type, inspect, build, run and test start a server on demand. The nearest
.astik or .git directory identifies the project. Without a marker use the
working directory, or the input's directory for a file outside it.
The server exits after 900 idle seconds by default. --no-daemon runs locally.

serve runs in the foreground. Send one command per line:
  check FILE.sloppy
  type FILE.sloppy SYMBOL [--locals]
  inspect FILE.sloppy
Paths are relative to the project. Each reply is a JSON line.
In single-file mode omit FILE.sloppy from socket commands.";

extern "C" {
    fn sl_daemon_setup() -> i32;
    fn sl_daemon_stopped() -> i32;
}

fn stopping() -> bool {
    unsafe { sl_daemon_stopped() != 0 }
}

// A displaced socket must never cause its replacement to be unlinked.
struct Bound<'a> {
    socket: &'a Path,
    identity: fs::Metadata,
}

impl Bound<'_> {
    fn current(&self) -> bool {
        fs::symlink_metadata(self.socket).is_ok_and(|now| {
            now.file_type().is_socket()
                && now.dev() == self.identity.dev()
                && now.ino() == self.identity.ino()
        })
    }
}

impl Drop for Bound<'_> {
    fn drop(&mut self) {
        if self.current() {
            let _ = fs::remove_file(self.socket);
        }
    }
}

enum Service {
    File {
        entry: PathBuf,
        session: Box<Session>,
    },
    Project(Project),
}

impl Service {
    fn new(path: &Path, stats: bool) -> Result<Self> {
        if path.is_dir() {
            return Ok(Self::Project(Project::new(path)?));
        }
        let entry = env::current_dir().map_err(|e| e.to_string())?.join(path);
        let session = Session::new(path, Some(Cache::daemon(path, stats)))?;
        Ok(Self::File {
            entry,
            session: Box::new(session),
        })
    }

    fn stats(&self) -> String {
        match self {
            Self::File { session, .. } => session.stats(),
            Self::Project(project) => project.stats(),
        }
    }

    fn line(&mut self, line: &str) -> Result<String> {
        let project = match self {
            Self::File { session, .. } => return session.line(line, true),
            Self::Project(project) => project,
        };
        // Parse a type query from the right so file names may contain spaces.
        let (verb, rest) = line
            .trim()
            .split_once(char::is_whitespace)
            .ok_or("expected check FILE, type FILE SYMBOL [--locals] or inspect FILE")?;
        let rest = rest.trim_start();
        let (file, command) = match verb {
            "check" | "inspect" => (rest, verb.to_owned()),
            "type" => {
                let (query, flag) = match rest.strip_suffix(" --locals") {
                    Some(q) => (q.trim_end(), " --locals"),
                    None => (rest, ""),
                };
                let (file, symbol) = query
                    .rsplit_once(char::is_whitespace)
                    .ok_or("expected type FILE SYMBOL [--locals]")?;
                (file.trim_end(), format!("type {symbol}{flag}"))
            }
            _ => return Err("unknown project command".into()),
        };
        project.request(
            Path::new(file),
            Path::new(file),
            Request::parse(&command, true)?,
        )
    }

    fn request(&mut self, path: &Path, shown: &Path, command: &str, json: bool) -> Result<String> {
        let request = match command {
            "build-llvm" | "test-llvm" | "build-rust" | "test-rust" if !json => {
                Request::Translate {
                    backend: if command.ends_with("-llvm") {
                        Backend::Llvm
                    } else {
                        Backend::Rust
                    },
                    tests: command.starts_with("test-"),
                    shown,
                }
            }
            _ => Request::parse(command, json)?,
        };
        match self {
            Self::File { entry, session } if path == entry => session.request(request),
            Self::File { .. } => Err("daemon is serving a different file".into()),
            Self::Project(project) => project.request(path, shown, request),
        }
    }
}

fn serve(file: &Path, socket: &Path, stats: bool, idle: Option<Duration>) -> Result<()> {
    let mut service = Service::new(file, stats)?;
    if unsafe { sl_daemon_setup() } != 0 {
        return Err(std::io::Error::last_os_error().to_string().into());
    }
    let mut listener = transport::listen(socket)?;
    let identity = fs::symlink_metadata(socket).map_err(|e| e.to_string())?;
    let bound = Bound { socket, identity };
    let mut clients = Vec::new();
    let mut last_use = Instant::now();
    let project = fs::metadata(file).ok();
    'serve: while !stopping() {
        // Check before poll as well as after an idle wait. A stream of status
        // probes can keep the listener readable without ever doing analysis.
        if clients.is_empty() && idle.is_some_and(|limit| last_use.elapsed() >= limit) {
            break;
        }
        let accept = listener.poll(&mut clients)?;
        if let Some(limit) = idle {
            // A removed/replaced project or socket no longer has clients that
            // can discover this process. Do not retain its cached program.
            if !bound.current()
                || !project.as_ref().is_some_and(|old| {
                    fs::metadata(file)
                        .is_ok_and(|now| old.dev() == now.dev() && old.ino() == now.ino())
                })
                || (!accept && clients.is_empty() && last_use.elapsed() >= limit)
            {
                break;
            }
        }
        // One complete command per ready client per round, even for pipelined
        // requests. Session access and type checking stay on the same thread.
        for index in (0..clients.len()).rev() {
            let client = &mut clients[index];
            let line = match client.read() {
                transport::Read::Waiting => continue,
                transport::Read::Closed => {
                    clients.swap_remove(index);
                    continue;
                }
                transport::Read::Line(line) => line,
            };
            if line == b"status\0" {
                client.send(
                    format!("running pid {}\n{}\0", std::process::id(), service.stats())
                        .into_bytes(),
                );
                clients.swap_remove(index);
                continue;
            }
            if line == b"stop\0" {
                drop(bound);
                client.send(b"0\n\0".to_vec());
                break 'serve;
            }
            if line.contains(&0) {
                client.send(cli_reply(&mut service, &line));
                last_use = Instant::now();
                clients.swap_remove(index);
                continue;
            }
            let result = std::str::from_utf8(&line)
                .map_err(|_| Errors::from("expected a UTF-8 command"))
                .and_then(|line| service.line(line));
            let mut data = result.unwrap_or_else(|e| e.json()).into_bytes();
            data.push(b'\n');
            last_use = Instant::now();
            if !client.send(data) {
                clients.swap_remove(index);
            }
        }
        if accept {
            if let Some(client) = listener.accept()? {
                clients.push(client);
            }
        }
    }
    if stats {
        eprintln!("{}", service.stats());
    }
    Ok(())
}

// The CLI adds format and absolute input path as NUL-separated fields. Check
// the lexical path, since symlinks and relative imports affect module identity.
fn cli_reply(service: &mut Service, line: &[u8]) -> Vec<u8> {
    let mut fields = line.split(|&b| b == 0);
    let mode = fields.next().unwrap();
    let json = mode == b"json";
    let result = (|| {
        let path = fields.next().ok_or("missing file")?;
        let command = fields.next().ok_or("missing command")?;
        let shown = fields.next().unwrap_or(path);
        if fields.next().is_some() || !(json || mode == b"text") {
            return Err("invalid daemon request".into());
        }
        service.request(
            Path::new(std::ffi::OsStr::from_bytes(path)),
            Path::new(std::ffi::OsStr::from_bytes(shown)),
            std::str::from_utf8(command).map_err(|_| "expected UTF-8")?,
            json,
        )
    })();
    let (status, data) = match result {
        Ok(data) => (0, data),
        Err(e) if json => (2, e.json()),
        Err(e) => (2, e.to_string()),
    };
    format!("{status} {}\n{data}\0", service.stats()).into_bytes()
}

pub(crate) fn request(
    socket: &Path,
    file: &Path,
    request: Request<'_>,
    json: bool,
    stats: bool,
) -> Result<Option<String>> {
    let path = env::current_dir().map_err(|e| e.to_string())?.join(file);
    let mut line = if json { b"json\0" } else { b"text\0" }.to_vec();
    line.extend_from_slice(path.as_os_str().as_bytes());
    line.push(0);
    match request {
        Request::Translate { backend, tests, .. } => {
            line.extend_from_slice(if tests { b"test" } else { b"build" });
            line.extend_from_slice(match backend {
                Backend::Llvm => b"-llvm",
                Backend::Rust => b"-rust",
            });
        }
        Request::Check => line.extend_from_slice(b"check"),
        Request::Inspect => line.extend_from_slice(b"inspect"),
        Request::Type { symbol, locals, .. } => {
            if symbol.is_empty() || symbol.contains(char::is_whitespace) {
                return Err("expected a single symbol".into());
            }
            line.extend_from_slice(b"type ");
            line.extend_from_slice(symbol.as_bytes());
            if locals {
                line.extend_from_slice(b" --locals");
            }
        }
    }
    // Keep the original spelling for diagnostics when client and daemon
    // have different working directories. Only the absolute path is opened.
    line.push(0);
    line.extend_from_slice(file.as_os_str().as_bytes());
    let reply = transport::exchange(socket, line)?;
    let (header, data) = reply.split_once('\n').ok_or("invalid daemon reply")?;
    let (code, counts) = header.split_once(' ').ok_or("invalid daemon reply")?;
    if stats {
        eprintln!("{counts}");
    }
    match code {
        "0" => Ok(Some(data.to_owned())),
        "2" => {
            if json {
                println!("{data}");
            } else {
                eprintln!("{data}");
            }
            Ok(None)
        }
        _ => Err("invalid daemon reply".into()),
    }
}

fn stop(socket: &Path) -> Result<()> {
    if transport::exchange(socket, b"stop\0".to_vec())? != "0\n" {
        return Err("invalid daemon reply".into());
    }
    Ok(())
}

fn seconds(value: &std::ffi::OsStr) -> Result<u64> {
    value
        .to_str()
        .and_then(|s| s.parse().ok())
        .filter(|&n| n > 0)
        .ok_or_else(|| "expected a positive idle timeout in seconds".into())
}

pub(crate) fn cli(mut args: impl Iterator<Item = std::ffi::OsString>) -> Result<u8> {
    let action = args.next().unwrap_or_else(|| "status".into());
    let action = action.to_str().ok_or(HELP)?;
    let mut socket = None;
    let mut file = None;
    let mut stats = false;
    let mut idle = None;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--socket") if matches!(action, "serve" | "stop") && socket.is_none() => {
                socket = Some(PathBuf::from(args.next().ok_or(HELP)?));
            }
            Some("--idle-timeout") if action == "start" && idle.is_none() => {
                idle = Some(seconds(&args.next().ok_or(HELP)?)?);
            }
            Some("--cache-stats") if action == "serve" && !stats => stats = true,
            Some(flag) if flag.starts_with('-') => return Err(HELP.into()),
            _ if file.is_none() => file = Some(PathBuf::from(arg)),
            _ => return Err(HELP.into()),
        }
    }
    let path = file.as_deref().unwrap_or(Path::new("."));
    match (action, socket.as_deref()) {
        ("--help" | "-h", None) if file.is_none() => println!("{HELP}"),
        ("serve", Some(socket)) => serve(path, socket, stats, None)?,
        ("stop", Some(socket)) if file.is_none() => stop(socket)?,
        ("__run", None) => {
            auto::Endpoint::new(Path::new("."), false)?.run(seconds(path.as_os_str())?)?
        }
        ("start" | "status" | "stop", None) => {
            let endpoint = auto::Endpoint::new(path, false)?;
            if action == "stop" {
                endpoint.stop()?;
            } else {
                let status = if action == "start" {
                    Some(endpoint.start(idle.unwrap_or(auto::IDLE_SECS))?)
                } else {
                    endpoint.status()?
                };
                match status {
                    Some(reply) => println!("{reply}\nsocket {}", endpoint.socket.display()),
                    None => println!("stopped"),
                }
            }
        }
        _ => return Err(HELP.into()),
    }
    Ok(0)
}
