mod ast;
mod check;
mod facts;
mod ffi;
mod frontend;
mod integer;
mod modules;
mod types;

use ast::Result;
use frontend::{cache::Cache, diagnostic, effects, inspect, parser};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const HELP: &str = "Usage:
  sloppy --version
  sloppy check FILE.sloppy [--json] [--no-cache] [--cache-stats]
  sloppy inspect FILE.sloppy
  sloppy type FILE.sloppy SYMBOL [--locals] [--json]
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

fn load(
    program: &mut parser::Unit,
    path: &Path,
    tests: bool,
    cache: Option<&mut Cache>,
) -> Result<()> {
    let source = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    parser::read_with_cache(program, &path.to_string_lossy(), &source, tests, cache)
}

fn program(path: &Path, tests: bool, mut cache: Option<&mut Cache>) -> Result<parser::Resolved> {
    let (src, suite) = source_pair(path)?;
    let mut program = parser::Unit::default();
    load(&mut program, &src, false, cache.as_deref_mut())?;
    if tests {
        // Resolve the unmodified unit separately so tests can't hide errors in the source.
        let resolved = modules::resolve_with_cache(program.clone(), &src, cache.as_deref_mut())?;
        check::validate(&resolved, cache.as_deref_mut(), false)?;
        modules::check_suite(&src, &suite)?;
        load(&mut program, &suite, true, cache.as_deref_mut())?;
        if !program.has_tests {
            return Err(format!("{}: no test declarations", suite.display()).into());
        }
    }
    modules::resolve_with_cache(program, &src, cache)
}

struct Translation {
    code: String,
    adapters: Vec<PathBuf>,
}

fn translate(path: &Path) -> Result<Translation> {
    let program = program(path, false, None)?;
    Ok(Translation {
        code: check::compile(&program, true)?,
        adapters: program.adapters,
    })
}

fn native(unit: &Translation, tests: bool, output: &Path, scratch: &Scratch) -> Result<()> {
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

fn test(path: &Path, use_cache: bool, stats: bool) -> Result<u8> {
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
        let cache = if use_cache {
            Cache::for_tests(&suite)
        } else {
            None
        };
        let program = program(&suite, true, None)?;
        let (code, plan) = check::compile_tests(&program, cache.as_ref())?;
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
        let unit = Translation {
            code,
            adapters: program.adapters,
        };
        let scratch = Scratch::new()?;
        let output = scratch.0.join("tests");
        native(&unit, true, &output, &scratch)?;
        // A suite can run this exact compiler and create fixtures outside the source tree.
        let fixtures = scratch.0.join("fixtures");
        fs::create_dir(&fixtures).map_err(|e| format!("{}: {e}", fixtures.display()))?;
        let status = Command::new(output)
            .env("SLOPPY_EXE", env::current_exe().map_err(|e| e.to_string())?)
            .env("SLOPPY_TEST_DIR", fixtures)
            .arg("--test-threads=1")
            .status()
            .map_err(|e| e.to_string())?;
        failed |= !status.success();
        if let Some(tests) = plan {
            tests.publish(&scratch.0);
        }
    }
    Ok(u8::from(failed))
}

