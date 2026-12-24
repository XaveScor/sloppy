mod ast;
mod compiler;
#[cfg(all(unix, not(sloppy_bootstrap)))]
mod daemon;
mod ffi;
mod frontend;
mod integer;
mod modules;

use ast::Result;
use compiler::{Request, Session};
use frontend::compile::Backend;
use frontend::{
    cache::{Cache, TestPlan},
    compile as check, diagnostic, parser,
};
use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const HELP: &str = "Usage:
  sloppy --version
  sloppy check FILE.sloppy [--json] [--no-cache | --no-daemon | --socket PATH] [--cache-stats]
  sloppy inspect FILE.sloppy [--no-cache | --no-daemon | --socket PATH] [--cache-stats]
  sloppy type FILE.sloppy SYMBOL [--locals] [--json] [--no-cache | --no-daemon | --socket PATH] [--cache-stats]
  sloppy build FILE.sloppy [-o OUTPUT] [--backend llvm|rust] [--emit-llvm] [OPTIONS]
  sloppy run FILE.sloppy [--backend llvm|rust] [OPTIONS] [-- ARGS...]
  sloppy test [FILE.sloppy | FILE.test.sloppy | DIRECTORY] [--backend llvm|rust] [OPTIONS]
    OPTIONS = [--no-cache | --no-daemon | --socket PATH] [--cache-stats]
    LLVM is the default and uses clang. --emit-llvm writes a .ll file.
    On Unix the default backend will start and reuse a project daemon automatically.
    --no-daemon runs locally. --no-cache also bypasses disk caches.
    Use --socket only with a trusted daemon. Build tools and programs run locally.
  sloppy daemon [start | status | stop] [DIRECTORY]
    See sloppy daemon --help for socket and idle timeout options.
  sloppy session FILE.sloppy [--cache-stats]
    One JSON reply per input line (check | type SYMBOL [--locals] | inspect)
  sloppy explain CODE
  sloppy fmt FILE.sloppy [--check]
  sloppy build FILE.sloppy [-o OUTPUT]
  sloppy run FILE.sloppy [-- ARGS...]
  sloppy test [FILE.sloppy | FILE.test.sloppy | DIRECTORY] [--no-cache] [--cache-stats]";

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<Self> {
        let base = env::temp_dir();
        for i in 0..100 {
            let dir = base.join(format!("sloppy-{}-{i}", std::process::id()));
            match fs::create_dir(&dir) {
                Ok(()) => return Ok(Self(dir)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("{}: {e}", dir.display()).into()),
            }
        }
        Err("could not create temporary build directory".into())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn source_pair(path: &Path) -> Result<(PathBuf, PathBuf)> {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("expected a file name")?;
    let stem = name
        .strip_suffix(".test.sloppy")
        .or_else(|| name.strip_suffix(".sloppy"))
        .filter(|s| !s.is_empty())
        .ok_or("expected .sloppy or .test.sloppy")?;
    Ok((
        path.with_file_name(format!("{stem}.sloppy")),
        path.with_file_name(format!("{stem}.test.sloppy")),
    ))
}

struct Translation {
    code: String,
    adapters: Vec<PathBuf>,
    cases: Vec<(usize, String)>,
}

impl Translation {
    fn new(
        unit: check::Generated,
        adapters: Vec<PathBuf>,
        backend: Backend,
        plan: Option<&TestPlan>,
    ) -> Self {
        let mut code = unit.code;
        let mut cases = vec![];
        for (index, entry) in unit.entries {
            if plan.is_some_and(|p| p.cached(index)) {
                continue;
            }
            match backend {
                Backend::Llvm => cases.push((index, entry)),
                Backend::Rust => check::test_entry(&mut code, index, &entry, plan),
            }
        }
        Self {
            code,
            adapters,
            cases,
        }
    }
}

fn native_rust(unit: &Translation, tests: bool, output: &Path, scratch: &Scratch) -> Result<()> {
    let input = scratch.0.join("program.rs");
    fs::write(&input, &unit.code).map_err(|e| e.to_string())?;
    let mut rustc = Command::new("rustc");
    for (i, source) in unit.adapters.iter().enumerate() {
        let object = scratch.0.join(format!("adapter{i}.o"));
        let status = Command::new("cc")
            .args(["-std=c11", "-O2", "-c"])
            .arg(source)
            .arg("-o")
            .arg(&object)
            .status()
            .map_err(|e| format!("cannot start cc: {e}"))?;
        if !status.success() {
            return Err(format!("cannot compile adapter {}", source.display()).into());
        }
        rustc
            .arg("-C")
            .arg(format!("link-arg={}", object.display()));
    }
    rustc.args([
        "--edition=2021",
        "-C",
        "overflow-checks=yes",
        "-C",
        "opt-level=2",
    ]);
    if tests {
        rustc.arg("--test");
    }
    let status = rustc
        .arg(input)
        .arg("-o")
        .arg(output)
        .status()
        .map_err(|e| format!("cannot start rustc: {e}"))?;
    if !status.success() {
        return Err(format!("native compilation failed ({status})").into());
    }
    Ok(())
}

fn native_llvm(unit: &Translation, output: &Path, scratch: &Scratch) -> Result<()> {
    let input = scratch.0.join("program.ll");
    fs::write(&input, &unit.code).map_err(|e| e.to_string())?;
    let status = Command::new("clang")
        .args(["-O2", "-Wno-override-module"])
        .arg(input)
        .args(&unit.adapters)
        .arg("-o")
        .arg(output)
        .status()
        .map_err(|e| format!("cannot start clang for LLVM compilation: {e}"))?;
    if !status.success() {
        return Err(format!("LLVM compilation failed ({status})").into());
    }
    Ok(())
}

fn discover(dir: &Path, suites: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let name = entry.file_name();
        if kind.is_dir() && name != ".git" && name != ".astik" && name != "target" {
            discover(&entry.path(), suites)?;
        } else if kind.is_file() && name.to_string_lossy().ends_with(".test.sloppy") {
            suites.push(entry.path());
        }
    }
    Ok(())
}

