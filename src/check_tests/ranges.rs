use super::{accepts, diagnostics, INTEGER_TYPES};

// Keep the operation identical and check both sides of the effect requirement.
#[track_caller]
fn needs_panic(src: &str) {
    assert_eq!(
        diagnostics(&src.replace("effects(panic)", "")),
        ["E0201 missing effect 'panic' in 'f'"],
        "{src}"
    );
    accepts(src);
}

#[test]
fn integer_conversions_depend_on_both_domains() {
    for (from, _, lo, hi) in INTEGER_TYPES {
        for (to, _, min, max) in INTEGER_TYPES {
            let implicit = format!("fn f(x: {from}) -> {to} {{ return x; }}");
            if from == to {
                accepts(&implicit);
            } else {
                assert_eq!(
                    diagnostics(&implicit),
                    [format!("E0100 expected {to}, got {from}")],
                    "{implicit}"
                );
            }

            let cast = format!("fn f(x: {from}) -> {to} effects(panic) {{ return {to}(x); }}");
            if lo < min || hi > max {
                needs_panic(&cast);
            } else {
                accepts(&cast.replace("effects(panic)", ""));
            }

            let overlap = format!("{from}({}..{})", lo.max(min), hi.min(max));
            accepts(&format!("fn f(x: {overlap}) -> {to} {{ return {to}(x); }}"));
            for outside in [min - 1, max + 1] {
                if (lo..=hi).contains(&outside) {
                    let src = format!(
                        "fn f(x: {from}({outside}..{outside})) -> {to} effects(panic) {{ return {to}(x); }}"
                    );
                    assert_eq!(
                        diagnostics(&src),
                        [format!("E0101 integer out of range {min}..{max}")],
                        "{src}"
                    );
                }
            }
        }
    }
}

#[test]
fn only_comparisons_allow_mixing_size_and_int64() {
    for (left, ..) in INTEGER_TYPES {
        for (right, ..) in INTEGER_TYPES {
            let params = format!("x: {left}, y: {right}");
            let sum = format!("fn f({params}) -> {left} effects(panic) {{ return x + y; }}");
            let cmp = format!("fn f({params}) -> bool {{ return x < y; }}");
            let mismatch = [format!("E0100 expected {left}, got {right}")];
            if left == right {
                needs_panic(&sum);
            } else {
                assert_eq!(diagnostics(&sum), mismatch, "{sum}");
            }
            if left == right || matches!((left, right), ("size", "int64") | ("int64", "size")) {
                accepts(&cmp);
            } else {
                assert_eq!(diagnostics(&cmp), mismatch, "{cmp}");
            }
        }
    }
}

#[test]
fn inclusive_bounds_apply_at_every_destination() {
    let declarations = "
        type Level = int8(1..3);
        struct Item { level: int8(1..3) }
        result Lookup { success { level: int8(1..3) } failure { code: int8(1..3) } }
        fn accept(n: int8(1..3)) -> int8 { return n; }
    ";
    for (result, body) in [
        ("int8(1..3)", "return x;"),
        ("int8", "return accept(x);"),
        ("int8", "let n: int8(1..3) = x; return n;"),
        (
            "int8",
            "var n: int8(1..3) = 2; if x != n { n = x; } return n;",
        ),
        ("Level", "return Level(x);"),
        ("Item", "return new Item { level: x };"),
        (
            "Item",
            "var v: Item = new Item { level: 2 }; if x != v.level { v.level = x; } return v;",
        ),
        ("Lookup", "return new Lookup.success { level: x };"),
        ("Lookup", "return new Lookup.failure { code: x };"),
        ("[int8(1..3)]", "return [1, x, 3];"),
        (
            "[int8(1..3)]",
            "var xs: [int8(1..3)] = [1]; xs[0] = x; return xs;",
        ),
        (
            "[int8(1..3)]",
            "var xs: [int8(1..3)] = []; push(xs, x); return xs;",
        ),
    ] {
        let source = |input: &str, effects: &str| {
            format!("{declarations} fn f(x: int8({input})) -> {result} {effects} {{ {body} }}")
        };
        for input in ["1..1", "1..3", "3..3"] {
            accepts(&source(input, ""));
        }
        for input in ["0..1", "3..4", "0..4"] {
            needs_panic(&source(input, "effects(panic)"));
        }
        for input in ["-1..0", "4..5"] {
            let src = source(input, "effects(panic)");
            assert_eq!(
                diagnostics(&src),
                ["E0101 integer out of range 1..3"],
                "{src}"
            );
        }
    }
}

#[test]
fn range_checks_do_not_convert_list_or_nominal_types() {
    for (src, error) in [
        (
            "fn f(xs: [int8]) -> [int8(1..3)] effects(panic) { return xs; }",
            "E0100 expected [int8(1..3)], got [int8]",
        ),
        (
            "type A = int8(1..3); type B = int8(1..3); fn f(x: A) -> B { return x; }",
            "E0100 expected B, got A",
        ),
        (
            "type A = int8(1..3); fn f(x: A) -> int16 { return int16(x); }",
            "E0100 invalid conversion from A to int16",
        ),
    ] {
        assert_eq!(diagnostics(src), [error], "{src}");
    }
    accepts("type A = int8(1..3); fn f(x: A) -> int16(1..3) { return int16(int8(x)); }");
}

