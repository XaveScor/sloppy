use super::Project;
use std::fs;
use std::process::Command;

const RECURSIVE: &str = r#"
async fn unused()->uint8 { return 9; }
fn fib(n:uint8)->uint8 {
    if n<2 {return n;}
    return fib(n-1)+fib(n-2);
}
fn main()->uint64 {
    var value=uint64(0);
    for i in uint8(252)..=255 {
        if i==253 {continue;}
        value+=1;
    }
    while value<10 {value+=2; if value==9 {break;}}
    return value+uint64(fib(8));
}
"#;

#[test]
fn standalone_module_round_trips_through_clang() {
    let p = Project::new();
    p.put("app.sloppy", RECURSIVE);
    let printed = p.cmd(&["build", "app.sloppy", "--emit-llvm", "-o", "-"]);
    assert!(printed.status.success(), "{printed:?}");
    let ir = std::str::from_utf8(&printed.stdout).unwrap();
    assert!(ir.contains("define i32 @main(i32 %argc, ptr %argv)"));
    assert!(ir.contains("define internal i8 @\"sl.fn.fib\"(i8 %arg0)"));
    assert!(ir.contains("call {i8,i1} @llvm.uadd.with.overflow.i8"));
    assert!(!ir.contains("sl.fn.unused"));
    assert!(!ir.contains("@llvm.coro."));
    let build = p.cmd(&["build", "--emit-llvm", "app.sloppy"]);
    assert!(build.status.success(), "{build:?}");
    assert_eq!(fs::read(p.0.join("app.ll")).unwrap(), printed.stdout);
    let clang = Command::new("clang")
        .current_dir(&p.0)
        .args(["-Wno-override-module", "app.ll", "-o", "app"])
        .output()
        .unwrap();
    assert!(clang.status.success(), "{clang:?}");
    let out = Command::new(p.0.join("app")).output().unwrap();
    assert_eq!(out.status.code(), Some(30), "{out:?}");
}

#[cfg(unix)]
#[test]
fn native_build_and_run_use_clang_without_rustc() {
    use std::os::unix::fs::PermissionsExt;
    let p = Project::new();
    p.put("app.sloppy", include_str!("../../examples/bytes.sloppy"));
    p.put("rustc", "#!/bin/sh\ntouch invoked-rustc\nexit 88\n");
    fs::set_permissions(p.0.join("rustc"), fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let path =
        std::env::join_paths(std::iter::once(p.0.clone()).chain(std::env::split_paths(&path)))
            .unwrap();
    let compile = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_sloppy"))
            .current_dir(&p.0)
            .env("PATH", &path)
            .args(args)
            .output()
            .unwrap()
    };
    let built = compile(&["build", "app.sloppy", "-o", "hello"]);
    assert!(built.status.success(), "{built:?}");
    let out = Command::new(p.0.join("hello")).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, b"Hello, world!\n");
    let run = compile(&["run", "app.sloppy", "--", "Ada Lovelace", "мир"]);
    assert!(run.status.success(), "{run:?}");
    assert_eq!(run.stdout, "Hello, Ada!\nHello, мир!\n".as_bytes());
    p.put(
        "sleep.sloppy",
        "import std.time; async fn main()->uint8 {await time.sleep(1);return 19;}",
    );
    let waited = compile(&["run", "sleep.sloppy", "--backend=llvm"]);
    assert_eq!(waited.status.code(), Some(19), "{waited:?}");
    p.put(
        "sleep.test.sloppy",
        "async test works {await time.sleep(0);}",
    );
    let tests = compile(&["test", "sleep.sloppy", "--cache-stats"]);
    assert!(tests.status.success(), "{tests:?}");
    assert!(String::from_utf8_lossy(&tests.stdout).contains("1 passed"));
    assert!(!p.0.join("invoked-rustc").exists());
}

#[test]
fn frontend_and_backend_errors_do_not_emit_a_module() {
    let p = Project::new();
    for (source, message) in [
        (
            "fn bad()->uint8{return true;} fn main()->uint8{return 0;}",
            "E0100",
        ),
        ("fn f()->uint8{return 0;}", "expected fn main"),
        (
            "async fn count()->uint8{return 0;} async fn main()->uint8{return count();}",
            "E0301",
        ),
        (
            "fn count()->uint8{return 0;} async fn main()->uint8{return await count();}",
            "E0301",
        ),
        (
            "async fn task(b:Buffer)->void{release(move b);} async fn main()->uint8{let b=buffer(0);await task(move b);release(move b);return 0;}",
            "E0701",
        ),
    ] {
        p.put("app.sloppy", source);
        let result = p.cmd(&["build", "app.sloppy", "--emit-llvm"]);
        assert_eq!(result.status.code(), Some(2), "{result:?}");
        assert!(
            String::from_utf8_lossy(&result.stderr).contains(message),
            "{result:?}"
        );
        assert!(!p.0.join("app.ll").exists());
    }
    p.put("app.sloppy", RECURSIVE);
    for flags in [
        &["--backend=invalid"][..],
        &["--backend", "rust"],
        &["--backend=rust", "--emit-llvm"],
        &["--backend", "llvm", "--backend=rust"],
        &["--emit-llvm", "-o", "app.sloppy"],
    ] {
        let mut args = vec!["build", "app.sloppy"];
        args.extend_from_slice(flags);
        let result = p.cmd(&args);
        assert_eq!(result.status.code(), Some(2), "{result:?}");
    }
    assert_eq!(
        fs::read_to_string(p.0.join("app.sloppy")).unwrap(),
        RECURSIVE
    );
}