#[derive(Default)]
struct Options {
    backend: Option<Backend>,
    stats: bool,
    uncached: bool,
    local: bool,
    socket: Option<PathBuf>,
}

#[cfg(all(unix, not(sloppy_bootstrap)))]
enum Reply {
    Local,
    Diagnostic,
    Data(String),
}

impl Options {
    fn backend(&self) -> Backend {
        self.backend.unwrap_or(Backend::Llvm)
    }

    fn native(
        &self,
        unit: &Translation,
        tests: bool,
        output: &Path,
        scratch: &Scratch,
    ) -> Result<()> {
        match self.backend() {
            Backend::Llvm => native_llvm(unit, output, scratch),
            Backend::Rust => native_rust(unit, tests, output, scratch),
        }
    }

    fn flag(&mut self, arg: &OsStr, args: &mut std::slice::Iter<'_, OsString>) -> Result<bool> {
        match arg.to_str() {
            Some("--cache-stats") if !self.stats => self.stats = true,
            Some("--no-cache") if !self.uncached && self.socket.is_none() => self.uncached = true,
            Some("--no-daemon") if !self.local && self.socket.is_none() => self.local = true,
            #[cfg(all(unix, not(sloppy_bootstrap)))]
            Some("--socket") if !self.local && !self.uncached && self.socket.is_none() => {
                self.socket = Some(PathBuf::from(args.next().ok_or(HELP)?));
            }
            Some(flag) if flag.starts_with('-') => return Err(HELP.into()),
            _ => return Ok(false),
        }
        Ok(true)
    }

    #[cfg(all(unix, not(sloppy_bootstrap)))]
    fn request(&self, path: &Path, request: Request<'_>, json: bool) -> Result<Reply> {
        let data = if let Some(socket) = &self.socket {
            daemon::request(socket, path, request, json, self.stats)?
        } else if self.local || self.uncached {
            return Ok(Reply::Local);
        } else {
            match daemon::automatic(path, request, json, self.stats) {
                Ok(data) => data,
                Err(e) => {
                    if self.stats {
                        eprintln!("daemon unavailable, checking locally: {e}");
                    }
                    return Ok(Reply::Local);
                }
            }
        };
        // A server diagnostic is final. Only a transport failure may fall back.
        Ok(data.map_or(Reply::Diagnostic, Reply::Data))
    }

