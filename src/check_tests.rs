use super::*;
use crate::parser;

fn check(src: &str) -> Result<String> {
    let mut program = Program::default();
    parser::parse(&mut program, "case.sloppy", src, false)?;
    compile(&program, false)
}

fn rejects(src: &str, message: &str) {
    let error = check(src).unwrap_err().to_string();
    assert!(
        error.starts_with("case.sloppy:") && error.contains(message),
        "{error}"
    );
}

#[test]
fn effects_propagate_across_recursive_calls() {
    rejects(
        r#"
            fn first(s: str) -> int { return second(s); }
            fn second(s: str) -> int effects(panic) {
                if len(s) == 0 { return first("a"); }
                return int(s[1]);
            }"#,
        "missing effect 'panic' in 'first'",
    );
    rejects("fn f() -> void effects(io) { f(); }", "unused effect 'io'");
}

#[test]
fn every_effect_is_checked() {
    for (source, msg) in [
        (
            "fn f(x: int) -> int { return 2 / x; }",
            "missing effect 'panic'",
        ),
        (
            "fn f() -> int { panic(\"stop\"); }",
            "missing effect 'panic'",
        ),
        (
            "fn f() -> size { return len(args()); }",
            "missing effect 'args'",
        ),
        (
            "fn f() -> bool { return stdin().ok; }",
            "missing effect 'io'",
        ),
        (
            "fn f() -> bool { return info(\".\").ok; }",
            "missing effect 'fs'",
        ),
        (
            "fn f() -> void effects(panic) { print(\"hi\"); }",
            "missing effect 'io'",
        ),
        ("fn f() -> void effects(io, io) {}", "duplicate effect 'io'"),
        (
            "fn f() -> void effects(network) {}",
            "unknown effect 'network'",
        ),
    ] {
        rejects(source, msg);
    }
}

#[test]
fn loop_bindings_and_control_stay_inside_the_loop() {
    check(
        r#"
            fn first_positive(rows: [[int]]) -> int {
                for row in rows {
                    for x in row {
                        if x <= 0 { continue; }
                        return x;
                    }
                    if len(row) == 0 { break; }
                }
                let x: int = 0;
                return x;
            }
        "#,
    )
    .unwrap();
    rejects(
        "fn f(xs: [int]) -> int { for x in xs { if x > 0 { break; } } return x; }",
        "unknown variable 'x'",
    );
    rejects(
        "fn f(b: bool) -> void { while b { break; } if b { continue; } }",
        "outside a loop",
    );
}

#[test]
fn type_and_control_flow_errors() {
    for (source, msg) in [
        ("fn f() -> int { return true; }", "expected int, got bool"),
        ("fn f() -> int { if true { return 1; } }", "without return"),
        ("fn f() -> void { if 1 {} }", "expected bool"),
        ("fn f(a: int, a: int) -> void {}", "duplicate binding"),
        ("fn f(a: int) -> void { a = 1; }", "immutable"),
        (
            "fn f() -> void { let a: [int] = []; push(a, 1); }",
            "immutable",
        ),
        (
            "fn f() -> void { var x: int = 0; x = true; }",
            "expected int",
        ),
        ("fn f() -> void { let a: [int] = [false]; }", "expected int"),
        ("fn f() -> void { let a: void = f(); }", "void is only"),
        ("fn f() -> void { return; f(); }", "unreachable"),
        ("fn f() -> void { continue; }", "outside a loop"),
        ("fn f() -> void { unknown(); }", "unknown function"),
        ("fn f() -> void { text(1); }", "expected void"),
        ("fn main() -> void {}", "expected fn main"),
        ("struct S { s: [S] }", "recursive"),
        ("struct A { b: B } struct B { a: [[A]] }", "recursive"),
        (
            "struct S { n: int } fn f() -> S { return new S {}; }",
            "missing field",
        ),
        (
            "struct S { n: int } fn f(s: S) -> int { return s.x; }",
            "no field",
        ),
        ("fn f(s: Typo) -> int { return 1; }", "unknown type"),
        ("fn f() -> int { return 'ab'; }", "one byte"),
        ("fn f() -> str { return \"abc; }", "unterminated"),
        ("fn f() -> int { return 1 }", "expected ';'"),
        ("test test_in_source {}", "adjacent .test.sloppy"),
    ] {
        rejects(source, msg);
    }
}

