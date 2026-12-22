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
    fn check_error(&self, src: &str, fragment: &str) {
        self.put("app.sloppy", src);
        let out = self.cmd(&["check", "app.sloppy"]);
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(fragment),
            "{out:?}"
        );
    }
}
impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn machine_diagnostics_and_interface() {
    let p = Project::new();
    p.put(
        "app.sloppy",
        r#"
fn bad() -> int {return true;}
fn top() -> void { nested(); }
fn nested() -> void effects(io,panic) { print("hello"); }
fn unused(a: int) -> int {return 0;}
"#,
    );
    let out = p.cmd(&["check", "app.sloppy", "--json"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stderr.is_empty());
    let json = String::from_utf8(out.stdout).unwrap();
    for expected in [
        r#""code":"E0100""#,
        r#""function":"bad""#,
        r#""line":2"#,
        r#""chain":["top","nested"]"#,
        r#""code":"E0201""#,
        r#""code":"E0401""#,
        r#""suggestions":[""#,
    ] {
        assert!(json.contains(expected), "{json}");
    }
    let out = p.cmd(&["explain", "E0201"]);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("effect"));
    assert!(!p.cmd(&["explain", "E9999"]).status.success());
    p.put(
        "app.sloppy",
        r#"struct Pair { a:str,b:str }
fn show(pair:Pair) -> void effects(io,panic) { print(pair.b); }
fn head(s:bytes)->byte requires(len(s)>0){return s[0];}"#,
    );
    let out = p.cmd(&["check", "--json", "app.sloppy"]);
    assert_eq!(out.stdout, b"[]\n");
    let out = p.cmd(&["inspect", "app.sloppy"]);
    assert!(out.status.success(), "{out:?}");
    let json = String::from_utf8(out.stdout).unwrap();
    assert_eq!(
        json.trim(),
        concat!(
            r#"{"module":null,"imports":[],"types":[{"name":"Pair","public":false,"fields":["#,
            r#"{"name":"a","type":"str"},{"name":"b","type":"str"}]}],"functions":["#,
            r#"{"name":"show","public":false,"params":[{"name":"pair","type":"Pair"}],"#,
            r#""return":"void","effects":["io","panic"],"requires":[],"ensures":[]},"#,
            r#"{"name":"head","public":false,"params":[{"name":"s","type":"bytes"}],"#,
            r#""return":"byte","effects":[],"requires":["(len(s) > 0)"],"ensures":[]}]}"#,
        )
    );
}

#[test]
fn modules_visibility_cycles_and_named_evaluation_order() {
    let p = Project::new();
    p.put(
        "lib.sloppy",
        r#"module lib;
pub type Id = int;
pub result Data { success { id:Id } failure { error:str } }
fn private()->Id{return Id(5);}
pub fn fetch()->Data {return new Data.success {id:private()};}
pub fn difference(a:int,b:int)->int effects(panic) {return a-b;}"#,
    );
    p.put(
        "app.sloppy",
        r#"module app; import lib;
fn trace(label:str, value:int)->int effects(io,panic){ print(label); return value; }
fn main()->int effects(io,panic){
    let data:lib.Data=lib.fetch();
    if !data.ok {return 1;}
    let id:lib.Id=data.id;
    return lib.difference(b:trace(value:2,label:"B"),a:trace(label:"A",value:int(id)));
}"#,
    );
    let out = p.cmd(&["run", "app.sloppy"]);
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    assert_eq!(out.stdout, b"BA");
    p.check_error(
        "module app; import lib; fn x()->lib.Id{return lib.private();}",
        "private",
    );
    p.check_error("module app; import lib;", "unused import");
    p.check_error("module app; import lib; import lib;", "duplicate import");
    p.check_error(
        "module app; fn x()->int{return lib.unknown();}",
        "unknown module",
    );
    p.check_error("module wrong;", "must match");
    p.check_error(
        "module app; type Hidden=int; pub fn reveal()->Hidden{return Hidden(0);}",
        "private type",
    );
    p.put("lib.sloppy", "module lib; import app;");
    p.check_error("module app; import lib;", "cyclic import");
    p.put("lib.sloppy", "pub fn f()->int{return 1;}");
    p.check_error("module app; import lib;", "expected module");
}

