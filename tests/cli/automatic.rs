//! These tests use the installed CLI shape, without a socket path or a separate server binary.
use super::{fs, Command, Output, Project};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::thread;
use std::time::{Duration, Instant};

struct Workspace {
    project: Project,
}

impl Workspace {
    fn new() -> Self {
        let p = Project::new();
        fs::create_dir(p.0.join(".astik")).unwrap();
        p.put("app.sloppy", "fn f()->bool{let x=true;return x;}");
        Self { project: p }
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_sloppy"));
        cmd.current_dir(&self.project.0)
            .env("SLOPPY_CACHE_DIR", self.project.0.join("disk"));
        cmd
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.command().args(args).output().unwrap();
        assert!(
            out.status.success() && out.stderr.is_empty(),
            "{args:?}: {out:?}"
        );
        String::from_utf8(out.stdout).unwrap()
    }

    fn status(&self) -> String {
        self.ok(&["daemon", "status"])
    }

    fn compare(&self, args: &[&str]) -> Output {
        let actual = self.command().args(args).output().unwrap();
        let fresh = self
            .command()
            .args(args)
            .arg("--no-cache")
            .output()
            .unwrap();
        assert_eq!(actual.status.code(), fresh.status.code(), "{args:?}");
        assert_eq!(actual.stdout, fresh.stdout, "{args:?}");
        assert_eq!(actual.stderr, fresh.stderr, "{args:?}");
        actual
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = self.command().args(["daemon", "stop"]).output();
    }
}

fn pid(status: &str) -> u32 {
    status
        .lines()
        .next()
        .unwrap()
        .strip_prefix("running pid ")
        .unwrap()
        .parse()
        .unwrap()
}

fn socket(status: &str) -> PathBuf {
    Path::new(
        status
            .lines()
            .find_map(|s| s.strip_prefix("socket "))
            .unwrap(),
    )
    .to_owned()
}