fn cli() -> Result<u8> {
    let mut args = env::args_os().skip(1);
    let cmd = args.next().ok_or(HELP)?;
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
    if cmd == "test" {
        let mut path = None;
        let mut use_cache = true;
        let mut stats = false;
        for arg in args {
            match arg.to_str() {
                Some("--no-cache") if use_cache => use_cache = false,
                Some("--cache-stats") if !stats => stats = true,
                Some(flag) if flag.starts_with('-') => return Err(HELP.into()),
                _ if path.is_none() => path = Some(PathBuf::from(arg)),
                _ => return Err(HELP.into()),
            }
        }
        return test(path.as_deref().unwrap_or(Path::new(".")), use_cache, stats);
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
    if cmd == "type" {
        let args: Vec<_> = args.collect();
        let json = args.iter().any(|s| s == "--json");
        let run = || -> Result<String> {
            let locals = args.iter().any(|s| s == "--locals");
            let mut positional = args
                .iter()
                .filter(|s| !s.as_encoded_bytes().starts_with(b"-"));
            let input = Path::new(positional.next().ok_or(HELP)?);
            let symbol = positional.next().and_then(|s| s.to_str()).ok_or(HELP)?;
            if args.len() != 2 + usize::from(json) + usize::from(locals) {
                return Err(HELP.into());
            }
            let (_, suite) = source_pair(input)?;
            check::type_query(&program(input, input == suite, None)?, symbol, locals, json)
        };
        return match run() {
            Ok(data) => {
                println!("{data}");
                Ok(0)
            }
            Err(e) if json => {
                println!("{}", e.json());
                Ok(2)
            }
            Err(e) => Err(e),
        };
    }
    if cmd == "check" || cmd == "fmt" || cmd == "inspect" {
        let args: Vec<_> = args.collect();
        let json = cmd == "check" && args.iter().any(|s| s == "--json");
        let verify = cmd == "fmt" && args.iter().any(|s| s == "--check");
        let uncached = cmd == "check" && args.iter().any(|s| s == "--no-cache");
        let stats = cmd == "check" && args.iter().any(|s| s == "--cache-stats");
        let run = || -> Result<()> {
            if args.len()
                != 1 + usize::from(json || verify) + usize::from(uncached) + usize::from(stats)
            {
                return Err(HELP.into());
            }
            let input = Path::new(
                args.iter()
                    .find(|a| {
                        *a != "--json"
                            && *a != "--check"
                            && *a != "--no-cache"
                            && *a != "--cache-stats"
                    })
                    .ok_or(HELP)?,
            );
            let (src, suite) = source_pair(input)?;
            let tests = input == suite;
            if cmd == "fmt" {
                let source =
                    fs::read_to_string(input).map_err(|e| format!("{}: {e}", input.display()))?;
                let formatted = parser::format(&input.to_string_lossy(), &source, tests)?;
                if formatted != source {
                    if verify {
                        return Err(format!("{} needs formatting", input.display()).into());
                    }
                    fs::write(input, formatted).map_err(|e| format!("{}: {e}", input.display()))?;
                }
            } else if cmd == "check" {
                let mut cache = if uncached {
                    None
                } else {
                    Cache::open(&src, stats)
                };
                if stats && cache.is_none() {
                    eprintln!("cache: disabled");
                }
                let run_check = |mut cache: Option<&mut Cache>| {
                    let program = program(input, tests, cache.as_deref_mut())?;
                    check::validate(&program, cache, tests)
                };
                let result = run_check(cache.as_mut());
                if cache.is_some_and(|c| c.invalid) {
                    run_check(None)?;
                } else {
                    result?;
                }
            } else {
                let program = program(input, tests, None)?;
                let (_, types) = check::checked(&program, false)?;
                println!("{}", inspect::json(&program.interface(), &types));
            }
            Ok(())
        };
        let result = run();
        if json {
            match result {
                Ok(()) => {
                    println!("[]");
                    return Ok(0);
                }
                Err(e) => {
                    println!("{}", e.json());
                    return Ok(2);
                }
            }
        }
        result?;
        return Ok(0);
    }
    let input = PathBuf::from(args.next().ok_or(HELP)?);
    let (src, _) = source_pair(&input)?;
    if input != src {
        return Err("use 'sloppy test' for .test.sloppy files".into());
    }
    let scratch = Scratch::new()?;
    if cmd == "build" {
        let output = match args.next() {
            None => input.with_extension(env::consts::EXE_EXTENSION),
            Some(flag) if flag == "-o" => PathBuf::from(args.next().ok_or(HELP)?),
            _ => return Err(HELP.into()),
        };
        if args.next().is_some() {
            return Err(HELP.into());
        }
        if output.extension().is_some_and(|s| s == "sloppy") {
            return Err("refusing to overwrite Sloppy source".into());
        }
        native(&translate(&input)?, false, &output, &scratch)?;
        return Ok(0);
    }
    if cmd == "run" {
        let output = scratch.0.join("program");
        if args.next().is_some_and(|s| s != "--") {
            return Err(HELP.into());
        }
        native(&translate(&input)?, false, &output, &scratch)?;
        let status = Command::new(output)
            .args(args)
            .status()
            .map_err(|e| e.to_string())?;
        return Ok(status.code().unwrap_or(1) as u8);
    }
    Err(HELP.into())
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
        assert_eq!(test(Path::new("examples"), false, false).unwrap(), 0);
        assert_eq!(test(Path::new("std"), false, false).unwrap(), 0);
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
        let mut code = check::compile(&program, false).unwrap();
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
        native(
            &Translation {
                code,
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

    // The public CLI does not expose the generated Rust representation.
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
"#,
            false,
        )
        .unwrap();
        let program = modules::resolve(program, Path::new("specialize.sloppy")).unwrap();
        let code = check::compile(&program, false).unwrap();
        // str and bytes share storage but have distinct Sloppy identities.
        for ty in ["str", "[uint8]"] {
            let function = crate::types::rust_id("f", &format!("wrap<{ty}>"));
            let record = crate::types::rust_id("s", &format!("Box<{ty}>"));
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
            let crate::integer::Interval { lo, hi } =
                crate::integer::IntKind::parse(name).unwrap().bounds();
            let src = format!(
                "type Field = value: {name} satisfies value >= {lo} && value <= {hi};
                 struct Pair {{ field: Field }}
                 fn limits() -> [{name}] {{ return [{lo}, {hi}]; }}
                 fn identity(n: {name}) -> {name} {{ return n; }}"
            );
            let mut program = parser::Unit::default();
            parser::read(&mut program, "storage.sloppy", &src, false).unwrap();
            let program = modules::resolve(program, Path::new("storage.sloppy")).unwrap();
            let code = check::compile(&program, false).unwrap();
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
        let code = translate(Path::new("examples/srg.sloppy")).unwrap();
        native(&code, false, &tool, &scratch).unwrap();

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