#[test]
fn llvm_executes_example_and_library_suites() {
    for suite in [
        "examples",
        "std",
        "tests/results",
        "tests/check/asynchronous.sloppy",
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_sloppy"))
            .args(["test", suite, "--backend", "llvm", "--no-cache"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{suite} {out:?}");
        assert!(String::from_utf8_lossy(&out.stdout).contains(" ... ok"));
    }
}

#[test]
fn test_runner_reports_panics_and_uncaught_results() {
    let p = Project::new();
    p.put(
        "unit.sloppy",
        "module unit; import std.time; struct Bad{} async fn pause()->void{await time.sleep(0);}",
    );
    for (body, error) in [
        ("test broken {assert(false);}", "assertion failed"),
        (
            "async test broken {await pause();assert(false);}",
            "assertion failed",
        ),
        (
            "async test broken -> Result<void,Bad> {await pause();return err(new Bad{});}",
            "uncaught Bad in test broken",
        ),
        (
            "test broken -> Result<void,Bad> {return err(new Bad{});}",
            "uncaught Bad in test broken",
        ),
    ] {
        p.put("unit.test.sloppy", body);
        let run = p.cmd(&["test", "unit.sloppy", "--backend=llvm"]);
        assert_eq!(run.status.code(), Some(1), "{run:?}");
        assert!(
            String::from_utf8_lossy(&run.stderr).contains(error),
            "{run:?}"
        );
        if error.starts_with("uncaught") {
            assert!(
                String::from_utf8_lossy(&run.stdout).contains(error),
                "{run:?}"
            );
        }
    }
}

#[test]
fn errors_drop_moved_owners_but_preserve_the_callers_other_handles() {
    let p = Project::new();
    p.put(
        "app.sloppy",
        r#"
import std.io;
struct Failed {}
resource Ticket cleanup finish { id:int32 }
fn log(n:int32)->void {
    try io.print(bytes(text(n))) match {(e:io.WriteError)=>{panic(e.message);}};
}
fn finish(t:borrow Ticket)->void {log(t.id);}
fn fail()->Result<void,Failed> {return err(new Failed{});}
fn pass(t:Ticket)->Result<void,Failed> {
    let x=new Ticket{id:3};
    try fail();
    release(move t);
    release(move x);
}
fn main()->uint8 {
    let a=new Ticket{id:1};
    let b=new Ticket{id:2};
    let c=new Ticket{id:4};
    if len(args())>0 {panic("stop");}
    try pass(move b) match {(_:Failed)=>{log(5);}};
    release(move a);
    release(move c);
    return 0;
}
"#,
    );
    let build = p.cmd(&[
        "build",
        "app.sloppy",
        "--backend",
        "llvm",
        "--no-cache",
        "-o",
        "app",
    ]);
    assert!(build.status.success(), "{build:?}");
    let exe = p.0.join("app");
    let normal = Command::new(&exe).output().unwrap();
    assert!(normal.status.success(), "{normal:?}");
    assert_eq!(normal.stdout, b"32514");
    let panic = Command::new(&exe).arg("panic").output().unwrap();
    assert_eq!(panic.status.code(), Some(101), "{panic:?}");
    assert_eq!(panic.stdout, b"421");
    assert!(String::from_utf8_lossy(&panic.stderr).contains("stop"));
}

#[test]
fn llvm_compiles_its_own_emitter_and_runs_its_tests() {
    let project = super::compiler_project();
    let run = project.cmd(&["test", "llvm.sloppy", "--backend", "llvm"]);
    assert!(run.status.success(), "{run:?}");
    assert!(String::from_utf8_lossy(&run.stdout)
        .contains("checked_function_is_an_independent_input ... ok"));
}

#[test]
fn emitted_coroutines_resume_deep_recursion_without_native_stack_growth() {
    let p = Project::new();
    p.put(
        "app.sloppy",
        r#"
async fn count(n:uint64)->uint64 {
    if n==0 {return 0;}
    return 1+await count(n-1);
}
async fn main()->uint8 {
    assert(await count(100000)==100000);
    return 37;
}
"#,
    );
    let out = p.cmd(&["build", "app.sloppy", "--emit-llvm"]);
    assert!(out.status.success(), "{out:?}");
    let module = fs::read_to_string(p.0.join("app.ll")).unwrap();
    for op in [
        "presplitcoroutine",
        "call i8 @llvm.coro.suspend",
        "call void @llvm.coro.resume",
        "call ptr @llvm.coro.free",
    ] {
        assert!(module.contains(op), "missing {op}");
    }
    // No optimizer or tail call elimination is required to bound the stack.
    let clang = Command::new("clang")
        .current_dir(&p.0)
        .args(["-O0", "-Wno-override-module", "app.ll", "-o", "app"])
        .output()
        .unwrap();
    assert!(clang.status.success(), "{clang:?}");
    let run = Command::new(p.0.join("app")).output().unwrap();
    assert_eq!(run.status.code(), Some(37), "{run:?}");
}

fn emit(source: &str) -> String {
    let p = Project::new();
    p.put("app.sloppy", source);
    let result = p.cmd(&[
        "build",
        "app.sloppy",
        "--no-cache",
        "--emit-llvm",
        "-o",
        "-",
    ]);
    assert!(result.status.success(), "{result:?}");
    String::from_utf8(result.stdout).unwrap()
}

#[test]
fn emits_only_concrete_specializations_once() {
    let llvm = emit(
        r#"
struct Box<T> { value: T }
fn wrap<T>(x: T) -> Box<T> { return new Box<T> { value: x }; }
fn unused<T>(x: T) -> T { return x; }
fn one(x: str) -> str { return wrap<str>(wrap<str>(x).value).value; }
fn two(x: bytes) -> bytes { return wrap<bytes>(x).value; }
fn three(x: [byte]) -> [uint8] { return wrap<[uint8]>(x).value; }
fn main()->uint8 {assert(one("x")=="x");assert(two("x")==three("x"));return 0;}
"#,
    );
    assert!(!llvm.contains("sl.fn.unused"));
    // str and bytes share storage but have distinct Sloppy identities.
    for ty in ["str", "[uint8]"] {
        let record = format!("%\"sl.Box<{ty}>\"");
        let function = format!("define internal {record} @\"sl.fn.wrap<{ty}>\"(");
        assert_eq!(llvm.matches(&function).count(), 1);
        assert_eq!(llvm.matches(&format!("{record} = type")).count(), 1);
    }
}

#[test]
fn emitted_integer_storage_widths() {
    for width in [8, 16, 32, 64, 128] {
        for prefix in ["int", "uint"] {
            let name = format!("{prefix}{width}");
            let llvm = emit(&format!(
                "struct Pair {{ field: {name} }}
                 fn identity(n: {name}) -> {name} {{ return n; }}
                 fn main()->uint8 {{assert(identity(0)==0);return 0;}}"
            ));
            assert!(llvm.contains(&format!(
                "define internal i{width} @\"sl.fn.identity\"(i{width} "
            )));
        }
    }
}

#[test]
fn unwinding_releases_files_before_the_process_exits() {
    let p = Project::new();
    let module = emit(
        r#"import std.fs;
fn crash(f: fs.File) -> void {panic("stop");}
fn run(early: bool) -> Result<void,fs.FileError> {
    let file = try fs.open_read("app.ll");
    if early {panic("stop");}
    crash(move file);
}
fn main()->uint8 {
    try run(len(args())>0) match {(_:fs.FileError)=>return 1,};
    return 0;
}"#,
    );
    // Observe the close performed by Sloppy before the OS reclaims descriptors.
    p.put("app.ll", &module);
    p.put(
        "probe.c",
        r#"#define sl_close close_file
#include "fs.unix.c"
#undef sl_close
int32_t sl_close(int32_t fd) {
    if (close_file(fd) == 0) write(1, "closed", 6);
    return 0;
}
"#,
    );
    let binary = p.0.join("app");
    let clang = Command::new("clang")
        .args(["-Wno-override-module", "-Istd", "std/errno.unix.c"])
        .arg(p.0.join("app.ll"))
        .arg(p.0.join("probe.c"))
        .arg("-o")
        .arg(&binary)
        .output()
        .unwrap();
    assert!(clang.status.success(), "{clang:?}");
    for args in [&[][..], &["early"][..]] {
        let run = Command::new(&binary)
            .current_dir(&p.0)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(run.status.code(), Some(101), "{run:?}");
        assert_eq!(run.stdout, b"closed");
    }
}