#[test]
fn contracts_and_exit_status_cannot_silently_fail() {
    let p = Project::new();
    p.put(
        "app.sloppy",
        r#"fn positive(x:int)->int requires(x>0) {return x;}
fn promised(x:int)->int effects(panic) ensures(result>0){return x;}
fn main()->int effects(args,panic){
    let xs:[bytes]=args();
    if len(xs)==0 {return 0;}
    if xs[0]=="pre" {return positive(int(len(xs))-1);}
    if xs[0]=="post" {return promised(int(len(xs))-1);}
    return int(len(xs[0]))+255;
}"#,
    );
    let out = p.cmd(&["build", "app.sloppy", "-o", "program"]);
    assert!(out.status.success(), "{out:?}");
    for (arg, line, reason) in [
        ("pre", 1, "precondition failed"),
        ("post", 2, "postcondition failed"),
        ("exit", 8, "integer out of range"),
    ] {
        let out = Command::new(p.0.join("program")).arg(arg).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success()
                && err.contains(&format!("app.sloppy:{line}:"))
                && err.contains(reason),
            "{err}"
        );
    }
}

#[test]
fn formatting_is_stable_and_rejects_broken_source() {
    let p = Project::new();
    let unformatted = r#"// adjacent comment
result R{success{a:int}failure{e:str}}
fn f(success:bool)->R{if success{return new R.success{a:-(1),};} // preserves // comment
return new R.failure{e:"x//\"y"};}"#;
    p.put("app.sloppy", unformatted);
    let read = || fs::read_to_string(p.0.join("app.sloppy")).unwrap();
    assert!(!p.cmd(&["fmt", "--check", "app.sloppy"]).status.success());
    assert_eq!(read(), unformatted);
    let out = p.cmd(&["fmt", "app.sloppy"]);
    assert!(out.status.success(), "{out:?}");
    let formatted = read();
    assert!(formatted.contains("// preserves // comment"));
    assert!(formatted.contains(r#"e: "x//\"y""#));
    assert!(
        p.cmd(&["fmt", "app.sloppy", "--check"]).status.success(),
        "{formatted}"
    );
    assert!(p.cmd(&["check", "app.sloppy"]).status.success());
    p.put("app.sloppy", "fn broken (");
    assert!(!p.cmd(&["fmt", "app.sloppy"]).status.success());
    assert_eq!(read(), "fn broken (");
}

#[test]
fn readme_programs_and_checked_in_examples() {
    let project = Project::new();
    project.put(
        "contracts.sloppy",
        include_str!("../examples/contracts.sloppy"),
    );
    let mut names = [
        "labels",
        "labels.test",
        "types",
        "grid",
        "first",
        "bounds",
        "demo",
    ]
    .into_iter();
    for section in include_str!("../README.md").split("```sloppy\n").skip(1) {
        let (src, _) = section.split_once("```").unwrap();
        let file = format!(
            "{}.sloppy",
            names.next().expect("add a file name for the new snippet")
        );
        project.put(&file, src);
        let output = project.cmd(&["check", &file, "--json"]);
        assert!(output.status.success(), "{file}: {output:?}");
    }
    assert!(names.next().is_none());
    for file in fs::read_dir("examples").unwrap() {
        let path = file.unwrap().path();
        if path.extension().is_some_and(|s| s == "sloppy") {
            let out = Command::new(env!("CARGO_BIN_EXE_sloppy"))
                .args(["fmt", "--check"])
                .arg(&path)
                .output()
                .unwrap();
            assert!(out.status.success(), "{}: {out:?}", path.display());
        }
    }
}
