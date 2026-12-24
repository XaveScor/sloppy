use super::{fs, Command, Output, Project};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

const SLOPPY: &str = env!("CARGO_BIN_EXE_sloppy");
const TIMEOUT: Duration = Duration::from_secs(10);

struct Server<'a> {
    project: &'a Project,
    child: Child,
}

impl Drop for Server<'_> {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start<'a>(p: &'a Project, file: &str) -> Server<'a> {
    let child = Command::new(SLOPPY)
        .current_dir(&p.0)
        .args(["daemon", "serve", file, "--socket", "s", "--cache-stats"])
        .env("SLOPPY_CACHE_DIR", "unused")
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut server = Server { project: p, child };
    let start = Instant::now();
    loop {
        if let Ok(client) = UnixStream::connect(p.0.join("s")) {
            drop(client);
            break;
        }
        if server.child.try_wait().unwrap().is_some() {
            panic!("daemon failed to start: {}", server.stderr());
        }
        assert!(start.elapsed() < TIMEOUT, "daemon did not start");
        std::thread::sleep(Duration::from_millis(10));
    }
    server
}

impl Server<'_> {
    fn stderr(&mut self) -> String {
        let mut log = String::new();
        self.child
            .stderr
            .as_mut()
            .unwrap()
            .read_to_string(&mut log)
            .unwrap();
        log
    }

    fn connect(&self) -> UnixStream {
        let stream = UnixStream::connect(self.project.0.join("s")).unwrap();
        stream.set_read_timeout(Some(TIMEOUT)).unwrap();
        stream.set_write_timeout(Some(TIMEOUT)).unwrap();
        stream
    }

    fn stop(self) -> String {
        let p = self.project;
        let out = Command::new(SLOPPY)
            .current_dir(&p.0)
            .args(["daemon", "stop", "--socket", "s"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let log = self.finish();
        assert!(!p.0.join("s").exists());
        log
    }

    fn finish(mut self) -> String {
        let start = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                let log = self.stderr();
                assert!(status.success(), "{log}");
                assert!(!self.project.0.join("unused").exists());
                return log;
            }
            assert!(start.elapsed() < TIMEOUT, "daemon did not exit");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn compare(&self, args: &[&str]) -> Output {
        let remote = self.project.cmd(&[args, &["--socket", "s"]].concat());
        let fresh = self.project.cmd(&[args, &["--no-cache"]].concat());
        assert_eq!(
            remote.status.code(),
            fresh.status.code(),
            "{args:?}: {remote:?}"
        );
        assert_eq!(remote.stdout, fresh.stdout, "{args:?}");
        assert_eq!(remote.stderr, fresh.stderr, "{args:?}");
        remote
    }
}

#[test]
fn independent_clients_share_one_check_and_preserve_cli_output() {
    let p = Project::new();
    let file = "entry point.sloppy";
    p.put(file, "fn get()->uint8{let v=uint8(1);return v;}");
    let server = start(&p, file);
    let socket = fs::symlink_metadata(p.0.join("s")).unwrap();
    assert!(socket.file_type().is_socket());
    assert_eq!(socket.permissions().mode() & 0o077, 0);
    for args in [
        vec!["check", file],
        vec!["check", file, "--json"],
        vec!["type", file, "get.v"],
        vec!["type", file, "get", "--locals"],
        vec!["type", file, "get", "--locals", "--json"],
        vec!["inspect", file],
        vec!["type", file, "missing", "--json"],
        vec!["type", file, "missing"],
    ] {
        server.compare(&args);
    }
    let stats = p.cmd(&["check", "--socket", "s", file, "--cache-stats"]);
    assert!(stats.status.success());
    assert_eq!(stats.stderr, b"session: analyses 1, hits 8\n");
    let log = server.stop();
    assert!(log.contains("session: analyses 1, hits 8"), "{log}");
    assert!(log.contains("checked 1/1 functions"), "{log}");
}

#[test]
fn edits_errors_and_test_suites_are_visible_across_connections() {
    let p = Project::new();
    p.put(
        "app.sloppy",
        "import lib;fn ok()->bool{return lib.value()==1;}",
    );
    let file = "app.test.sloppy";
    p.put(file, "test sample {let passed=ok();assert(passed);}");
    p.put("lib.sloppy", "module lib;pub fn value()->uint8{return 1;}");
    let server = start(&p, file);
    server.compare(&["check", file]);
    server.compare(&["type", file, "sample.passed", "--json"]);
    p.put(
        "lib.sloppy",
        "module lib;pub fn value()->uint8{return true;}",
    );
    for command in ["check", "inspect"] {
        assert_eq!(server.compare(&[command, file]).status.code(), Some(2));
    }
    server.compare(&["type", file, "sample", "--json"]);
    fs::remove_file(p.0.join("lib.sloppy")).unwrap();
    server.compare(&["check", file, "--json"]);
    p.put("lib.sloppy", "module lib;pub fn value()->uint8{return 2;}");
    p.put(file, "test sample {let next=ok();assert(next);}");
    assert!(server
        .compare(&["type", file, "sample.next"])
        .status
        .success());
    p.put("app.sloppy", "fn ok()->bool{return 42;}");
    server.compare(&["inspect", file]);
    p.put("app.sloppy", "fn ok()->bool{return false;}");
    assert!(server.compare(&["inspect", file]).status.success());
    server.stop();
}

#[test]
fn fragmented_pipelined_and_bad_lines_are_isolated() {
    let p = Project::new();
    p.put("app.sloppy", "fn f()->bool{return true;}");
    let server = start(&p, "app.sloppy");
    let mut conn = BufReader::new(server.connect());
    conn.get_mut().write_all(b"che").unwrap();
    conn.get_mut()
        .write_all(b"ck\r\nwrong\n\xff\ntype f\ninspect\n")
        .unwrap();
    let mut line = || {
        let mut reply = String::new();
        assert!(conn.read_line(&mut reply).unwrap() > 0);
        reply
    };
    assert_eq!(line(), "[]\n");
    assert!(line().contains("E0000"));
    assert!(line().contains("E0000"));
    assert_eq!(
        line().as_bytes(),
        p.cmd(&["type", "app.sloppy", "f", "--json", "--no-cache"])
            .stdout
    );
    assert_eq!(
        line().as_bytes(),
        p.cmd(&["inspect", "app.sloppy", "--no-cache"]).stdout
    );
    drop(conn);
    server.connect().write_all(b"partial").unwrap();
    server.connect().write_all(b"inspect\n").unwrap();
    let mut oversized = server.connect();
    oversized.write_all(&vec![b'x'; 65537]).unwrap();
    let mut byte = [0];
    assert_eq!(oversized.read(&mut byte).unwrap(), 0);
    server.compare(&["check", "app.sloppy"]);
    server.stop();
}

#[test]
fn wrong_paths_and_invalid_options_never_fall_back_to_local_checks() {
    let p = Project::new();
    p.put("a.sloppy", "fn a()->bool{return true;}");
    p.put("b.sloppy", "fn b()->bool{return true;}");
    let server = start(&p, "a.sloppy");
    for args in [
        vec!["check", "b.sloppy", "--socket", "s"],
        vec!["check", "a.sloppy", "--socket", "absent"],
        vec!["check", "a.sloppy", "--socket", "s", "--no-cache"],
        vec!["check", "a.sloppy", "--socket", "s", "--socket", "s"],
        vec!["type", "a.sloppy", "a\ncheck", "--socket", "s"],
        vec!["session", "a.sloppy", "--socket", "s"],
        vec!["inspect", "a.sloppy", "--socket"],
    ] {
        let out = p.cmd(&args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(out.stdout.is_empty() && !out.stderr.is_empty());
    }
    let bad = p.cmd(&["check", "b.sloppy", "--socket", "s", "--json"]);
    assert_eq!(bad.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&bad.stdout).contains("different file"));
    assert!(bad.stderr.is_empty());
    server.compare(&["check", "a.sloppy"]);
    assert!(server.stop().contains("session: analyses 1, hits 0"));
}

#[test]
fn never_replace_a_file_listener_or_changed_socket_path() {
    let p = Project::new();
    let launch = || {
        Command::new(SLOPPY)
            .current_dir(&p.0)
            .args(["daemon", "serve", "a.sloppy", "--socket", "s"])
            .output()
            .unwrap()
    };
    p.put("s", "untouched");
    assert_eq!(launch().status.code(), Some(2));
    assert_eq!(fs::read(p.0.join("s")).unwrap(), b"untouched");
    fs::remove_file(p.0.join("s")).unwrap();
    p.put("a.sloppy", "fn a()->bool{return true;}");
    let server = start(&p, "a.sloppy");
    assert_eq!(launch().status.code(), Some(2));
    server.compare(&["check", "a.sloppy"]);
    fs::remove_file(p.0.join("s")).unwrap();
    p.put("s", "replacement");
    assert!(Command::new("kill")
        .arg("-TERM")
        .arg(server.child.id().to_string())
        .status()
        .unwrap()
        .success());
    server.finish();
    assert_eq!(fs::read(p.0.join("s")).unwrap(), b"replacement");
}

#[test]
fn incomplete_client_does_not_delay_or_corrupt_another_client() {
    let p = Project::new();
    p.put("app.sloppy", "fn get()->bool{return true;}");
    let server = start(&p, "app.sloppy");
    let mut slow = BufReader::new(server.connect());
    slow.get_mut().write_all(b"type g").unwrap();
    let mut other = server.connect();
    other.write_all(b"check\n").unwrap();
    let mut reply = [0; 3];
    other.read_exact(&mut reply).unwrap();
    assert_eq!(&reply, b"[]\n");
    slow.get_mut().write_all(b"et\n").unwrap();
    let mut line = String::new();
    slow.read_line(&mut line).unwrap();
    assert!(line.contains("fn get()"));
    // Idle connections cannot prevent an explicit shutdown either.
    assert!(server.stop().contains("session: analyses 1, hits 1"));
}

#[test]
fn transport_suite() {
    let status = Command::new(env!("CARGO_BIN_EXE_sloppy"))
        .args(["test", "tools/daemon.sloppy", "--no-cache"])
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn idle_client_is_closed_and_large_replies_are_complete() {
    let p = Project::new();
    let declarations: String = (0..750)
        .map(|i| format!("fn f{i}(arg:uint8)->uint8{{return arg;}}\n"))
        .collect();
    p.put("app.sloppy", &declarations);
    let server = start(&p, "app.sloppy");
    let mut stalled = server.connect();
    stalled.write_all(b"ins").unwrap();
    let reply = server.compare(&["inspect", "app.sloppy"]);
    assert!(reply.status.success() && reply.stdout.len() > 65536);
    assert_eq!(stalled.read(&mut [0]).unwrap(), 0);
    server.compare(&["type", "app.sloppy", "f749", "--json"]);
    assert!(server.stop().contains("session: analyses 1, hits 1"));
}

#[test]
fn interrupted_daemon_removes_its_socket_and_can_restart() {
    let p = Project::new();
    p.put("app.sloppy", "fn f()->bool{return true;}");
    let server = start(&p, "app.sloppy");
    assert!(Command::new("kill")
        .arg("-INT")
        .arg(server.child.id().to_string())
        .status()
        .unwrap()
        .success());
    server.finish();
    assert!(!p.0.join("s").exists());
    let server = start(&p, "app.sloppy");
    server.compare(&["check", "app.sloppy"]);
    server.stop();
}

#[test]
fn project_shares_common_imports_and_keeps_each_entry_hot() {
    let p = Project::new();
    p.put("leaf.sloppy", "module leaf;pub fn get()->uint16{return 7;}");
    p.put(
        "mid.sloppy",
        "module mid;import leaf;pub fn value()->uint16{return leaf.get();}",
    );
    p.put(
        "one.sloppy",
        "import mid;fn f()->bool{let x=mid.value();return x==7;}",
    );
    p.put(
        "two.sloppy",
        "import mid;fn f()->bool{let x=mid.value()==7;return x;}",
    );
    let server = start(&p, ".");
    assert!(server.compare(&["check", "one.sloppy"]).status.success());
    let ty = server.compare(&["type", "two.sloppy", "f.x", "--json"]);
    assert!(String::from_utf8_lossy(&ty.stdout).contains("bool"));
    server.compare(&["inspect", "two.sloppy"]);
    let first = server.compare(&["type", "one.sloppy", "f.x"]);
    assert!(String::from_utf8_lossy(&first.stdout).contains("uint16"));
    let stats = p.cmd(&["check", "two.sloppy", "--socket", "s", "--cache-stats"]);
    let counts = String::from_utf8(stats.stderr).unwrap();
    for part in [
        "entries 2, analyses 2, hits 3",
        "shared 2 functions",
        "parsed 4/6 files",
        "resolved 4/6 modules",
        "checked 4/6 functions",
    ] {
        assert!(counts.contains(part), "{counts}");
    }
    assert!(server.stop().contains(counts.trim()));
}

#[test]
fn edits_of_shared_dependencies_are_checked_against_each_callers_graph() {
    let p = Project::new();
    let value = |ty: &str, n: &str| {
        p.put(
            "leaf.sloppy",
            &format!("module leaf;pub fn value()->{ty}{{return {n};}}"),
        )
    };
    value("uint16", "1");
    p.put(
        "mid.sloppy",
        "module mid;import leaf;pub fn get()->uint16{return leaf.value();}",
    );
    for file in ["a.sloppy", "b.sloppy"] {
        p.put(file, "import mid;fn f()->uint16{return mid.get();}");
    }
    let server = start(&p, ".");
    for file in ["a.sloppy", "b.sloppy"] {
        assert!(server.compare(&["check", file]).status.success());
    }
    value("uint16", "2");
    for file in ["b.sloppy", "a.sloppy"] {
        server.compare(&["inspect", file]);
    }
    let counts = p.cmd(&["check", "a.sloppy", "--socket", "s", "--cache-stats"]);
    let log = String::from_utf8(counts.stderr).unwrap();
    assert!(
        log.contains("checked 5/12 functions") && log.contains("shared 3 functions"),
        "{log}"
    );
    value("bool", "true");
    for file in ["a.sloppy", "b.sloppy"] {
        assert_eq!(
            server.compare(&["type", file, "f", "--json"]).status.code(),
            Some(2)
        );
        server.compare(&["check", file]);
    }
    // The failed graphs cannot be published as donors for a third entry.
    p.put("c.sloppy", "import mid;fn c()->uint16{return mid.get();}");
    assert_eq!(
        server
            .compare(&["check", "c.sloppy", "--json"])
            .status
            .code(),
        Some(2)
    );
    fs::remove_file(p.0.join("leaf.sloppy")).unwrap();
    server.compare(&["check", "b.sloppy", "--json"]);
    value("uint16", "3");
    for file in ["a.sloppy", "c.sloppy", "b.sloppy"] {
        assert!(server.compare(&["inspect", file]).status.success());
    }
    server.stop();
}

#[test]
fn project_uses_more_than_the_last_entry_and_isolates_same_named_modules() {
    let p = Project::new();
    for dir in ["left", "right"] {
        fs::create_dir(p.0.join(dir)).unwrap();
        p.put(
            &format!("{dir}/lib.sloppy"),
            "module lib;pub fn get()->bool{return true;}",
        );
        p.put(
            &format!("{dir}/app.sloppy"),
            "import lib;fn x()->bool{return lib.get();}",
        );
    }
    p.put(
        "left/other.sloppy",
        "import lib;fn y()->bool{return lib.get();}",
    );
    let server = start(&p, ".");
    for file in ["left/app.sloppy", "right/app.sloppy", "left/other.sloppy"] {
        assert!(server.compare(&["check", file]).status.success());
    }
    let stats = server.stop();
    assert!(
        stats.contains("checked 5/6 functions") && stats.contains("shared 1 functions"),
        "{stats}"
    );
}

#[test]
fn project_raw_requests_select_files_and_keep_suite_symbols_separate() {
    let p = Project::new();
    fs::create_dir(p.0.join("pkg")).unwrap();
    let app = "pkg/my app.sloppy";
    let suite = "pkg/my app.test.sloppy";
    p.put(
        "pkg/lib.sloppy",
        "module lib;pub fn one()->uint8{return 1;}",
    );
    p.put(app, "import lib; fn ok()->bool{return lib.one()==1;}");
    p.put(suite, "test sample {let yes=ok();assert(yes);}");
    let server = start(&p, "pkg");
    let mut client = BufReader::new(server.connect());
    client.get_mut().write_all(b"check\ncheck my app.sloppy\ntype my app.test.sloppy sample --locals\ninspect my app.sloppy\n").unwrap();
    let mut read = || {
        let mut line = String::new();
        assert!(client.read_line(&mut line).unwrap() > 0);
        line
    };
    assert!(read().contains("E0000"));
    assert_eq!(read(), "[]\n");
    assert_eq!(
        read().as_bytes(),
        p.cmd(&["type", suite, "sample", "--locals", "--json", "--no-cache"])
            .stdout
    );
    assert_eq!(
        read().as_bytes(),
        p.cmd(&["inspect", app, "--no-cache"]).stdout
    );
    assert!(server
        .compare(&["type", suite, "sample.yes"])
        .status
        .success());
    assert_eq!(
        server
            .compare(&["type", app, "sample.yes", "--json"])
            .status
            .code(),
        Some(2)
    );
    p.put(app, "fn ok()->bool{return helper();}");
    p.put(
        suite,
        "fn helper()->bool{return true;} test sample {assert(ok());}",
    );
    assert_eq!(
        server.compare(&["check", suite, "--json"]).status.code(),
        Some(2)
    );
    assert!(server.stop().contains("shared 2 functions"));
}

#[test]
fn project_checks_import_roots_and_revalidates_symlinks() {
    use std::os::unix::fs::symlink;
    let p = Project::new();
    fs::create_dir(p.0.join("project")).unwrap();
    let main = "project/main.sloppy";
    p.put(main, "import lib;fn f()->bool{return lib.ok();}");
    let module = "module lib;pub fn ok()->bool{return true;}";
    p.put("lib.sloppy", module);
    p.put("project/lib.sloppy", module);
    p.put(
        "project/std_user.sloppy",
        "import std.ascii;fn f()->bool{return ascii.is_digit('9');}",
    );
    p.put("project/lib.test.sloppy", "test t {assert(ok());}");
    let server = start(&p, "project");
    server.compare(&["check", main]);
    server.compare(&["check", "project/lib.test.sloppy"]);
    fs::remove_file(p.0.join("project/lib.sloppy")).unwrap();
    symlink("../lib.sloppy", p.0.join("project/lib.sloppy")).unwrap();
    for file in [
        "lib.sloppy",
        "project/../lib.sloppy",
        "project/lib.sloppy",
        main,
        "project/lib.test.sloppy",
    ] {
        let out = p.cmd(&["check", file, "--socket", "s", "--json"]);
        assert_eq!(out.status.code(), Some(2), "{file}: {out:?}");
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("outside the project"),
            "{out:?}"
        );
    }
    assert!(server
        .compare(&["check", "project/std_user.sloppy"])
        .status
        .success());
    fs::remove_file(p.0.join("project/lib.sloppy")).unwrap();
    p.put("project/lib.sloppy", module);
    assert!(server.compare(&["inspect", main]).status.success());
    server.stop();
}

#[test]
fn project_preserves_diagnostic_paths_across_working_directories() {
    let p = Project::new();
    fs::create_dir(p.0.join("nested")).unwrap();
    p.put(
        "nested/lib.sloppy",
        "module lib;pub fn bad()->bool{return 1;}",
    );
    p.put(
        "nested/app.sloppy",
        "import lib;fn f()->bool{return lib.bad();}",
    );
    let server = start(&p, ".");
    server.compare(&["check", "nested/app.sloppy", "--json"]);
    let here = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_sloppy"))
            .current_dir(p.0.join("nested"))
            .args(args)
            .output()
            .unwrap()
    };
    let out = here(&["check", "app.sloppy", "--socket", "../s", "--json"]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(
        out.stdout,
        here(&["check", "app.sloppy", "--no-cache", "--json"]).stdout
    );
    server.compare(&["check", "nested/app.sloppy"]);
    assert!(server.stop().contains("entries 1, analyses 1, hits 2"));
}

#[test]
fn project_specializations_follow_actual_type_arguments_and_pure_contracts() {
    let p = Project::new();
    p.put(
        "ids.sloppy",
        "module ids;pub fn id<T>(x:T)->T{let y=x;return y;}",
    );
    p.put(
        "a.sloppy",
        "import ids;fn run()->uint8{return ids.id<uint8>(1);}",
    );
    p.put(
        "b.sloppy",
        "import ids;fn run()->bool{return ids.id<bool>(true);}",
    );
    p.put(
        "c.sloppy",
        "import ids;fn run()->uint8{return ids.id<uint8>(2);}",
    );
    let server = start(&p, ".");
    for file in ["a.sloppy", "b.sloppy", "c.sloppy"] {
        assert!(server
            .compare(&["type", file, "run", "--json"])
            .status
            .success());
    }
    // b borrows the symbolic instance. c also borrows a's concrete uint8 instance.
    let out = p.cmd(&["check", "a.sloppy", "--socket", "s", "--cache-stats"]);
    let log = String::from_utf8(out.stderr).unwrap();
    assert!(
        log.contains("checked 6/9 functions") && log.contains("shared 3 functions"),
        "{log}"
    );
    let bounds = "module bounds;pure fn ok(n:int64)->bool{return n>0;}pub fn accept(n:int64)->int64 satisfies ok(n){return n;}";
    p.put("bounds.sloppy", bounds);
    p.put(
        "mid.sloppy",
        "module mid;import bounds;pub fn call()->int64{return bounds.accept(1);}",
    );
    for file in ["x.sloppy", "y.sloppy"] {
        p.put(file, "import mid;fn use_mid()->int64{return mid.call();}");
    }
    assert!(server.compare(&["check", "x.sloppy"]).status.success());
    p.put("bounds.sloppy", &bounds.replace("n>0", "n>1"));
    let invalid = server.compare(&["check", "y.sloppy", "--json"]);
    assert_eq!(invalid.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&invalid.stdout).contains("E0501"));
    server.stop();
}

#[test]
fn project_evicts_least_recent_entries_without_losing_shared_modules() {
    let p = Project::new();
    p.put(
        "common.sloppy",
        "module common;pub fn flag()->bool{return true;}",
    );
    for i in 0..17 {
        p.put(
            &format!("root{i}.sloppy"),
            "import common;fn flag()->bool{return common.flag();}",
        );
    }
    let server = start(&p, ".");
    let mut conn = BufReader::new(server.connect());
    let mut check = |i| {
        writeln!(conn.get_mut(), "check root{i}.sloppy").unwrap();
        let mut line = String::new();
        conn.read_line(&mut line).unwrap();
        assert_eq!(line, "[]\n");
    };
    for i in 0..16 {
        check(i);
    }
    check(0);
    check(16);
    check(0);
    check(1);
    let log = server.stop();
    assert!(log.contains("entries 16, analyses 18, hits 2"), "{log}");
    assert!(log.contains("shared 17 functions"), "{log}");
    assert!(log.contains("checked 19/36 functions"), "{log}");
}

#[test]
fn project_rechecks_effect_cycles_after_sharing_bodies() {
    let p = Project::new();
    let initial = "module lib;pub struct Fault{}pub fn a()->Result<void,Fault>{try b();}fn b()->Result<void,Fault>{return err(new Fault{});}";
    p.put("lib.sloppy", initial);
    for file in ["a.sloppy", "b.sloppy"] {
        p.put(
            file,
            "import lib;fn read()->Result<void,lib.Fault>{try lib.a();}",
        );
    }
    let server = start(&p, ".");
    assert!(server.compare(&["check", "a.sloppy"]).status.success());
    p.put(
        "lib.sloppy",
        &initial.replace("return err(new Fault{});", "try a();"),
    );
    let invalid = server.compare(&["check", "b.sloppy", "--json"]);
    assert_eq!(invalid.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&invalid.stdout).contains("unused error"));
    p.put("lib.sloppy", initial);
    assert!(server.compare(&["check", "b.sloppy"]).status.success());
    assert!(server.stop().contains("shared 3 functions"));
}

