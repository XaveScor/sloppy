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
        r#"import std.io;
fn bad() -> int64 {return true;}
fn top() -> void { nested(); }
fn nested() -> void effects(io,panic) { io.print("hello"); }
fn unused(a: int64) -> int64 {return 0;}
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
        r#""chain":["top","nested","std.io.print","std.io.stdout"]"#,
        r#""chain":["top","nested","std.io.print"]"#,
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
fn verify(pair:Pair) -> void effects(args,panic) { assert(args()[0] == bytes(pair.b)); }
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
            r#"{"name":"verify","public":false,"params":[{"name":"pair","type":"Pair"}],"#,
            r#""return":"void","effects":["args","panic"],"requires":[],"ensures":[]},"#,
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
pub type Id = int64;
pub result Data { success { id:Id } failure { error:str } }
fn hidden_id()->Id{return Id(5);}
pub fn fetch()->Data {return new Data.success {id:hidden_id()};}
pub fn difference(a:int64,b:int64)->int64 effects(panic) {return a-b;}"#,
    );
    p.put(
        "app.sloppy",
        r#"module app; import lib; import std.io;
fn trace(label:str, value:int64)->int64 effects(io,panic){ io.print(bytes(label)); return value; }
fn main()->int64 effects(io,panic){
    let data:lib.Data=lib.fetch();
    if !data.ok {return 1;}
    let id:lib.Id=data.id;
    return lib.difference(b:trace(value:2,label:"B"),a:trace(label:"A",value:int64(id)));
}"#,
    );
    let out = p.cmd(&["run", "app.sloppy"]);
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    assert_eq!(out.stdout, b"BA");
    p.check_error(
        "module app; import lib; fn x()->lib.Id{return lib.hidden_id();}",
        "private or unknown declaration",
    );
    p.check_error("module app; import lib;", "unused import");
    p.check_error("module app; import lib; import lib;", "duplicate import");
    p.check_error(
        "module app; fn x()->int64{return lib.unknown();}",
        "unknown module",
    );
    p.check_error("module wrong;", "must match");
    p.check_error(
        "module app; type Hidden=int64; pub fn reveal()->Hidden{return Hidden(0);}",
        "private type",
    );
    p.put("lib.sloppy", "module lib; import app;");
    p.check_error("module app; import lib;", "cyclic import");
    p.put("lib.sloppy", "pub fn f()->int64{return 1;}");
    p.check_error("module app; import lib;", "expected module");
}