#[test]
fn check_type_and_inspect_start_and_share_the_project_automatically() {
    let w = Workspace::new();
    assert_eq!(w.status(), "stopped\n");
    assert_eq!(w.ok(&["check", "app.sloppy"]), "");
    let initial = w.status();
    let path = socket(&initial);
    assert_eq!(
        fs::metadata(path.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    w.compare(&["type", "app.sloppy", "f", "--locals", "--json"]);
    w.compare(&["inspect", "app.sloppy"]);
    assert!(w.status().contains("analyses 1, hits 2"));
    assert_eq!(pid(&w.ok(&["deamon", "start"])), pid(&initial));
    w.project.put("app.sloppy", "fn f()->bool{return 2;}");
    assert_eq!(
        w.compare(&["type", "app.sloppy", "f", "--json"])
            .status
            .code(),
        Some(2)
    );
    assert_eq!(w.compare(&["check", "app.sloppy"]).status.code(), Some(2));
    w.project.put("app.sloppy", "fn f()->uint8{return 2;}");
    assert!(w.ok(&["type", "app.sloppy", "f"]).contains("uint8"));
    assert_eq!(pid(&w.ok(&["deamon", "status"])), pid(&initial));
    assert!(!w.project.0.join("disk").exists());
    assert_eq!(w.ok(&["deamon", "stop"]), "");
    assert!(!path.exists());
    assert_eq!(w.status(), "stopped\n");
    assert_eq!(w.ok(&["daemon", "stop"]), "");
    w.compare(&["inspect", "app.sloppy"]);
    assert_ne!(pid(&w.status()), pid(&initial));
}

#[test]
fn simultaneous_cold_clients_see_one_analysis() {
    let w = Workspace::new();
    let mut children = vec![];
    for _ in 0..12 {
        children.push(
            w.command()
                .args(["check", "app.sloppy", "--json", "--cache-stats"])
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
    }
    for child in children {
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{out:?}");
        assert_eq!(out.stdout, b"[]\n");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("project: entries 1"),
            "{out:?}"
        );
    }
    assert!(w.status().contains("analyses 1, hits 11"));
}

#[test]
fn abrupt_exit_recovers_without_explicit_management() {
    let w = Workspace::new();
    w.compare(&["type", "app.sloppy", "f.x"]);
    let old = w.status();
    assert!(Command::new("kill")
        .args(["-KILL", &pid(&old).to_string()])
        .status()
        .unwrap()
        .success());
    let start = Instant::now();
    while w.status() != "stopped\n" {
        assert!(start.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(10));
    }
    assert!(socket(&old).exists());
    w.compare(&["check", "app.sloppy", "--json"]);
    let new = w.status();
    assert_ne!(pid(&old), pid(&new));
    assert_eq!(socket(&old), socket(&new));
    assert!(new.contains("analyses 1, hits 0"));
}

#[test]
fn status_does_not_extend_the_idle_timeout() {
    let w = Workspace::new();
    let initial = w.ok(&["daemon", "start", "--idle-timeout", "1"]);
    assert!(initial.contains("analyses 0, hits 0"));
    w.compare(&["check", "app.sloppy"]);
    let start = Instant::now();
    while w.status() != "stopped\n" {
        assert!(start.elapsed() < Duration::from_secs(6));
        thread::sleep(Duration::from_millis(80));
    }
    assert!(!socket(&initial).exists());
    w.compare(&["inspect", "app.sloppy"]);
    assert_ne!(pid(&initial), pid(&w.status()));
}

#[test]
fn subdirectories_share_a_server_but_projects_do_not() {
    let a = Workspace::new();
    let b = Workspace::new();
    fs::create_dir(a.project.0.join("nested")).unwrap();
    a.project
        .put("nested/other.sloppy", "fn f()->uint16{return 7;}");
    assert_eq!(a.ok(&["check", "nested/other.sloppy"]), "");
    let server = pid(&a.status());
    let nested = a
        .command()
        .current_dir(a.project.0.join("nested"))
        .args(["type", "other.sloppy", "f", "--cache-stats"])
        .output()
        .unwrap();
    assert!(nested.status.success());
    assert!(String::from_utf8_lossy(&nested.stderr).contains("analyses 1, hits 1"));
    let from_elsewhere = b
        .command()
        .arg("inspect")
        .arg(a.project.0.join("app.sloppy"))
        .output()
        .unwrap();
    assert!(from_elsewhere.status.success());
    assert!(a.status().contains("entries 2"));
    assert_eq!(b.status(), "stopped\n");
    b.compare(&["check", "app.sloppy"]);
    assert_ne!(pid(&b.status()), server);
    assert_eq!(pid(&a.status()), server);
}

#[test]
fn local_flags_and_explicit_socket_never_create_or_use_a_managed_session() {
    let w = Workspace::new();
    for command in ["check", "inspect"] {
        w.ok(&[command, "app.sloppy", "--no-cache"]);
    }
    assert!(!w.project.0.join("disk").exists());
    w.ok(&["type", "app.sloppy", "f.x", "--no-daemon"]);
    assert!(w.project.0.join("disk").is_dir());
    for args in [
        vec!["check", "app.sloppy", "--socket", "absent"],
        vec!["check", "app.sloppy", "--no-daemon", "--socket", "s"],
        vec!["check", "app.sloppy", "--no-daemon", "--no-daemon"],
        vec!["daemon", "start", "--idle-timeout", "0"],
        vec!["daemon", "status", "--socket", "s"],
        vec!["daemon", "nope"],
    ] {
        let out = w.command().args(args).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{out:?}");
    }
    assert_eq!(w.status(), "stopped\n");
    w.ok(&["daemon", "start"]);
    w.ok(&["check", "app.sloppy", "--no-daemon"]);
    w.ok(&["type", "app.sloppy", "f", "--no-cache"]);
    assert!(w.status().contains("analyses 0, hits 0"));
}

#[test]
fn standard_library_selection_is_part_of_the_server_identity() {
    let w = Workspace::new();
    fs::create_dir(w.project.0.join("src")).unwrap();
    w.project.put(
        "src/main.sloppy",
        "import std.item;fn f()->bool{let x=item.get();return x==1;}",
    );
    let mut pids = Vec::new();
    for (name, ty) in [("first", "uint8"), ("second", "uint16")] {
        fs::create_dir(w.project.0.join("src").join(name)).unwrap();
        w.project.put(
            &format!("src/{name}/item.sloppy"),
            &format!("module item;pub fn get()->{ty}{{return 1;}}"),
        );
        let cmd = |args: &[&str]| {
            w.command()
                .current_dir(w.project.0.join("src"))
                .env("SLOPPY_STD", name)
                .args(args)
                .output()
                .unwrap()
        };
        let result = cmd(&["type", "main.sloppy", "f.x"]);
        assert!(result.status.success(), "{result:?}");
        assert!(String::from_utf8_lossy(&result.stdout).contains(ty));
        pids.push(pid(
            &String::from_utf8(cmd(&["daemon", "status"]).stdout).unwrap()
        ));
    }
    assert_ne!(pids[0], pids[1]);
    assert_eq!(w.status(), "stopped\n");
    for name in ["first", "second"] {
        assert!(w
            .command()
            .env("SLOPPY_STD", format!("src/{name}"))
            .args(["daemon", "stop"])
            .status()
            .unwrap()
            .success());
    }
}

#[test]
fn unavailable_endpoint_falls_back_without_touching_other_files() {
    let w = Workspace::new();
    let status = w.ok(&["daemon", "start"]);
    let endpoint = socket(&status);
    // Replace the path while the server is still alive. Neither client nor
    // server may remove this file or open it as a socket.
    let replacement = endpoint.with_file_name("replacement");
    fs::write(&replacement, b"keep").unwrap();
    fs::rename(&replacement, &endpoint).unwrap();
    let out = w
        .command()
        .args(["check", "app.sloppy", "--cache-stats"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("checking locally"));
    w.project.put("app.sloppy", "fn f()->bool{return 0;}");
    assert_eq!(
        w.compare(&["check", "app.sloppy", "--json"]).status.code(),
        Some(2)
    );
    w.project.put("app.sloppy", "fn main()->uint8{return 0;}");
    w.project
        .put("app.test.sloppy", "test call {assert(true);}");
    w.ok(&["build", "app.sloppy"]);
    w.ok(&["run", "app.sloppy"]);
    assert!(w.ok(&["test"]).contains("1 passed"));
    assert_eq!(fs::read(&endpoint).unwrap(), b"keep");
    fs::remove_file(&endpoint).unwrap();
}

#[test]
fn build_and_run_share_analysis_and_only_recheck_a_changed_import() {
    let w = Workspace::new();
    let dependency = |n: &str| {
        w.project.put(
            "lib.sloppy",
            &format!("module lib;pub fn get()->uint8{{return {n};}}"),
        )
    };
    dependency("7");
    w.project.put(
        "app.sloppy",
        r#"import lib;
fn main()->uint8 {
    let value=lib.get();
    for arg in args() {if arg=="--no-daemon"{return value;}}
    return 3;
}"#,
    );
    w.ok(&["check", "app.sloppy"]);
    let before = w.status();
    w.ok(&["build", "app.sloppy", "-o", "my app"]);
    let status = Command::new(w.project.0.join("my app")).status().unwrap();
    assert_eq!(status.code(), Some(3));
    let run = || {
        w.command()
            .args(["run", "app.sloppy", "--cache-stats", "--", "--no-daemon"])
            .output()
            .unwrap()
    };
    let first = run();
    assert_eq!(first.status.code(), Some(7), "{first:?}");
    assert!(String::from_utf8_lossy(&first.stderr).contains("analyses 1, hits 2"));
    assert!(w
        .ok(&["type", "app.sloppy", "main.value"])
        .contains("uint8"));
    dependency("8");
    let second = run();
    assert_eq!(second.status.code(), Some(8), "{second:?}");
    let after = w.status();
    assert_eq!(pid(&before), pid(&after));
    assert!(
        after.contains("analyses 2, hits 3") && after.contains("checked 3/4 functions"),
        "{after}"
    );
    // An error cannot publish code or overwrite an existing output.
    dependency("true");
    let invalid = w
        .command()
        .args(["build", "app.sloppy", "-o", "my app"])
        .output()
        .unwrap();
    assert_eq!(invalid.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("lib.sloppy:"));
    assert_eq!(
        Command::new(w.project.0.join("my app"))
            .status()
            .unwrap()
            .code(),
        Some(3)
    );
    assert_eq!(w.compare(&["run", "app.sloppy"]).status.code(), Some(2));
    dependency("9");
    assert_eq!(run().status.code(), Some(9));
    assert!(!w.project.0.join("disk").exists());
}

#[test]
fn build_starts_the_daemon_and_runtime_sites_follow_the_requesting_directory() {
    let w = Workspace::new();
    fs::create_dir(w.project.0.join("sub")).unwrap();
    let path = "sub/a file.sloppy";
    let body = r#"async fn main()->uint8{panic("a file.sloppy:1:24");}"#;
    w.project.put(path, body);
    w.ok(&["build", path]);
    assert!(w.status().contains("analyses 1, hits 0"));
    w.ok(&["inspect", path]);
    let nested = w
        .command()
        .current_dir(w.project.0.join("sub"))
        .args(["run", "a file.sloppy"])
        .output()
        .unwrap();
    let error = String::from_utf8(nested.stderr).unwrap();
    assert!(
        !nested.status.success() && error.contains("a file.sloppy:1:") && !error.contains("sub/"),
        "{error}"
    );
    assert!(w.status().contains("analyses 1, hits 2"));
    w.project.put(path, &format!("\n\n{body}"));
    let changed = w.compare(&["run", path]);
    let error = String::from_utf8(changed.stderr).unwrap();
    assert!(
        error.contains("sub/a file.sloppy:3:") && error.contains("a file.sloppy:1:24"),
        "{error}"
    );
}

#[test]
fn a_suite_reuses_source_and_test_bodies_but_each_client_owns_test_results() {
    let w = Workspace::new();
    w.project.put("app.sloppy", "fn value()->uint8{return 1;}");
    w.project.put(
        "app.test.sloppy",
        "test one {assert(value()==1);} test one_more {assert(len(args())>0);}",
    );
    w.ok(&["check", "app.sloppy"]);
    w.ok(&["check", "app.test.sloppy"]);
    let stats = w.status();
    // Source alone, source validation before the suite, then the combined unit.
    assert!(stats.contains("checked 3/5 functions"), "{stats}");
    let first = w.ok(&["test", "app.sloppy"]);
    assert!(first.contains("2 passed"), "{first}");
    let next = w.ok(&["test", "app.test.sloppy"]);
    assert!(
        next.contains("test one ... cached") && next.contains("test test_one_more ... ok"),
        "{next}"
    );
    let fresh = w
        .command()
        .env("SLOPPY_CACHE_DIR", "")
        .arg("test")
        .output()
        .unwrap();
    assert!(
        fresh.status.success() && String::from_utf8_lossy(&fresh.stdout).contains("2 passed"),
        "{fresh:?}"
    );
    assert!(w.status().contains("analyses 2, hits 3"));
    let local = w.ok(&["test", "--no-daemon"]);
    assert!(local.contains("test one ... cached"));
    assert!(w.status().contains("analyses 2, hits 3"));
    w.project.put("app.sloppy", "fn value()->uint8{return 2;}");
    let broken = w
        .command()
        .args(["test", ".", "--cache-stats"])
        .output()
        .unwrap();
    assert_eq!(broken.status.code(), Some(1), "{broken:?}");
    assert!(String::from_utf8_lossy(&broken.stdout).contains("test test_one ... FAILED"));
    assert!(String::from_utf8_lossy(&broken.stderr).contains("running 2/2 tests"));
    w.project
        .put("app.test.sloppy", "test one {assert(value()==2);}");
    assert!(w.ok(&["test"]).contains("1 passed"));
    assert!(w.ok(&["test"]).contains("test one ... cached"));
}

#[test]
fn run_and_test_can_start_cold_and_reuse_another_entrys_specializations() {
    let w = Workspace::new();
    w.project
        .put("id.sloppy", "module id;pub fn copy<T>(x:T)->T{return x;}");
    w.project.put(
        "app.sloppy",
        "import id;fn main()->uint8{return id.copy<uint8>(0);}",
    );
    w.project.put(
        "b.sloppy",
        "import id;fn read()->uint8{return id.copy<uint8>(4);}",
    );
    w.project
        .put("b.test.sloppy", "test t {assert(read()==4);}");
    w.ok(&["run", "app.sloppy"]);
    assert!(w.status().contains("analyses 1, hits 0"));
    w.ok(&["test", "b.sloppy"]);
    let stats = w.status();
    assert!(
        stats.contains("analyses 2, hits 0") && stats.contains("shared 2 functions"),
        "{stats}"
    );
    w.ok(&["daemon", "stop"]);
    assert!(w.ok(&["test"]).contains("test t ... cached"));
    w.ok(&["check", "b.test.sloppy"]);
    assert!(w.status().contains("analyses 1, hits 1"));
}

#[test]
fn execution_flags_and_a_missing_main_do_not_change_check_semantics() {
    let w = Workspace::new();
    w.project
        .put("app.test.sloppy", "test valid {assert(f());}");
    for cmd in ["build", "run", "test"] {
        for flags in [
            &["--socket", "absent"][..],
            &["--socket", "s", "--no-daemon"],
            &["--no-cache", "--socket", "s"],
            &["--cache-stats", "--cache-stats"],
        ] {
            let out = w
                .command()
                .args([cmd, "app.sloppy"])
                .args(flags)
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(2), "{out:?}");
        }
    }
    assert!(w.ok(&["test", "--no-cache"]).contains("1 passed"));
    for cmd in ["build", "run"] {
        let out = w
            .command()
            .args([cmd, "app.sloppy", "--no-daemon"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2));
    }
    assert!(!w.project.0.join("disk").exists());
    assert_eq!(w.status(), "stopped\n");
    let missing = w.compare(&["build", "app.sloppy"]);
    assert_eq!(missing.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&missing.stderr).contains("expected fn main"));
    w.ok(&["check", "app.sloppy"]);
    assert!(w.status().contains("analyses 1, hits 1"));
}

#[test]
fn warm_translation_reselects_native_adapters_and_uses_the_callers_toolchain() {
    let w = Workspace::new();
    fs::create_dir(w.project.0.join("custom")).unwrap();
    w.project.put(
        "app.sloppy",
        "import std.sample;fn main()->uint8{return sample.read();}",
    );
    w.project.put(
        "custom/sample.sloppy",
        r#"module sample;
extern "C" fn sample_value()->uint8;
pub fn read()->uint8{return sample_value();}"#,
    );
    let run = |args: &[&str]| {
        w.command()
            .env("SLOPPY_STD", "custom")
            .args(args)
            .output()
            .unwrap()
    };
    w.project.put(
        "custom/sample.c",
        "unsigned char sample_value(void){return 3;}",
    );
    assert!(run(&["check", "app.sloppy"]).status.success());
    // A higher-priority adapter appeared after analysis.
    w.project.put(
        "custom/sample.unix.c",
        "unsigned char sample_value(void){return 4;}",
    );
    let selected = run(&["run", "app.sloppy"]);
    assert_eq!(selected.status.code(), Some(4), "{selected:?}");
    w.project.put(
        "custom/sample.unix.c",
        "unsigned char sample_value(void){return 5;}",
    );
    let rebuilt = run(&["run", "app.sloppy", "--cache-stats"]);
    assert_eq!(rebuilt.status.code(), Some(5), "{rebuilt:?}");
    assert!(String::from_utf8_lossy(&rebuilt.stderr).contains("analyses 2, hits 1"));
    let missing = w
        .command()
        .env("SLOPPY_STD", "custom")
        .env("PATH", "")
        .args(["build", "app.sloppy"])
        .output()
        .unwrap();
    assert_eq!(missing.status.code(), Some(2), "{missing:?}");
    assert!(String::from_utf8_lossy(&missing.stderr).contains("cannot start clang"));
    assert!(run(&["daemon", "stop"]).status.success());
}