#[test]
fn explicit_file_servers_translate_programs_and_suites_without_executing_them() {
    let p = Project::new();
    p.put(
        "app.sloppy",
        "fn result()->uint8{return 12;}fn main()->uint8{return result();}",
    );
    p.put("app.test.sloppy", "test works {assert(result()==12);}");
    let server = start(&p, "app.sloppy");
    server.compare(&["check", "app.sloppy"]);
    assert!(p
        .cmd(&["build", "app.sloppy", "-o", "bin", "--socket", "s"])
        .status
        .success());
    assert_eq!(
        Command::new(p.0.join("bin")).status().unwrap().code(),
        Some(12)
    );
    assert_eq!(
        server.compare(&["run", "app.sloppy"]).status.code(),
        Some(12)
    );
    let wrong = p.cmd(&["test", "app.sloppy", "--socket", "s"]);
    assert_eq!(wrong.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&wrong.stderr).contains("different file"));
    assert!(server.stop().contains("analyses 1, hits 2"));

    let suite = start(&p, "app.test.sloppy");
    let out = p.cmd(&["test", "app.sloppy", "--socket", "s"]);
    assert!(
        out.status.success() && String::from_utf8_lossy(&out.stdout).contains("1 passed"),
        "{out:?}"
    );
    suite.compare(&["inspect", "app.test.sloppy"]);
    assert!(suite.stop().contains("analyses 1, hits 1"));
}

