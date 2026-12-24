mod ast;
mod compiler;
#[cfg(all(unix, not(sloppy_bootstrap)))]
mod daemon;
mod ffi;
mod frontend;
mod modules;

use ast::Result;
use compiler::{Request, Session};
use frontend::compile::Backend;
use frontend::{
    cache::{Cache, TestPlan},
    compile as check, diagnostic, parser,
};
use std::env;
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use frontend::cli::{run as cli, source_pair};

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

fn discover(dir: &Path, suites: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let name = entry.file_name();
        if kind.is_dir() && frontend::cli::discover(&name, true) {
            discover(&entry.path(), suites)?;
        } else if kind.is_file() && frontend::cli::discover(&name, false) {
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
        frontend::cli::native(self.backend(), unit, tests, output, scratch)
    }

    fn analyze(&self, path: &Path, request: Request<'_>, _json: bool) -> Result<Option<String>> {
        #[cfg(all(unix, not(sloppy_bootstrap)))]
        match self.request(path, request, _json)? {
            Reply::Diagnostic => return Ok(None),
            Reply::Data(data) => return Ok(Some(data)),
            Reply::Local => (),
        }
        let (src, _) = source_pair(path)?;
        let cache = if self.uncached {
            None
        } else {
            Cache::open(&src, self.stats)
        };
        if self.stats && cache.is_none() {
            eprintln!("cache: disabled");
        }
        Session::new(path, cache)?.request(request).map(Some)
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
        frontend::cli::native(
            Backend::Rust,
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