    fn translation(
        &self,
        path: &Path,
        tests: bool,
    ) -> Result<Option<(Translation, Option<TestPlan>)>> {
        let backend = self.backend();
        #[cfg(all(unix, not(sloppy_bootstrap)))]
        let reply = self.request(
            path,
            Request::Translate {
                backend,
                tests,
                shown: path,
            },
            false,
        )?;
        #[cfg(all(unix, not(sloppy_bootstrap)))]
        if matches!(reply, Reply::Diagnostic) {
            return Ok(None);
        }
        let cache = if tests && !self.uncached {
            Cache::for_tests(path)
        } else {
            None
        };
        #[cfg(all(unix, not(sloppy_bootstrap)))]
        if let Reply::Data(data) = reply {
            return daemon::unit::decode(&data, backend, tests, cache).map(Some);
        }
        let program = compiler::program(path, tests)?;
        let (unit, plan) = check::local(&program, backend, tests, cache)?;
        Ok(Some((
            Translation::new(unit, program.adapters, backend, plan.as_ref()),
            plan,
        )))
    }
}

fn test(path: &Path, options: &Options) -> Result<u8> {
    let stats = options.stats;
    let mut suites = vec![];
    if path.is_dir() {
        discover(path, &mut suites).map_err(|e| format!("{}: {e}", path.display()))?;
        suites.sort();
    } else {
        suites.push(source_pair(path)?.1);
    }
    if suites.is_empty() {
        return Err("no .test.sloppy files found".into());
    }
    let mut failed = false;
    for suite in suites {
        println!("{}", suite.display());
        let Some((unit, plan)) = options.translation(&suite, true)? else {
            return Ok(2);
        };
        if let Some(tests) = &plan {
            for name in &tests.hits {
                println!("test {name} ... cached");
            }
            if stats {
                eprintln!(
                    "cache: running {}/{} tests, {} cached",
                    tests.pending,
                    tests.pending + tests.hits.len(),
                    tests.hits.len()
                );
            }
            if tests.pending == 0 {
                continue;
            }
        } else if stats {
            eprintln!("cache: disabled");
        }
        let scratch = Scratch::new()?;
        let output = scratch.0.join("tests");
        options.native(&unit, true, &output, &scratch)?;
        // A suite can run this exact compiler and create fixtures outside the source tree.
        let fixtures = scratch.0.join("fixtures");
        fs::create_dir(&fixtures).map_err(|e| format!("{}: {e}", fixtures.display()))?;
        let exe = env::current_exe().map_err(|e| e.to_string())?;
        let command = || {
            let mut child = Command::new(&output);
            child
                .env("SLOPPY_EXE", &exe)
                .env("SLOPPY_TEST_DIR", &fixtures)
                .arg("--test-threads=1");
            child
        };
        if options.backend() == Backend::Llvm {
            // Successful process termination, never user output, is the
            // evidence for publishing this individual test result.
            let mut passed = Vec::new();
            for (index, name) in &unit.cases {
                let status = command().arg(name).status().map_err(|e| e.to_string())?;
                if status.success() {
                    passed.push(*index);
                    println!("test test_{name} ... ok");
                } else {
                    println!("test test_{name} ... FAILED");
                }
            }
            let failures = unit.cases.len() - passed.len();
            failed |= failures != 0;
            println!("test result: {} passed; {} failed", passed.len(), failures);
            if let Some(tests) = plan {
                tests.publish(passed);
            }
        } else {
            failed |= !command().status().map_err(|e| e.to_string())?.success();
            if let Some(tests) = plan {
                tests.publish_rust(&scratch.0);
            }
        }
    }
    Ok(u8::from(failed))
}