#[test]
fn edited_suite_reuses_the_new_source_check_and_refreshes_test_indices() {
    let p = Project::new();
    p.put("value.sloppy", "fn get()->uint8{return 1;}");
    p.put(
        "value.test.sloppy",
        "test first {assert(get()>0);} test second {assert(true);}",
    );
    let server = start(&p, ".");
    let run = || {
        Command::new(SLOPPY)
            .current_dir(&p.0)
            .env("SLOPPY_CACHE_DIR", "results")
            .args(["test", "value.sloppy", "--socket", "s", "--cache-stats"])
            .output()
            .unwrap()
    };
    let initial = run();
    assert!(initial.status.success(), "{initial:?}");
    assert!(String::from_utf8_lossy(&initial.stderr).contains("checked 3/4 functions"));
    p.put(
        "value.sloppy",
        "fn get()->uint8{return 2;}fn extra()->bool{return true;}",
    );
    let next = run();
    let stats = String::from_utf8_lossy(&next.stderr);
    assert!(
        next.status.success() && stats.contains("running 1/2 tests"),
        "{next:?}"
    );
    // get and extra are checked once in the source pass, then borrowed by the suite.
    assert!(stats.contains("checked 5/10 functions"), "{stats}");
    assert!(String::from_utf8_lossy(&run().stderr).contains("running 0/2 tests"));
    server.stop();
}

