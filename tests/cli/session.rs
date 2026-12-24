use super::{fs, Command, Project};
use std::io::{BufRead, BufReader, Write};
use std::process::Stdio;

// Keep both pipes open while editing the workspace. Every response must be
// flushed before EOF, and must match a fresh compiler on the same inputs.
fn session(p: &Project, file: &str, run: impl FnOnce(&mut dyn FnMut(&str) -> String)) -> String {
    let mut child = Command::new(env!("CARGO_BIN_EXE_sloppy"))
        .current_dir(&p.0)
        .env("SLOPPY_CACHE_DIR", "unused-cache")
        .args(["session", file, "--cache-stats"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    run(&mut |request| {
        writeln!(input, "{request}").unwrap();
        let mut line = String::new();
        assert!(output.read_line(&mut line).unwrap() > 0, "{request}");
        let mut words = request.split_whitespace();
        let Some(command @ ("type" | "check" | "inspect")) = words.next() else {
            return line;
        };
        let mut args = vec![command, file, "--no-cache"];
        args.extend(words);
        if command != "inspect" {
            args.push("--json");
        }
        let fresh = p.cmd(&args);
        let expected = if command == "inspect" && !fresh.status.success() {
            p.cmd(&["check", file, "--no-cache", "--json"]).stdout
        } else {
            fresh.stdout
        };
        assert_eq!(line, String::from_utf8(expected).unwrap(), "{request}");
        line
    });
    drop(input);
    assert!(output.fill_buf().unwrap().is_empty());
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success(), "{result:?}");
    assert!(!p.0.join("unused-cache").exists());
    String::from_utf8(result.stderr).unwrap()
}

#[test]
fn edits_invalidate_only_dependent_bodies_and_keep_queries_aligned() {
    let p = Project::new();
    let caller = "fn caller()->bool{let x=lib.get();return x==1;}";
    let stable = "fn stable()->uint8{let x=uint8(2);return x;}";
    p.put("app.sloppy", &format!("import lib;{caller}{stable}"));
    p.put("lib.sloppy", "module lib;pub fn get()->uint16{return 1;}");
    let stats = session(&p, "app.sloppy", |ask| {
        ask("check");
        assert!(ask("type caller.x").contains("uint16"));
        p.put("lib.sloppy", "module lib;pub fn get()->uint16{return 2;}");
        ask("inspect");
        ask("type caller --locals");
        p.put("lib.sloppy", "module lib;pub fn get()->uint32{return 2;}");
        assert!(ask("type caller.x").contains("uint32"));
        ask("inspect");
        p.put("app.sloppy", &format!("import lib;\n\n{stable}{caller}"));
        ask("check");
        assert!(ask("type stable.x").contains("uint8"));
        assert!(ask("type caller.x").contains("uint32"));
    });
    assert!(stats.contains("session: analyses 4, hits 5"), "{stats}");
    assert!(stats.contains("checked 6/12 functions"), "{stats}");
}

#[test]
fn session_revalidates_transitive_imports_and_recovers_from_errors() {
    let p = Project::new();
    p.put("app.sloppy", "import mid;fn app()->bool{return mid.ok();}");
    p.put(
        "mid.sloppy",
        "module mid;import leaf;pub fn ok()->bool{return leaf.ok();}",
    );
    let good = "module leaf;pub fn ok()->bool{return true;}";
    p.put("leaf.sloppy", good);
    session(&p, "app.sloppy", |ask| {
        ask("type app");
        assert!(ask("unknown").contains("E0000"));
        let bad = "module leaf;pub fn ok()->bool{return 1234;}";
        assert_eq!(good.len(), bad.len());
        p.put("leaf.sloppy", bad);
        assert!(ask("inspect").contains("E0100"));
        ask("type app");
        p.put("leaf.sloppy", &format!("\n{bad}"));
        ask("check");
        fs::remove_file(p.0.join("leaf.sloppy")).unwrap();
        assert!(ask("check").contains("E0601"));
        p.put("leaf.sloppy", "module leaf;pub fn");
        assert!(ask("type app").contains("E0001"));
        p.put("leaf.sloppy", good);
        ask("inspect");
        assert_eq!(ask("check"), "[]\n");
    });
}

#[test]
fn suite_session_tracks_both_files_without_leaking_test_bindings() {
    let p = Project::new();
    p.put("app.sloppy", "fn value()->bool{return true;}");
    let suite = "fn helper()->bool{return true;}test sample {let ok=value();assert(ok);}";
    p.put("app.test.sloppy", suite);
    session(&p, "app.test.sloppy", |ask| {
        ask("check");
        ask("type sample.ok");
        p.put("app.test.sloppy", &suite.replace("ok", "yes"));
        ask("type sample.yes");
        ask("type sample.ok");
        p.put("app.sloppy", "fn value()->bool{return helper();}");
        assert!(ask("inspect").contains("helper"));
        p.put("app.sloppy", "fn value()->bool{return false;}");
        ask("type sample --locals");
    });
}

#[cfg(unix)]
#[test]
fn identical_bytes_cannot_mask_a_change_of_import_root() {
    use std::os::unix::fs::symlink;
    let p = Project::new();
    let original = std::env::var_os("SLOPPY_STD")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("std"))
        .join("ascii.sloppy")
        .canonicalize()
        .unwrap();
    let local = p.0.join("ascii.sloppy");
    fs::copy(&original, &local).unwrap();
    p.put(
        "app.sloppy",
        "import ascii;fn ok()->bool{return ascii.is_digit('0');}",
    );
    session(&p, "app.sloppy", |ask| {
        assert_eq!(ask("check"), "[]\n");
        fs::remove_file(&local).unwrap();
        symlink(&original, &local).unwrap();
        assert!(ask("inspect").contains("E0601"));
        fs::remove_file(&local).unwrap();
        fs::copy(&original, &local).unwrap();
        assert_eq!(ask("check"), "[]\n");
    });
}
