use super::Project;

#[test]
fn tuple_and_result_suites() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_sloppy"))
        .args(["test", "tests/results"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn group_runs_in_order_and_cleans_up_before_matching() {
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
fn open(n:int32)->Result<Ticket,Failed> {
    log(n);
    if n==2 {return err(new Failed{});}
    return new Ticket{id:n};
}
fn main()->uint8 {
    let (a,b,c)=try (open(1),open(2),open(3)) match {
        ((_:Success),(_:Failed),(_:Success))=>{log(4);return 0;},
        _=>return 1,
    };
    release(move a);
    release(move b);
    release(move c);
    return 2;
}
"#,
    );
    for backend in ["rust", "llvm"] {
        let out = p.cmd(&["run", "app.sloppy", "--backend", backend]);
        assert!(out.status.success(), "{backend} {out:?}");
        assert_eq!(out.stdout, b"123314");
    }
}

#[test]
fn result_rules_are_checked_before_codegen() {
    let p = Project::new();
    for (body, msg) in [
        ("f();", "requires try"),
        ("try (f(),f());", "requires match"),
        ("try (try f(),f()) match {_=>return};", "nested try"),
        ("try g(try f());", "nested try"),
        ("try (f(),g(try f())) match {_=>return};", "nested try"),
        (
            "try (f(),g(match true {true=>return, false=>0})) match {_=>return};",
            "cannot exit",
        ),
        (
            "try (f(),g(0)) match {((_:A),_)=>return,(_,(_:A))=>return};",
            "expected void",
        ),
        ("try (f(),f()) match {((_:A),_)=>return};", "non-exhaustive"),
        (
            "try (f(),f()) match {((_:Success),(_:Success))=>return,_=>return};",
            "unreachable",
        ),
        (
            "try (f(),f()) match {(_,_)=>return,((_:A),_)=>return};",
            "unreachable",
        ),
        ("try (f(),f()) match {(_,_,_)=>return};", "arity"),
        ("let (x,y,z)=(1,2);", "arity"),
        ("let a:Result<int32,A>=f();", "Result"),
        ("let n:int32=try f() match {(_:A)=>false};", "expected"),
        ("try {f();} catch {(_:A){return;}}", "E0001"),
        ("match true {(_:A){return;}}", "E0001"),
    ] {
        let source = format!(
            r#"
struct A {{}}
fn f() -> Result<int32, A> {{ return err(new A {{}}); }}
fn g(n: int32) -> Result<void, A> {{ if n == 0 {{ return err(new A {{}}); }} }}
fn run() -> void {{ {body} }}
"#
        );
        p.put("app.sloppy", &source);
        let out = p.cmd(&["check", "app.sloppy"]);
        assert!(
            !out.status.success() && String::from_utf8_lossy(&out.stderr).contains(msg),
            "{body}: {out:?}"
        );
    }
}
