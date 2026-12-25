use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Project(PathBuf);
impl Project {
    fn new() -> Self {
        static ID: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "sloppy-cli-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
    fn put(&self, name: &str, source: &str) {
        fs::write(self.0.join(name), source).unwrap();
    }
    fn cmd(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_sloppy"))
            .current_dir(&self.0)
            .args(args)
            .output()
            .unwrap()
    }
}
impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn version_matches_the_package() {
    let project = Project::new();
    let out = project.cmd(&["--version"]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        out.stdout,
        concat!("sloppy ", env!("CARGO_PKG_VERSION"), "\n").as_bytes()
    );
    assert!(out.stderr.is_empty());
    assert_eq!(project.cmd(&["--version", "extra"]).status.code(), Some(2));
}

#[test]
fn type_system_and_validation() {
    let cache = Project::new();
    let status = Command::new(env!("CARGO_BIN_EXE_sloppy"))
        .env("SLOPPY_CACHE_DIR", &cache.0)
        .args(["test", "tests/check"])
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn compiler_reproduces_its_bootstrapped_codec_without_toolchain() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let out = PathBuf::from(env!("OUT_DIR"));
    let project = compiler_project();
    fs::copy(
        "tools/cache_schema.sloppy",
        project.0.join("cache_schema.sloppy"),
    )
    .unwrap();
    let ir = project.0.join("schema.ll");
    let generate = Command::new(env!("CARGO_BIN_EXE_sloppy"))
        .current_dir(&project.0)
        .env("SLOPPY_STD", root.join("std"))
        .env("PATH", &project.0)
        .args([
            "build",
            "cache_schema.sloppy",
            "--no-cache",
            "--emit-llvm",
            "-o",
        ])
        .arg(&ir)
        .output()
        .unwrap();
    assert!(generate.status.success(), "{generate:?}");
    let schema = project.0.join("schema");
    assert!(Command::new("clang")
        .args(["-Wno-override-module", "-O0"])
        .arg(ir)
        .args(["std/io.unix.c", "std/errno.unix.c", "std/fs.unix.c", "-o"])
        .arg(&schema)
        .status()
        .unwrap()
        .success());
    let result = Command::new(schema).output().unwrap();
    assert!(result.status.success(), "{result:?}");
    assert!(result.stdout == fs::read(out.join("codec.sloppy")).unwrap());
}

mod grammar;

#[cfg(unix)]
#[path = "cli/automatic.rs"]
mod automatic;

#[cfg(unix)]
#[path = "cli/daemon.rs"]
mod daemon;

#[cfg(unix)]
#[path = "cli/io.rs"]
mod io;

#[path = "cli/library.rs"]
mod library;

#[path = "cli/llvm.rs"]
mod llvm;

#[path = "cli/session.rs"]
mod session;

#[test]
fn changing_ebnf_changes_the_frontend_without_editing_parser_code() {
    let project = Project::new();
    fs::create_dir(project.0.join("spec")).unwrap();
    for file in ["lexical.ebnf", "grammar.ebnf"] {
        let source = fs::read_to_string(PathBuf::from("spec").join(file)).unwrap();
        project.put(&format!("spec/{file}"), &source.replace("'||'", "'??'"));
    }
    for file in ["ast", "token", "lexer", "syntax", "actions", "parser"] {
        let path = format!("{file}.sloppy");
        fs::copy(PathBuf::from("compiler").join(&path), project.0.join(path)).unwrap();
    }
    let generator = PathBuf::from(env!("OUT_DIR")).join("ebnf");
    let status = Command::new(generator)
        .arg(project.0.join("spec/lexical.ebnf"))
        .arg(project.0.join("spec/grammar.ebnf"))
        .arg("-o")
        .arg(&project.0)
        .args(["--runtime", "libs/ebnf-generator/runtime"])
        .status()
        .unwrap();
    assert!(status.success());
    project.put("parser.test.sloppy", r#"
test changed_operator -> Result<void, ParseError> {
    let parsed: Parsed = try parse(source:"fn f()->T{return a ?? b && c;}", tests:false, has_module:false, formatting:false);
    assert(len(parsed.file.functions)==1);
    let body:[ast.Stmt]=parsed.file.functions[0].body;
    assert(len(body)==1);
    let stmt:ast.Return=body[0].kind else {panic("return");}
    let value:ast.Expr=stmt.value else {panic("value");}
    let outer:ast.Binary=value.kind else {panic("binary");}
    let inner:ast.Binary=outer.right.kind else {panic("precedence");}
    assert(outer.op=="??" && inner.op=="&&");
    let old:Parsed=try parse(source:"fn f()->T{return a || b;}", tests:false, has_module:false, formatting:false) match {
        (failure:ParseError)=>{assert(failure.code=="E0001");return;},
    };
    panic(text(len(old.file.functions)));
}
"#);
    let result = Command::new(env!("CARGO_BIN_EXE_sloppy"))
        .current_dir(&project.0)
        .args(["test", "parser.sloppy"])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
}

#[test]
fn independent_ebnf_generator() {
    let status = Command::new(env!("CARGO_BIN_EXE_sloppy"))
        .current_dir("libs/ebnf-generator")
        .env(
            "SLOPPY_STD",
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("std"),
        )
        .args(["test", "generator.sloppy"])
        .status()
        .unwrap();
    assert!(status.success());
}

fn compiler_project() -> Project {
    let project = Project::new();
    for file in fs::read_dir("compiler").unwrap() {
        let file = file.unwrap();
        fs::copy(file.path(), project.0.join(file.file_name())).unwrap();
    }
    for module in [
        "dfa.sloppy",
        "peg.sloppy",
        "generated.sloppy",
        "codec.sloppy",
    ] {
        fs::copy(
            PathBuf::from(env!("OUT_DIR")).join(module),
            project.0.join(module),
        )
        .unwrap();
    }
    project
}

#[test]
fn bootstrap_frontend_suites() {
    let project = compiler_project();
    let status = Command::new(env!("CARGO_BIN_EXE_sloppy"))
        .arg("test")
        .arg(&project.0)
        .status()
        .unwrap();
    assert!(status.success());
}

#[path = "cli/results.rs"]
mod results;

#[test]
fn native_search() {
    use std::{io::Write, process::Stdio};
    let scratch = Project::new();
    let tool = scratch.0.join("srg");
    assert!(Command::new(env!("CARGO_BIN_EXE_sloppy"))
        .args(["build", "examples/srg.sloppy", "--no-cache", "-o"])
        .arg(&tool)
        .status()
        .unwrap()
        .success());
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
