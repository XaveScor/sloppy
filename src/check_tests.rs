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
fn no_escaping_allocation_for_local_buffers_or_views() {
    check(
        r#"
            struct Pair { first: bytes, second: str }
            fn pick(p: Pair) -> bytes { return p.first; }
            fn wrap(s: str) -> str effects(allocate, escape) { return "[" + s + "]"; }
            fn view(s: str) -> bytes effects(allocate, panic) {
                let tmp: str = wrap(s);
                let pair: Pair = new Pair { second: tmp, first: slice(s, 0, 1) };
                return pick(pair);
            }
            fn overwrite() -> str effects(allocate) {
                var s: str = wrap("tmp");
                assert_len(s);
                s = "static";
                return s;
            }
            fn assert_len(s: str) -> void { if len(s) == 0 { return; } }
            fn break_once(b: bool) -> str effects(allocate) {
                var x: str = "before";
                var y: str = "before";
                while b { x = y; y = wrap("after"); assert_len(y); break; }
                return x;
            }
            fn measure() -> size effects(allocate) { return len(wrap("x")); }
        "#,
    )
    .unwrap();
    rejects(
        r#"fn f() -> size effects(allocate, escape) { return len(text(1)); }"#,
        "unused effect 'escape'",
    );
}

#[test]
fn escaping_allocations_through_calls_and_aggregates() {
    for src in [
        r#"fn f() -> str { return "a" + "b"; }"#,
        r#"fn id(s: str) -> str { return s; }
               fn f() -> str { return id(text(1)); }"#,
        r#"fn f() -> bytes effects(panic) { return slice(text(1), 0, 1); }"#,
        r#"struct S { x: [str] }
               fn f() -> S { return new S { x: [] }; }"#,
        r#"fn f(xs: [str]) -> [str] { var ys: [str] = xs; push(ys, "x"); return ys; }"#,
        r#"fn f() -> str effects(panic) { let xs: [str] = [text(1)]; return xs[0]; }"#,
        r#"fn f(s: str, b: bool) -> str {
                    var t: str = s;
                    if b { t = text(2); }
                    return t;
                }"#,
        r#"fn f(b: bool) -> str {
                    var x: str = "";
                    var y: str = "";
                    while b { x = y; y = text(1); continue; }
                    return x;
                }"#,
        r#"fn f(b: bool) -> str { var x: str = ""; while b { x = text(1); break; } return x; }"#,
        r#"fn f(path: bytes) -> bytes effects(fs) { let r: Read = read(path); if r.ok { return r.data; } return ""; }"#,
    ] {
        rejects(src, "missing effect 'escape'");
    }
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
    rejects(
        r#"
            fn f() -> str { return a(v: text(1), b: true); }
            fn a(v: str, b: bool) -> str { return c(v: v, b: b); }
            fn c(v: str, b: bool) -> str { if b { return v; } return a(v: v, b: true); }"#,
        "missing effect 'allocate' in 'f'",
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
        fn read_body(path: str) -> bytes effects(allocate, escape, fs) {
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
        fn clear(input:[int]) -> [int] effects(allocate,escape) {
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
        (
            r#"fn f()->size { return len(text(1)); }"#,
            "missing effect 'allocate'",
        ),
        (
            r#"fn f()->str effects(allocate) { return text(1); }"#,
            "missing effect 'escape'",
        ),
    ] {
        rejects(src, message);
    }
}