#[test]
fn result_fields_require_evidence_on_every_path() {
    check(
        r#"
        result Fetch { success { body: bytes } failure { why: str } }
        fn fetch(ok: bool) -> Fetch {
            if ok { return new Fetch.success { body: "ok" }; }
            return new Fetch.failure { why: "failed" };
        }
        fn unwrap(r: Fetch) -> bytes effects(panic) {
            if !r.ok { panic(r.why); }
            return r.body;
        }
        fn run() -> bool {
            let r: Fetch = fetch(true);
            return r.ok && r.body == "ok";
        }
        fn read_body(path: str) -> bytes effects(fs) {
            let r: Read = read(path);
            if r.ok == false { return ""; }
            return r.data;
        }
    "#,
    )
    .unwrap();
    for (src, message) in [
        (
            r#"fn f() -> bytes { return read("a").data; }"#,
            "unchecked result field",
        ),
        (
            r#"fn f() -> bool { let r: Read = read("x"); return r.ok && r.error == ""; }"#,
            "unchecked result field",
        ),
        (
            r#"fn f() -> void { let r: Read = read("x"); }"#,
            "unchecked result",
        ),
        (
            r#"fn f(r: Read, early: bool) -> bool { if early { return false; } return r.ok; }"#,
            "unchecked result",
        ),
        (
            r#"fn f(r: Read) -> bool { return false && r.ok; }"#,
            "unchecked result",
        ),
        (
            r#"fn f() -> Read { return new Read {ok: true, data: "", error: "x"}; }"#,
            "result construction",
        ),
        (
            r#"fn f() -> Read { return new Read.success {data:"",error:"x"}; }"#,
            "result branch",
        ),
        (
            r#"fn f() -> bool { var r: Read = stdin(); r.ok = true; return r.ok; }"#,
            "immutable",
        ),
        (
            r#"fn f(r: Read, b: bool) -> bytes { if b { assert(r.ok); } return r.data; }"#,
            "unchecked result field",
        ),
        (r#"struct S { lost: Read }"#, "check the result"),
    ] {
        rejects(src, message);
    }
}

#[test]
fn constants_ranges_and_guard_invalidation() {
    check(
        r#"
        fn neg() -> int { return -(1) + 1 * 2; }
        fn head(s: str) -> byte { if len(s) == 0 { return 0; } return s[0]; }
        fn get(xs: [int], i: int) -> int {
            if i < 0 || i >= len(xs) { return 0; }
            return xs[i];
        }
        fn all(xs: [int]) -> bool {
            for i in 0..len(xs) { if xs[i] == 0 { return false; } }
            return true;
        }
        fn clear(input:[int]) -> [int] {
            var xs:[int]=input;
            for i in 0..len(xs) {xs[i]=0;}
            return xs;
        }
        fn indexed(s: bytes) -> bool {
            for i, b in s { if s[i] != b { return false; } }
            return true;
        }
        fn fold(c: byte) -> byte { if c <= 223 { return c + 32; } return c; }
    "#,
    )
    .unwrap();
    for (src, message) in [
        ("fn f() -> int { return 1 / (3 - 3); }", "division by zero"),
        (
            "fn f() -> int { return 9223372036854775807 + 1; }",
            "integer overflow",
        ),
        (
            "fn f() -> int { return -(-9223372036854775808); }",
            "out of range",
        ),
        ("fn main() -> int { return 256; }", "exit code"),
        ("fn main() -> int { return -1; }", "exit code"),
        (
            r#"fn f() -> byte { return "x"[1]; }"#,
            "index out of bounds",
        ),
        (
            "fn f() -> int { let xs: [int] = [1]; return xs[-1]; }",
            "index out of bounds",
        ),
        (
            "fn f() -> int { let xs: [int] = [1]; return xs[1]; }",
            "index out of bounds",
        ),
        ("fn f() -> byte { return 255 + 1; }", "integer overflow"),
        ("fn f() -> size { return -1; }", "out of range"),
        ("fn f() -> void { if 1 > 2 { return; } }", "always false"),
        ("fn f() -> void { while false {} }", "always false"),
        ("fn f() -> void effects() {}", "empty effects"),
        (
            r#"fn f(xs:[int], k:int) -> int {
            var i:int=0; if i < len(xs) { i=k; return xs[i]; } return 0;
        }"#,
            "missing effect 'panic'",
        ),
        (
            r#"fn f(xs:[int], other:[int]) -> int {
            var ys:[int]=xs; for i in 0..len(ys) { ys=other; return ys[i]; } return 0;
        }"#,
            "missing effect 'panic'",
        ),
    ] {
        rejects(src, message);
    }
}