fn session(input: &Path, stats: bool) -> Result<u8> {
    let mut session = Session::new(input, Some(Cache::memory(input, stats)))?;
    let mut output = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let line = line.map_err(|e| e.to_string())?;
        let result = session.line(&line, true);
        writeln!(output, "{}", result.unwrap_or_else(|e| e.json()))
            .and_then(|_| output.flush())
            .map_err(|e| e.to_string())?;
    }
    if stats {
        eprintln!("{}", session.stats());
    }
    Ok(0)
}

fn analysis_command(cmd: &str, args: &[std::ffi::OsString]) -> Result<u8> {
    let json = matches!(cmd, "type" | "check") && args.iter().any(|a| a == "--json");
    let run = || -> Result<u8> {
        let mut input = None;
        let mut symbol = None;
        let mut locals = false;
        let mut machine = false;
        let mut options = Options::default();
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            match arg.to_str() {
                Some("--json") if json && !machine => machine = true,
                Some("--locals") if cmd == "type" && !locals => locals = true,
                _ if cmd == "session"
                    && arg.to_string_lossy().starts_with('-')
                    && arg != "--cache-stats" =>
                {
                    return Err(HELP.into())
                }
                _ if options.flag(arg, &mut args)? => (),
                _ if input.is_none() => input = Some(Path::new(arg)),
                Some(name) if cmd == "type" && symbol.is_none() => symbol = Some(name),
                _ => return Err(HELP.into()),
            }
        }
        let path = input.ok_or(HELP)?;
        let request = match cmd {
            "session" => return session(path, options.stats),
            "type" => Request::Type {
                symbol: symbol.ok_or(HELP)?,
                locals,
                json,
            },
            "inspect" => Request::Inspect,
            "check" => Request::Check,
            _ => unreachable!(),
        };
        let (src, _) = source_pair(path)?;
        #[cfg(all(unix, not(sloppy_bootstrap)))]
        match options.request(path, request, json)? {
            Reply::Diagnostic => return Ok(2),
            Reply::Data(data) => {
                if cmd != "check" || json {
                    println!("{data}");
                }
                return Ok(0);
            }
            Reply::Local => (),
        }
        let stats = options.stats;
        let cache = if options.uncached {
            None
        } else {
            Cache::open(&src, stats)
        };
        if stats && cache.is_none() {
            eprintln!("cache: disabled");
        }
        let data = Session::new(path, cache)?.request(request)?;
        if cmd != "check" || json {
            println!("{data}");
        }
        Ok(0)
    };
    match run() {
        Err(e) if json => {
            println!("{}", e.json());
            Ok(2)
        }
        result => result,
    }
}

fn cli() -> Result<u8> {
    let mut args = env::args_os().skip(1);
    let cmd = args.next().ok_or(HELP)?;
    #[cfg(all(unix, not(sloppy_bootstrap)))]
    if cmd == "daemon" || cmd == "deamon" {
        return daemon::cli(args);
    }
    if cmd == "--help" || cmd == "-h" {
        println!("{HELP}");
        return Ok(0);
    }
    if cmd == "--version" {
        if args.next().is_some() {
            return Err(HELP.into());
        }
        println!("sloppy {}", env!("CARGO_PKG_VERSION"));
        return Ok(0);
    }
    if let Some(command @ ("build" | "run" | "test")) = cmd.to_str() {
        return execution_command(command, &args.collect::<Vec<_>>());
    }
    if cmd == "explain" {
        let code = args.next().ok_or(HELP)?.into_string().map_err(|_| HELP)?;
        if args.next().is_some() {
            return Err(HELP.into());
        }
        let explanation = diagnostic::explain(&code).ok_or("unknown diagnostic code")?;
        println!("{explanation}");
        return Ok(0);
    }
    if let Some(command @ ("check" | "inspect" | "type" | "session")) = cmd.to_str() {
        return analysis_command(command, &args.collect::<Vec<_>>());
    }
    if cmd == "fmt" {
        let args: Vec<_> = args.collect();
        let verify = args.iter().any(|s| s == "--check");
        if args.len() != 1 + usize::from(verify) {
            return Err(HELP.into());
        }
        let input = Path::new(args.iter().find(|a| *a != "--check").ok_or(HELP)?);
        let (_, suite) = source_pair(input)?;
        let source = fs::read_to_string(input).map_err(|e| format!("{}: {e}", input.display()))?;
        let formatted = parser::format(&input.to_string_lossy(), &source, input == suite)?;
        if formatted != source {
            if verify {
                return Err(format!("{} needs formatting", input.display()).into());
            }
            fs::write(input, formatted).map_err(|e| format!("{}: {e}", input.display()))?;
        }
        return Ok(0);
    }
    Err(HELP.into())
}