#[test]
fn division_and_remainder_distinguish_impossible_and_guarded_paths() {
    for (ty, _, min, _) in INTEGER_TYPES {
        for op in ["/", "%"] {
            needs_panic(&format!(
                "fn f(d: {ty}) -> {ty} effects(panic) {{ return 2 {op} d; }}"
            ));
            accepts(&format!(
                "fn f(d: {ty}) -> {ty} requires(d != 0) {{ return 2 {op} d; }}"
            ));
            if min >= 0 {
                continue;
            }
            let src =
                format!("fn f(d: {ty}(-1..0)) -> {ty} effects(panic) {{ return {min} {op} d; }}");
            assert_eq!(
                diagnostics(&src),
                ["E0101 division by zero or integer overflow"],
                "{src}"
            );
            needs_panic(&src.replace("-1..0", "-1..1"));
            accepts(&format!(
                "fn f(x: {ty}, d: {ty}) -> {ty} {{
                    if d == 0 || d == -1 {{ return 0; }}
                    return x {op} d;
                }}"
            ));
        }
    }
}

#[test]
fn indices_exclude_the_end_but_slices_and_search_allow_it() {
    accepts(
        r#"
        fn last(i: uint8(0..2)) -> byte { return "abc"[i]; }
        fn empty() -> bytes { return slice("abc", 3, 3); }
        fn part(a: size(0..2), b: size(2..3)) -> bytes { return slice("abc", a, b); }
        fn search(i: int16(0..3)) -> int64 { return find_byte("abc", 'a', i); }
        fn consecutive(s: bytes) -> bool {
            for i in 1..len(s) { if s[i - 1] == s[i] { return true; } }
            return false;
        }
    "#,
    );
    for src in [
        r#"fn f(i: int8(-1..0)) -> byte effects(panic) { return "abc"[i]; }"#,
        r#"fn f(i: int8(2..3)) -> byte effects(panic) { return "abc"[i]; }"#,
        r#"fn f(i: int8(2..3)) -> bytes effects(panic) { return slice("abc", i, 2); }"#,
        r#"fn f(i: size(3..4)) -> bytes effects(panic) { return slice("abc", 0, i); }"#,
        r#"fn f(i: uint64(3..4)) -> int64 effects(panic) { return find_byte("abc", 'a', i); }"#,
    ] {
        needs_panic(src);
    }
    for (ty, expr) in [
        ("byte", r#""abc"[3]"#),
        ("byte", r#""abc"[-1]"#),
        ("byte", r#""abc"[uint64(18446744073709551615)]"#),
        ("bytes", r#"slice("abc", 2, 1)"#),
        ("bytes", r#"slice("abc", 0, 4)"#),
        ("int64", r#"find_byte("abc", 'a', 4)"#),
    ] {
        let src = format!("fn f() -> {ty} effects(panic) {{ return {expr}; }}");
        assert_eq!(diagnostics(&src), ["E0101 index out of bounds"], "{src}");
    }
}

#[test]
fn guards_narrow_only_while_their_evidence_holds() {
    accepts(
        r#"
        fn both(s: bytes, i: int64) -> bool {
            return i >= 0 && i < len(s) && s[i] == 0;
        }
        fn either(s: bytes, i: int64) -> bool {
            return i < 0 || i >= len(s) || s[i] == 0;
        }
        fn narrow(n: int16) -> uint8(1..3) {
            if n < 1 || n > 3 { return 1; }
            return uint8(n);
        }
        fn guarded(n: uint8) -> uint8 {
            var i: uint8 = n;
            while i < 255 { i = i + 1; }
            return i;
        }
    "#,
    );
    needs_panic(
        "fn f(repeat: bool) -> uint8 effects(panic) {
            var i: uint8 = 0;
            while repeat { i = i + 1; }
            return i;
        }",
    );
    needs_panic(
        "fn f(x: uint8, b: bool) -> uint8(0..2) effects(panic) {
            var n: uint8 = 1;
            if b { n = x; }
            return n;
        }",
    );
    needs_panic(
        "struct S { i: int8 }
        fn f(s: S, n: int8) -> int8(1..3) effects(panic) {
            var copy: S = s;
            if copy.i < 1 || copy.i > 3 { return 1; }
            copy.i = n;
            return copy.i;
        }",
    );
    for expr in ["false && 1 / 0 == 0", "true || 1 % 0 == 0"] {
        let src = format!("fn f() -> bool effects(panic) {{ return {expr}; }}");
        assert_eq!(diagnostics(&src), ["E0101 division by zero"], "{src}");
    }
}

#[test]
fn exit_code_checks_use_the_returned_range() {
    let source = |range: &str, effects: &str| {
        format!(
            "fn code() -> int16({range}) {{ return 255; }}
             fn main() -> int16 {effects} {{ return code(); }}"
        )
    };
    accepts(&source("0..255", ""));
    assert_eq!(
        diagnostics(&source("0..255", "effects(panic)")),
        ["E0202 unused effect 'panic' in 'main'"]
    );
    for range in ["-1..255", "0..256"] {
        assert_eq!(
            diagnostics(&source(range, "")),
            ["E0201 missing effect 'panic' in 'main'"]
        );
        accepts(&source(range, "effects(panic)"));
    }
    assert_eq!(
        diagnostics("fn main() -> uint16(256..300) effects(panic) { return 256; }"),
        ["E0101 exit code must be in 0..255"]
    );
}