#[test]
fn contracts_are_checked_at_entry_return_and_call() {
    check(
        r#"
        fn maximum(a:int, b:int) -> int
            ensures(result >= a) ensures(result >= b)
            ensures(result == a || result == b) {
            if a > b { return a; }
            return b;
        }
        fn at(xs: [int], i: int) -> int requires(i >= 0) requires(i < len(xs)) {
            return xs[i];
        }
        fn start(xs:[int]) -> int {
            if len(xs)==0 { return 0; }
            return at(i:0,xs:xs);
        }
        fn checked(xs:[int],n:int) -> int effects(panic) {
            return at(xs:xs,i:n);
        }
        fn positive(x:int) -> int effects(panic) ensures(result > 0) { return x; }
        fn narrow(n:int) -> size effects(panic) {
            let i:int=positive(n);
            return size(i);
        }
    "#,
    )
    .unwrap();
    rejects(
        "fn f() -> int ensures(result > 0) { return 0; }",
        "postcondition is false",
    );
    rejects(
        "fn f(x:int) -> int requires(x>0) {return x;} fn g()->int{return f(0);}",
        "precondition",
    );
    rejects(
        "fn f() -> bool requires(piped()) { return true; }",
        "contracts allow",
    );
    rejects(
        "fn f(x:int) -> int ensures(result > 0) {return x;}",
        "missing effect 'panic'",
    );
    rejects(
        "fn f(x:int) -> int requires(x>0) {return x;} fn g(x:int)->int{return f(x);}",
        "missing effect 'panic'",
    );
}

#[test]
fn strict_types_arguments_and_liveness() {
    check(
        r#"
        type UserId = int;
        fn same(a:UserId,b:UserId) -> bool { return a==b; }
        fn f() -> bool { return same(b:UserId(3),a:UserId(3)); }
        fn unwrap(id:UserId) -> int { return int(id); }
        fn to_bytes(s:str) -> bytes { return bytes(s); }
        fn sum(x:int,b:bool) -> int effects(panic) {
            var n:int=x;
            while b { n=n+1; if n>10 {break;} continue; }
            return n;
        }
    "#,
    )
    .unwrap();
    for (src, message) in [
        ("fn f(n: int) -> int { return 1; }", "unused parameter"),
        ("fn f() -> void { let n:int=1; }", "unused binding"),
        ("fn f() -> int { var n:int=1; return n; }", "never modified"),
        (
            "fn f() -> int { var n:int=1; n=2; return n; }",
            "unread initial value",
        ),
        (
            "fn f(x:int) -> int { var y:int=x; y=y+1; y=2; return y; }",
            "unread assignment",
        ),
        (
            "fn f(a:int,b:int)->int{return a;} fn g()->int{return f(1,2);}",
            "named arguments",
        ),
        (
            "fn f(a:int,b:int)->int{return a;} fn g()->int{return f(a:1,a:2);}",
            "duplicate argument",
        ),
        (
            "fn f(a:int,b:int)->int{return a;} fn g()->int{return f(a:1,x:2);}",
            "unknown argument",
        ),
        (
            "type User = int; type Order = int; fn f(u: User) -> Order {return u;}",
            "expected Order",
        ),
        (
            "type User = int; fn f() -> User { return 1; }",
            "expected User",
        ),
        ("fn f(x:size) -> int { return x; }", "expected int"),
        ("fn f(x:byte) -> int { return x; }", "expected int"),
        (r#"fn f()->str {return "\xff";}"#, "invalid UTF-8"),
        (r#"fn f()->str {return b"valid";}"#, "expected str"),
        (r#"fn f()->byte { return byte(256); }"#, "out of range"),
    ] {
        rejects(src, message);
    }
}