#[test]
fn llvm_and_rust_share_checked_bodies_and_keep_their_own_translations() {
    let p = Project::new();
    p.put("dep.sloppy", "module dep;pub fn value()->uint8{return 7;}");
    p.put(
        "app.sloppy",
        r#"import dep;
async fn main()->uint8{assert(dep.value()>0);return dep.value();}"#,
    );
    let server = start(&p, ".");
    assert!(server.compare(&["check", "app.sloppy"]).status.success());
    let ir = || server.compare(&["build", "app.sloppy", "--emit-llvm", "-o", "-"]);
    let first = ir();
    assert!(first.status.success(), "{first:?}");
    assert!(String::from_utf8_lossy(&first.stdout).contains("@llvm.coro.suspend"));
    for backend in ["rust", "llvm"] {
        let out = p.cmd(&[
            "run",
            "app.sloppy",
            "--backend",
            backend,
            "--socket",
            "s",
            "--cache-stats",
        ]);
        assert_eq!(out.status.code(), Some(7), "{out:?}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("analyses 1, hits"));
    }
    assert_eq!(ir().stdout, first.stdout);
    p.put("dep.sloppy", "module dep;pub fn value()->uint8{return 9;}");
    let next = ir();
    assert!(next.status.success(), "{next:?}");
    assert_ne!(first.stdout, next.stdout);
    let run = p.cmd(&["run", "app.sloppy", "--socket", "s", "--cache-stats"]);
    assert_eq!(run.status.code(), Some(9), "{run:?}");
    assert!(
        String::from_utf8_lossy(&run.stderr).contains("checked 3/4 functions"),
        "{run:?}"
    );
    server.stop();
}

#[test]
fn llvm_test_cache_is_per_client_per_backend_and_survives_a_sibling_failure() {
    let p = Project::new();
    p.put("a.sloppy", "module a;");
    p.put(
        "a.test.sloppy",
        r#"test good {assert(true);}
async test bad {panic("bad");}
test later {assert(true);}"#,
    );
    let server = start(&p, ".");
    let run = |backend: &str, dir: &str, expected: &str| {
        let result = Command::new(SLOPPY)
            .current_dir(&p.0)
            .env("SLOPPY_CACHE_DIR", dir)
            .args([
                "test",
                "a.sloppy",
                "--socket",
                "s",
                "--backend",
                backend,
                "--cache-stats",
            ])
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(1), "{result:?}");
        assert!(
            String::from_utf8_lossy(&result.stderr).contains(expected),
            "{result:?}"
        );
        assert!(String::from_utf8_lossy(&result.stdout).contains("test test_bad ... FAILED"));
    };
    run("llvm", "client1", "running 3/3");
    run("llvm", "client1", "running 1/3");
    run("rust", "client1", "running 3/3");
    run("llvm", "client2", "running 3/3");
    run("llvm", "client1", "running 1/3");
    assert!(server.stop().contains("analyses 1, hits 4"));
}