fn execution_command(cmd: &str, args: &[OsString]) -> Result<u8> {
    let mut options = Options::default();
    let mut input = None;
    let mut output = None;
    let mut emit_llvm = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--") if cmd == "run" => break,
            Some("--emit-llvm") if cmd == "build" && !emit_llvm => emit_llvm = true,
            Some(flag)
                if (flag == "--backend" || flag.starts_with("--backend="))
                    && options.backend.is_none() =>
            {
                let name = flag
                    .strip_prefix("--backend=")
                    .or_else(|| args.next()?.to_str())
                    .ok_or(HELP)?;
                options.backend = Some(match name {
                    "rust" => Backend::Rust,
                    "llvm" => Backend::Llvm,
                    _ => {
                        return Err(
                            format!("unknown backend '{name}', expected rust or llvm").into()
                        )
                    }
                });
            }
            Some("-o") if cmd == "build" && output.is_none() => {
                output = Some(PathBuf::from(args.next().ok_or(HELP)?));
            }
            _ if options.flag(arg, &mut args)? => (),
            _ if input.is_none() => input = Some(Path::new(arg)),
            _ => return Err(HELP.into()),
        }
    }
    if emit_llvm {
        if options.backend == Some(Backend::Rust) {
            return Err("--emit-llvm requires the LLVM backend".into());
        }
        options.backend = Some(Backend::Llvm);
    }
    if cmd == "test" {
        return test(input.unwrap_or(Path::new(".")), &options);
    }
    let input = input.ok_or(HELP)?;
    if input != source_pair(input)?.0 {
        return Err("use 'sloppy test' for .test.sloppy files".into());
    }
    let scratch = Scratch::new()?;
    let output = if cmd == "build" {
        let extension = if emit_llvm {
            "ll"
        } else {
            env::consts::EXE_EXTENSION
        };
        let output = output.unwrap_or_else(|| input.with_extension(extension));
        if output.extension().is_some_and(|s| s == "sloppy") {
            return Err("refusing to overwrite Sloppy source".into());
        }
        output
    } else {
        scratch.0.join("program")
    };
    let Some((unit, _)) = options.translation(input, false)? else {
        return Ok(2);
    };
    if emit_llvm {
        if output == Path::new("-") {
            io::stdout()
                .write_all(unit.code.as_bytes())
                .map_err(|e| e.to_string())?;
        } else {
            fs::write(&output, unit.code).map_err(|e| format!("{}: {e}", output.display()))?;
        }
    } else {
        options.native(&unit, false, &output, &scratch)?;
    }
    if cmd == "build" {
        return Ok(0);
    }
    let status = Command::new(output)
        .args(args)
        .status()
        .map_err(|e| e.to_string())?;
    Ok(status.code().unwrap_or(1) as u8)
}