#[test]
fn contracts_and_exit_status_cannot_silently_fail() {
    let p = Project::new();
    p.put(
        "app.sloppy",
        r#"fn positive(x:int64)->int64 requires(x>0) {return x;}
fn promised(x:int64)->int64 effects(panic) ensures(result>0){return x;}
fn main()->int64 effects(args,panic){
    let xs:[bytes]=args();
    if len(xs)==0 {return 0;}
    if xs[0]=="pre" {return positive(int64(len(xs))-1);}
    if xs[0]=="post" {return promised(int64(len(xs))-1);}
    return int64(len(xs[0]))+255;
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
result R{success{a:int64}failure{e:str}}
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
fn checked_in_examples_are_formatted() {
    for file in fs::read_dir("examples")
        .unwrap()
        .chain(fs::read_dir("std").unwrap())
    {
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

#[test]
fn adjacent_tests_check_ranges_and_effects_across_modules() {
    let p = Project::new();
    p.put(
        "levels.sloppy",
        r#"module levels; import std.io;
pub fn next(n: uint8(1..9)) -> uint8(2..10) { return n + 1; }
pub fn write(s: str) -> void effects(io, panic) { io.print(bytes(s)); }"#,
    );
    p.put(
        "app.sloppy",
        r#"import levels;
struct Label { name: str, count: uint8(1..10) }
fn render(item: Label) -> str { return item.name + " " + text(item.count); }
fn show(n: uint8(1..9)) -> void effects(io, panic) {
    levels.write(render(new Label { name: "level", count: levels.next(n) }));
}"#,
    );
    for (test, code, message, chain) in [
        (
            "test missing effects(panic) { show(9); }",
            "E0201",
            "missing effect 'io' in 'missing'",
            r#"["missing","show","levels.write","std.io.print","std.io.stdout"]"#,
        ),
        (
            "test extra effects(io, args, panic) { show(1); }",
            "E0202",
            "unused effect 'args' in 'extra'",
            "[]",
        ),
        (
            "test outside effects(io, panic) { show(10); }",
            "E0101",
            "integer out of range 1..9",
            "[]",
        ),
    ] {
        p.put("app.test.sloppy", test);
        let out = p.cmd(&["check", "--json", "app.test.sloppy"]);
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        let json = String::from_utf8(out.stdout).unwrap();
        assert_eq!(json.matches(r#""code":"#).count(), 1, "{json}");
        for field in [
            format!(r#""code":"{code}""#),
            format!(r#""message":"{message}""#),
            format!(r#""chain":{chain}"#),
            r#""file":"app.test.sloppy""#.into(),
        ] {
            assert!(json.contains(&field), "{json}");
        }
    }
    p.put(
        "app.test.sloppy",
        r#"test labels effects(io, panic) {
    let item: Label = new Label { name: "level", count: levels.next(9) };
    assert(render(item) == "level 10");
    show(1);
}"#,
    );
    let out = p.cmd(&["test", "app.test.sloppy"]);
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn fixed_width_values_and_runtime_range_guards() {
    let p = Project::new();
    p.put(
        "limits.sloppy",
        r#"module limits;
pub type Level = int8(-2..2);
pub fn level(n: int8) -> Level effects(panic) {return Level(n);}
pub fn accept(n: uint8(1..10)) -> uint8 {return n;}
pub fn pass(n: uint8) -> uint8 effects(panic) {return accept(n);}
pub fn small(n: uint64) -> int64 effects(panic) {return int64(n);}
pub fn inc(n: uint64) -> uint64 effects(panic) {return n+1;}
pub fn negate(n: int8) -> int8 effects(panic) {return -n;}
pub fn half(n: int16) -> int16(1..10) effects(panic) {return n/2;}
pub fn rem(n: int32) -> int32 effects(panic) {return n % -1;}
pub fn previous(n: size) -> size effects(panic) {return n-1;}
pub fn append(n: byte) -> [byte(1..10)] effects(panic) {
    var xs: [byte(1..10)] = [];
    push(xs, n);
    return xs;
}
pub fn part(start: uint8, end: uint8) -> bytes effects(panic) {
    return slice("abc", start, end);
}
pub fn find(start: uint8) -> int64 effects(panic) {return find_byte("abc", 'a', start);}
pub fn table(n: int8) -> [int8(1..10)] effects(panic) {
    var a:[int8(1..10)] = [1];
    a[0] = n;
    return a;
}"#,
    );
    p.put(
        "app.sloppy",
        r#"import limits; import std.io;
fn main() -> uint8 effects(args, io, panic) {
    let max: uint64 = 18446744073709551615;
    for arg in args() {
        if arg == "negative" {return uint8(int8(limits.level(-3)));}
        if arg == "argument" {return limits.pass(11);}
        if arg == "convert" {return uint8(limits.small(max));}
        if arg == "add" {return uint8(limits.inc(max));}
        if arg == "negate" {return uint8(limits.negate(-128));}
        if arg == "return" {return uint8(limits.half(1));}
        if arg == "rem" {return uint8(limits.rem(-2147483648));}
        if arg == "store" {return uint8(limits.table(11)[0]);}
        if arg == "push" {return uint8(limits.append(0)[0]);}
        if arg == "size" {return uint8(limits.previous(0));}
        if arg == "order" {return uint8(len(limits.part(start:2, end:1)));}
        if arg == "end" {return uint8(len(limits.part(start:0, end:4)));}
        if arg == "find" {return uint8(limits.find(4));}
    }
    io.print(bytes(text(max) + " " + text(int64(-9223372036854775808))));
    io.print(bytes(" " + text(uint32(4294967295)) + " " + text(uint16(65535))));
    assert(limits.inc(max-1) == max);
    assert(limits.small(9223372036854775807) == 9223372036854775807);
    assert(int8(limits.level(-2)) == -2 && int8(limits.level(2)) == 2);
    assert(limits.pass(1) == 1 && limits.pass(10) == 10);
    assert(limits.half(20) == 10 && limits.table(1)[uint32(0)] == 1);
    assert(limits.negate(127) == -127 && limits.rem(1) == 0);
    assert(limits.previous(1) == 0 && limits.append(10)[0] == 10);
    assert(limits.part(start:3, end:3) == "" && limits.find(3) == -1);
    for i in max-1..max { assert(i+1 == max); }
    return 0;
}"#,
    );
    let out = p.cmd(&["fmt", "limits.sloppy"]);
    assert!(out.status.success(), "{out:?}");
    let formatted = fs::read_to_string(p.0.join("limits.sloppy")).unwrap();
    assert!(
        formatted.contains("type Level = int8(-2..2);"),
        "{formatted}"
    );
    assert!(p.cmd(&["fmt", "--check", "limits.sloppy"]).status.success());
    let out = p.cmd(&["inspect", "app.sloppy"]);
    assert!(out.status.success(), "{out:?}");
    let json = String::from_utf8(out.stdout).unwrap();
    for entry in [
        r#""base":"int8(-2..2)""#,
        r#""type":"uint8(1..10)""#,
        r#""return":"[int8(1..10)]""#,
    ] {
        assert!(json.contains(entry), "{json}");
    }

    let out = p.cmd(&["build", "app.sloppy", "-o", "program"]);
    assert!(out.status.success(), "{out:?}");
    let program = p.0.join("program");
    let out = Command::new(&program).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        out.stdout,
        b"18446744073709551615 -9223372036854775808 4294967295 65535"
    );
    for (arg, reason) in [
        ("negative", "integer out of range -2..2"),
        ("argument", "integer out of range 1..10"),
        ("convert", "integer out of range"),
        ("add", "integer overflow"),
        ("negate", "integer overflow"),
        ("return", "integer out of range 1..10"),
        ("rem", "integer overflow"),
        ("store", "integer out of range 1..10"),
        ("push", "integer out of range 1..10"),
        ("size", "integer overflow"),
        ("order", "slice out of bounds"),
        ("end", "slice out of bounds"),
        ("find", "start out of bounds"),
    ] {
        let out = Command::new(&program).arg(arg).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success() && err.contains("limits.sloppy:") && err.contains(reason),
            "{arg}: {out:?}"
        );
    }
}

#[cfg(unix)]
#[path = "cli/io.rs"]
mod io;
#[path = "cli/resources.rs"]
mod resources;
#[path = "cli/srg.rs"]
mod srg;

#[path = "cli/library.rs"]
mod library;

#[test]
fn collection_indices_preserve_argument_order_and_check_dynamic_bounds() {
    let p = Project::new();
    p.put(
        "indices.sloppy",
        r#"module indices;
pub fn at(data:bytes,i:$Index<data>)->byte {return data[i];}
pub fn last(i:$LastIndex<data>,data:bytes)->byte {return data[i];}
pub fn end(data:bytes)->$LastIndex<data> requires(len(data)>0){return len(data)-1;}"#,
    );
    let out = p.cmd(&["fmt", "indices.sloppy"]);
    assert!(out.status.success(), "{out:?}");
    let formatted = fs::read_to_string(p.0.join("indices.sloppy")).unwrap();
    assert!(formatted.contains("i: $Index<data>"), "{formatted}");
    assert!(formatted.contains("-> $LastIndex<data>"), "{formatted}");
    assert!(p
        .cmd(&["fmt", "--check", "indices.sloppy"])
        .status
        .success());
    p.put(
        "app.sloppy",
        r#"import indices;
import std.io;
fn value()->size effects(io,panic){ io.print("I"); return 1; }
fn data()->bytes effects(io,panic){ io.print("D"); return "xy"; }
fn main()->uint8 effects(args,io,panic){
    let xs:[bytes]=args();
    if len(xs)==0 {
        if indices.last(i:value(),data:data())!='y' {return 1;}
        if indices.at(data:data(),i:value())!='y' {return 2;}
        let s:bytes="abc";
        let n:$LastIndex<s>=indices.end(s);
        if indices.at(i:n,data:s)!='c' {return 3;}
        return 0;
    }
    let s:bytes=xs[0];
    if len(xs)==1 {return uint8(indices.last(data:s,i:0));}
    if len(xs)==2 {return uint8(indices.at(i:1,data:s));}
    let n:$LastIndex<s>=1;
    return uint8(s[n]);
}"#,
    );
    let out = p.cmd(&["inspect", "app.sloppy"]);
    assert!(out.status.success(), "{out:?}");
    let json = String::from_utf8(out.stdout).unwrap();
    assert!(json.contains(r#""type":"$Index<data>""#), "{json}");
    assert!(json.contains(r#""return":"$LastIndex<data>""#), "{json}");
    let out = p.cmd(&["build", "app.sloppy", "-o", "program"]);
    assert!(out.status.success(), "{out:?}");
    let program = p.0.join("program");
    let out = Command::new(&program).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, b"IDDI");
    for (args, expected) in [
        (vec!["a"], Some(97)),
        (vec![""], None),
        (vec!["ab"], None),
        (vec!["a", "x"], None),
        (vec!["ab", "x"], Some(98)),
        (vec!["abc", "x", "y"], None),
        (vec!["ab", "x", "y"], Some(98)),
    ] {
        let out = Command::new(&program).args(&args).output().unwrap();
        if let Some(code) = expected {
            assert_eq!(out.status.code(), Some(code), "{args:?}: {out:?}");
        } else {
            let err = String::from_utf8_lossy(&out.stderr);
            assert!(
                !out.status.success()
                    && err.contains("app.sloppy:")
                    && err.contains("integer out of range"),
                "{args:?}: {err}"
            );
        }
    }
}
