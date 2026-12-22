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
            fn first(s: str) -> int64 { return second(s); }
            fn second(s: str) -> int64 effects(panic) {
                if len(s) == 0 { return first("a"); }
                return int64(s[1]);
            }"#,
        "missing effect 'panic' in 'first'",
    );
    rejects("fn f() -> void effects(io) { f(); }", "unused effect 'io'");
}

#[test]
fn every_effect_is_checked() {
    for (source, msg) in [
        (
            "fn f(x: int64) -> int64 { return 2 / x; }",
            "missing effect 'panic'",
        ),
        (
            "fn f() -> int64 { panic(\"stop\"); }",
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
            fn first_positive(rows: [[int64]]) -> int64 {
                for row in rows {
                    for x in row {
                        if x <= 0 { continue; }
                        return x;
                    }
                    if len(row) == 0 { break; }
                }
                let x: int64 = 0;
                return x;
            }
        "#,
    )
    .unwrap();
    rejects(
        "fn f(xs: [int64]) -> int64 { for x in xs { if x > 0 { break; } } return x; }",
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
        (
            "fn f() -> int64 { return true; }",
            "expected int64, got bool",
        ),
        (
            "fn f() -> int64 { if true { return 1; } }",
            "without return",
        ),
        ("fn f() -> void { if 1 {} }", "expected bool"),
        ("fn f(a: int64, a: int64) -> void {}", "duplicate binding"),
        ("fn f(a: int64) -> void { a = 1; }", "immutable"),
        (
            "fn f() -> void { let a: [int64] = []; push(a, 1); }",
            "immutable",
        ),
        (
            "fn f() -> void { var x: int64 = 0; x = true; }",
            "expected int64",
        ),
        (
            "fn f() -> void { let a: [int64] = [false]; }",
            "expected int64",
        ),
        ("fn f() -> void { let a: void = f(); }", "void is only"),
        ("fn f() -> void { return; f(); }", "unreachable"),
        ("fn f() -> void { continue; }", "outside a loop"),
        ("fn f() -> void { unknown(); }", "unknown function"),
        ("fn f() -> void { text(1); }", "expected void"),
        ("fn main() -> void {}", "expected fn main"),
        ("struct S { s: [S] }", "recursive"),
        ("struct A { b: B } struct B { a: [[A]] }", "recursive"),
        (
            "struct S { n: int64 } fn f() -> S { return new S {}; }",
            "missing field",
        ),
        (
            "struct S { n: int64 } fn f(s: S) -> int64 { return s.x; }",
            "no field",
        ),
        ("fn f(s: Typo) -> int64 { return 1; }", "unknown type"),
        ("fn f() -> int64 { return 'ab'; }", "one byte"),
        ("fn f() -> str { return \"abc; }", "unterminated"),
        ("fn f() -> int64 { return 1 }", "expected ';'"),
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
        fn neg() -> int64 { return -(1) + 1 * 2; }
        fn head(s: str) -> byte { if len(s) == 0 { return 0; } return s[0]; }
        fn get(xs: [int64], i: int64) -> int64 {
            if i < 0 || i >= len(xs) { return 0; }
            return xs[i];
        }
        fn all(xs: [int64]) -> bool {
            for i in 0..len(xs) { if xs[i] == 0 { return false; } }
            return true;
        }
        fn clear(input:[int64]) -> [int64] {
            var xs:[int64]=input;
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
        (
            "fn f() -> int64 { return 1 / (3 - 3); }",
            "division by zero",
        ),
        (
            "fn f() -> int64 { return 9223372036854775807 + 1; }",
            "integer overflow",
        ),
        (
            "fn f() -> int64 { return -(-9223372036854775808); }",
            "out of range",
        ),
        ("fn main() -> int64 { return 256; }", "exit code"),
        ("fn main() -> int64 { return -1; }", "exit code"),
        (
            r#"fn f() -> byte { return "x"[1]; }"#,
            "index out of bounds",
        ),
        (
            "fn f() -> int64 { let xs: [int64] = [1]; return xs[-1]; }",
            "index out of bounds",
        ),
        (
            "fn f() -> int64 { let xs: [int64] = [1]; return xs[1]; }",
            "index out of bounds",
        ),
        ("fn f() -> byte { return 255 + 1; }", "integer overflow"),
        ("fn f() -> size { return -1; }", "out of range"),
        ("fn f() -> void { if 1 > 2 { return; } }", "always false"),
        ("fn f() -> void { while false {} }", "always false"),
        ("fn f() -> void effects() {}", "empty effects"),
        (
            r#"fn f(xs:[int64], k:int64) -> int64 {
            var i:int64=0; if i < len(xs) { i=k; return xs[i]; } return 0;
        }"#,
            "missing effect 'panic'",
        ),
        (
            r#"fn f(xs:[int64], other:[int64]) -> int64 {
            var ys:[int64]=xs; for i in 0..len(ys) { ys=other; return ys[i]; } return 0;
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
        fn maximum(a:int64, b:int64) -> int64
            ensures(result >= a) ensures(result >= b)
            ensures(result == a || result == b) {
            if a > b { return a; }
            return b;
        }
        fn at(xs: [int64], i: int64) -> int64 requires(i >= 0) requires(i < len(xs)) {
            return xs[i];
        }
        fn start(xs:[int64]) -> int64 {
            if len(xs)==0 { return 0; }
            return at(i:0,xs:xs);
        }
        fn checked(xs:[int64],n:int64) -> int64 effects(panic) {
            return at(xs:xs,i:n);
        }
        fn positive(x:int64) -> int64 effects(panic) ensures(result > 0) { return x; }
        fn narrow(n:int64) -> size effects(panic) {
            let i:int64=positive(n);
            return size(i);
        }
    "#,
    )
    .unwrap();
    rejects(
        "fn f() -> int64 ensures(result > 0) { return 0; }",
        "postcondition is false",
    );
    rejects(
        "fn f(x:int64) -> int64 requires(x>0) {return x;} fn g()->int64{return f(0);}",
        "precondition",
    );
    rejects(
        "fn f() -> bool requires(piped()) { return true; }",
        "contracts allow",
    );
    rejects(
        "fn f(x:int64) -> int64 ensures(result > 0) {return x;}",
        "missing effect 'panic'",
    );
    rejects(
        "fn f(x:int64) -> int64 requires(x>0) {return x;} fn g(x:int64)->int64{return f(x);}",
        "missing effect 'panic'",
    );
}

#[test]
fn strict_types_arguments_and_liveness() {
    check(
        r#"
        type UserId = int64;
        fn same(a:UserId,b:UserId) -> bool { return a==b; }
        fn f() -> bool { return same(b:UserId(3),a:UserId(3)); }
        fn unwrap(id:UserId) -> int64 { return int64(id); }
        fn to_bytes(s:str) -> bytes { return bytes(s); }
        fn sum(x:int64,b:bool) -> int64 effects(panic) {
            var n:int64=x;
            while b { n=n+1; if n>10 {break;} continue; }
            return n;
        }
    "#,
    )
    .unwrap();
    for (src, message) in [
        ("fn f(n: int64) -> int64 { return 1; }", "unused parameter"),
        ("fn f() -> void { let n:int64=1; }", "unused binding"),
        (
            "fn f() -> int64 { var n:int64=1; return n; }",
            "never modified",
        ),
        (
            "fn f() -> int64 { var n:int64=1; n=2; return n; }",
            "unread initial value",
        ),
        (
            "fn f(x:int64) -> int64 { var y:int64=x; y=y+1; y=2; return y; }",
            "unread assignment",
        ),
        (
            "fn f(a:int64,b:int64)->int64{return a;} fn g()->int64{return f(1,2);}",
            "named arguments",
        ),
        (
            "fn f(a:int64,b:int64)->int64{return a;} fn g()->int64{return f(a:1,a:2);}",
            "duplicate argument",
        ),
        (
            "fn f(a:int64,b:int64)->int64{return a;} fn g()->int64{return f(a:1,x:2);}",
            "unknown argument",
        ),
        (
            "type User = int64; type Order = int64; fn f(u: User) -> Order {return u;}",
            "expected Order",
        ),
        (
            "type User = int64; fn f() -> User { return 1; }",
            "expected User",
        ),
        ("fn f(x:size) -> int64 { return x; }", "expected int64"),
        ("fn f(x:byte) -> int64 { return x; }", "expected int64"),
        (r#"fn f()->str {return "\xff";}"#, "invalid UTF-8"),
        (r#"fn f()->str {return b"valid";}"#, "expected str"),
        (r#"fn f()->byte { return byte(256); }"#, "out of range"),
    ] {
        rejects(src, message);
    }
}

#[test]
fn integer_widths_control_storage_literals_and_overflow() {
    for (name, rust, lo, hi) in [
        ("int8", "i8", -128i128, 127i128),
        ("int16", "i16", -32768, 32767),
        ("int32", "i32", -2147483648, 2147483647),
        ("int64", "i64", -9223372036854775808, 9223372036854775807),
        ("uint8", "u8", 0, 255),
        ("uint16", "u16", 0, 65535),
        ("uint32", "u32", 0, 4294967295),
        ("uint64", "u64", 0, 18446744073709551615),
    ] {
        let code = check(&format!(
            "struct Pair {{ field: {name}({lo}..{hi}) }}
             fn limits() -> [{name}] {{ return [{lo}, {hi}]; }}
             fn identity(n: {name}) -> {name} {{ return n; }}"
        ))
        .unwrap();
        assert!(code.contains(&format!("m_field: {rust},")));
        assert!(code.contains(&format!("fn f_identity(v_n: {rust},) -> {rust}")));
        assert!(code.contains(&format!("fn f_limits() -> Rc<Vec<{rust}>>")));
        for bad in [lo - 1, hi + 1] {
            rejects(
                &format!("fn f() -> {name} {{ return {bad}; }}"),
                "out of range",
            );
            rejects(&format!("type Bad = {name}({bad}..{bad});"), "out of range");
        }
        for expr in [
            format!("{lo} - 1"),
            format!("{hi} + 1"),
            format!("{hi} * {hi}"),
        ] {
            rejects(
                &format!("fn f() -> {name} {{ return {expr}; }}"),
                "integer overflow",
            );
        }
        if lo < 0 {
            for op in ["/", "%"] {
                rejects(
                    &format!("fn f() -> {name} {{ return {lo} {op} -1; }}"),
                    "integer overflow",
                );
            }
        }
    }
}

#[test]
fn integer_kinds_and_type_ranges_are_strict() {
    for (src, msg) in [
        ("fn f() -> int { return 1; }", "unknown type 'int'"),
        ("fn f() -> uint { return 1; }", "unknown type 'uint'"),
        (
            "fn f() -> int64 { return int(1); }",
            "unknown function 'int'",
        ),
        ("fn f() -> int24 { return 1; }", "unknown type 'int24'"),
        ("fn f(x: int8) -> int16 { return x; }", "expected int16"),
        ("fn f(x: uint8) -> uint8 { return -x; }", "signed integer"),
        (
            "fn f(x: int8) -> bool { return x == uint8(1); }",
            "expected int8",
        ),
        (
            "fn f(x: uint64) -> uint64 { return x + uint32(1); }",
            "expected uint64",
        ),
        (
            "fn f() -> int8 { return int8(uint64(18446744073709551615)); }",
            "out of range",
        ),
        (
            "fn f() -> uint64 { return uint64(int8(-1)); }",
            "out of range",
        ),
        ("type T = int8(10..1);", "lower bound"),
        ("type T = int8(1..);", "integer literal"),
        ("type T = int8(x..2);", "integer literal"),
        ("type T = int8(1..2+1);", "expected ')'"),
        ("type T = bool(1..2);", "expected ';'"),
        ("fn f() -> int8(1..10) { return 0; }", "out of range"),
        ("fn f() -> int8(1..10) { return 5 + 6; }", "out of range"),
        (
            "type T = int8(1..10); fn f() -> int8(1..5) {return int8(T(8));}",
            "out of range",
        ),
        (
            "fn f(x:int8(-9..0)) -> int8(1..10) effects(panic) {return x;}",
            "out of range",
        ),
        (
            "fn f() -> [uint16(2..3)] { return [2, 4]; }",
            "out of range",
        ),
        (
            "fn f() -> void { var a:[uint8(2..3)]=[]; push(a, 1); }",
            "out of range",
        ),
        (
            "fn f() -> void { var a:[int8(-2..2)]=[0]; a[0]=3; }",
            "out of range",
        ),
        (
            "struct S {n:int8(1..10)} fn f()->S{return new S {n:0};}",
            "out of range",
        ),
        (
            "type T = int8(1..10); fn f() -> T {return T(11);}",
            "out of range",
        ),
        (
            "fn f(x:uint32(1..10))->uint32{return x;} fn g()->uint32{return f(11);}",
            "out of range",
        ),
        (
            "fn f(x:int8(1..10)) -> bool {return x < 128;}",
            "out of range",
        ),
        (
            "fn f(x:uint64(1..10)) -> uint64 { if x == 0 {return 0;} return x; }",
            "always false",
        ),
    ] {
        rejects(src, msg);
    }
}

#[test]
fn ranges_prove_arithmetic_conversions_indices_and_calls() {
    check(
        r#"
        type Rating = int8(1..10);
        struct Pair { index: uint16(0..1), scores: [int8(1..10)] }
        fn pick(p: Pair) -> byte { return "xy"[p.index]; }
        fn index() -> uint8(0..1) { return 1; }
        fn lookup() -> byte { return "xy"[index()]; }
        fn reverse(i: uint8(0..2)) -> byte { return "abc"[2 - i]; }
        fn post(n: int8(1..10)) -> int8 ensures(result > 0) { return n * 2; }
        fn pre(n: int8) -> int8 requires(n > 0) { return n; }
        fn positive(n: int8(1..10)) -> int8 { return pre(n * 2); }
        fn divide(a: int8, b: int8) -> int8 requires(b != 0) requires(b != -1) {
            return a / b;
        }
        fn point() -> int8(-5..-5) { return -5; }
        fn invert(n: int8(-10..-1)) -> int8(1..10) { return -n; }
        fn increase(n: int8(1..10)) -> int8(1..10) {
            if n == 10 { return 1; }
            return n + 1;
        }
        fn next(n: int8(1..9)) -> Rating { return Rating(n + 1); }
        fn get(r: Rating) -> int8(1..10) { return int8(r); }
        fn floor(x: int8, y: int8) -> int8 {
            if x < y { return x + 1; }
            return y;
        }
        fn product(x: int16(-10..10), y: int16(1..3)) -> int8(-30..30) {
            return int8(x * y);
        }
        fn clip(n: uint64) -> uint8(1..10) {
            if n < 1 || n > 10 { return 1; }
            return uint8(n);
        }
        fn high(n: uint64(9223372036854775808..18446744073709551615)) -> uint64 {
            if n == 18446744073709551615 { return n; }
            return n + 1;
        }
        fn scale(n: uint16(1..10)) -> uint16(10..100) { return 100 / n; }
        fn digit(n: uint32) -> uint32(0..9) { return n % 10; }
        fn forward(x: int8) -> int8 requires(x >= 1) requires(x <= 10) {
            return increase(x);
        }
        fn use_range(xs: [int8(1..10)]) -> bool {
            for x in xs { if increase(x) == 1 {return true;} }
            return false;
        }
    "#,
    )
    .unwrap();

    for src in [
        "fn f(n: int16) -> int8 { return int8(n); }",
        "fn f(n: uint64) -> int64 { return int64(n); }",
        "fn f(n: int8) -> int8 { return -n; }",
        "fn f(n: int8) -> int8 { return n / -1; }",
        "fn f(n: uint64) -> uint64 { return n * n; }",
        "fn f(n: int8) -> int8(1..10) { return n; }",
        "fn f(n: int8(1..10)) -> int8(1..10) { return n + 1; }",
        "fn f(n: int8(1..10))->int8{return n;} fn g(n:int8)->int8{return f(n);}",
        "type T = int8(1..10); fn f(n:int8)->T { return T(n); }",
        "fn f(x:int8) -> int8(1..10) { var n:int8=1; if x>0 {n=x;} return n; }",
    ] {
        rejects(src, "missing effect 'panic'");
    }
}