fn main() -> ExitCode {
    match cli() {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::process::Stdio;

    #[test]
    fn examples_with_adjacent_suites() {
        let options = Options {
            uncached: true,
            ..Options::default()
        };
        assert_eq!(test(Path::new("examples"), &options).unwrap(), 0);
        assert_eq!(test(Path::new("std"), &options).unwrap(), 0);
        assert!(source_pair(Path::new("unit.txt")).is_err());
        let (source, suite) = source_pair(Path::new("a/b.test.sloppy")).unwrap();
        assert_eq!(source, Path::new("a/b.sloppy"));
        assert_eq!(suite, Path::new("a/b.test.sloppy"));
    }

    #[test]
    #[cfg(unix)]
    fn unwinding_releases_files_before_the_process_exits() {
        let scratch = Scratch::new().unwrap();
        let binary = scratch.0.join("unwind");
        let mut program = parser::Unit::default();
        parser::read(
            &mut program,
            "unwind.sloppy",
            r#"
import std.fs;
fn crash(f: fs.File) -> void { panic("stop"); }
fn run(path: bytes, early: bool) -> Result<void, fs.FileError> {
    let file: fs.File = try fs.open_read(path);
    if early { panic("stop"); }
    crash(move file);
}
"#,
            false,
        )
        .unwrap();
        // Keep the process alive to distinguish unwinding from OS cleanup.
        let program = modules::resolve(program, Path::new("unwind.sloppy")).unwrap();
        let mut code = check::rust_library(&program).unwrap();
        code.push_str(
            r#"
fn main() {
    use std::os::fd::AsRawFd;
    let path = std::env::current_exe().unwrap();
    let free = || std::fs::File::open(&path).unwrap().as_raw_fd();
    let first = free();
    for early in [true, false] {
        let err = std::panic::catch_unwind(|| f_run(from_os(path.clone().into_os_string()), early));
        assert!(err.is_err());
        assert_eq!(free(), first);
    }
}
"#,
        );
        native_rust(
            &Translation {
                code,
                cases: vec![],
                adapters: program.adapters,
            },
            false,
            &binary,
            &scratch,
        )
        .unwrap();
        let out = Command::new(binary).output().unwrap();
        assert!(out.status.success(), "{out:?}");
    }

    #[test]
    fn emits_only_concrete_specializations_once() {
        let mut program = parser::Unit::default();
        parser::read(
            &mut program,
            "specialize.sloppy",
            r#"
struct Box<T> { value: T }
fn wrap<T>(x: T) -> Box<T> { return new Box<T> { value: x }; }
fn unused<T>(x: T) -> T { return x; }
fn one(x: str) -> str { return wrap<str>(wrap<str>(x).value).value; }
fn two(x: bytes) -> bytes { return wrap<bytes>(x).value; }
fn three(x: [byte]) -> [uint8] { return wrap<[uint8]>(x).value; }
fn main()->uint8 {assert(one("x")=="x");assert(two("x")==three("x"));return 0;}
"#,
            false,
        )
        .unwrap();
        let program = modules::resolve(program, Path::new("specialize.sloppy")).unwrap();
        let code = check::rust_library(&program).unwrap();
        let llvm = check::local(&program, Backend::Llvm, false, None)
            .unwrap()
            .0
            .code;
        assert!(!llvm.contains("sl.fn.unused"));
        // str and bytes share storage but have distinct Sloppy identities.
        for ty in ["str", "[uint8]"] {
            let record = format!("%\"sl.Box<{ty}>\"");
            let function = format!("define internal {record} @\"sl.fn.wrap<{ty}>\"(");
            assert_eq!(llvm.matches(&function).count(), 1);
            assert_eq!(llvm.matches(&format!("{record} = type")).count(), 1);
            let function = crate::frontend::rust_id("f", &format!("wrap<{ty}>"));
            let record = crate::frontend::rust_id("s", &format!("Box<{ty}>"));
            assert_eq!(code.matches(&format!("fn {function}(")).count(), 1);
            assert_eq!(code.matches(&format!("struct {record} ")).count(), 1);
        }
        assert_eq!(code.matches("fn fG").count(), 2);
        assert_eq!(code.matches("struct sG").count(), 2);
    }

    #[test]
    fn emitted_integer_storage_widths() {
        for (name, rust) in [
            ("int8", "i8"),
            ("int16", "i16"),
            ("int32", "i32"),
            ("int64", "i64"),
            ("int128", "i128"),
            ("uint8", "u8"),
            ("uint16", "u16"),
            ("uint32", "u32"),
            ("uint64", "u64"),
            ("uint128", "u128"),
            ("byte", "u8"),
        ] {
            let (lo, hi) = crate::frontend::integer_bounds(name);
            let src = format!(
                "type Field = value: {name} satisfies value >= {lo} && value <= {hi};
                 struct Pair {{ field: Field }}
                 fn limits() -> [{name}] {{ return [{lo}, {hi}]; }}
                 fn identity(n: {name}) -> {name} {{ return n; }}
                 fn main()->uint8 {{assert(identity(0)==0);assert(len(limits())==2);return 0;}}"
            );
            let mut program = parser::Unit::default();
            parser::read(&mut program, "storage.sloppy", &src, false).unwrap();
            let program = modules::resolve(program, Path::new("storage.sloppy")).unwrap();
            let llvm = check::local(&program, Backend::Llvm, false, None)
                .unwrap()
                .0
                .code;
            let width = format!("i{}", &rust[1..]);
            assert!(llvm.contains(&format!("%\"sl.Pair\" = type {{ {width} }}")));
            assert!(llvm.contains(&format!(
                "define internal {width} @\"sl.fn.identity\"({width} %arg0)"
            )));
            assert!(llvm.contains("define internal %seq @\"sl.fn.limits\"()"));
            let code = check::rust_library(&program).unwrap();
            assert!(code.contains(&format!("m_field: {rust},")));
            assert!(code.contains(&format!("fn f_identity(v_n: {rust},) -> {rust}")));
            let list = if rust == "u8" {
                "Str".into()
            } else {
                format!("Rc<Vec<{rust}>>")
            };
            assert!(code.contains(&format!("fn f_limits() -> {list}")));
        }
    }

    #[test]
    fn native_search() {
        let scratch = Scratch::new().unwrap();
        let tool = scratch.0.join("srg");
        let options = Options {
            uncached: true,
            ..Options::default()
        };
        let (unit, _) = options
            .translation(Path::new("examples/srg.sloppy"), false)
            .unwrap()
            .unwrap();
        options.native(&unit, false, &tool, &scratch).unwrap();

        let root = scratch.0.join("tree");
        fs::create_dir_all(root.join("src/nested")).unwrap();
        fs::write(root.join("src/a.txt"), b"first\nNeedle 42\nneedle.\n").unwrap();
        fs::write(root.join("src/nested/b.txt"), b"needle 7").unwrap();
        fs::write(root.join("src/nested/binary"), b"needle\0").unwrap();
        fs::write(root.join("src/.hidden"), b"needle\n").unwrap();
        fs::write(root.join("src/.gitignore"), b"*.log\n").unwrap();
        fs::write(root.join("src/drop.log"), b"needle\n").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("..", root.join("src/nested/loop")).unwrap();

        let run = |args: &[&str], status, stdout: &str| {
            let output = Command::new(&tool)
                .current_dir(&root)
                .args(args)
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(status), "{args:?}: {output:?}");
            assert_eq!(output.stdout, stdout.as_bytes(), "{args:?}: {output:?}");
            assert_eq!(
                !output.stderr.is_empty(),
                status == 2,
                "{args:?}: {output:?}"
            );
        };
        run(
            &["-ni", r"^needle\s+\d+$"],
            0,
            "src/a.txt:2:Needle 42\nsrc/nested/b.txt:1:needle 7\n",
        );
        run(&["-F", "needle.", "src/a.txt"], 0, "needle.\n");
        run(
            &["-ic", "needle", "src"],
            0,
            "src/a.txt:2\nsrc/nested/b.txt:1\n",
        );
        run(
            &["--hidden", "--no-ignore", "-l", "needle", "src"],
            0,
            "src/.hidden\nsrc/a.txt\nsrc/drop.log\nsrc/nested/b.txt\n",
        );
        run(&["absent", "src"], 1, "");
        run(&["[", "src"], 2, "");
        run(
            &["needle", "missing", "src/nested/b.txt"],
            2,
            "src/nested/b.txt:needle 7\n",
        );
        let mut child = Command::new(&tool)
            .current_dir(&root)
            .args(["-n", "^hit"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"skip\r\nhit\r\nhit2")
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, b"2:hit\n3:hit2\n");
    }
}
