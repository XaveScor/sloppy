use super::{accepts, diagnostics};

#[test]
fn operations_require_exactly_their_effects() {
    // Each effect is paired with the shortest path from f to its source.
    type Requirement = (&'static str, &'static str);
    let args = ("args", "");
    let panic = ("panic", "");
    let read = ("io", "std.fs.read -> std.fs.open_read");
    let print = ("panic", "std.io.print");
    let cases: &[(&str, &str, &[Requirement])] = &[
        ("[bytes]", "return args();", &[args]),
        ("fs.Read", r#"return fs.read("a");"#, &[read]),
        (
            "fs.Info",
            r#"return fs.info(".");"#,
            &[("io", "std.fs.info")],
        ),
        (
            "fs.Directory",
            r#"return fs.list_dir(".");"#,
            &[("io", "std.fs.list_dir")],
        ),
        (
            "io.Input",
            "return io.stdin();",
            &[("io", "std.io.stdin -> std.io.read_chunk")],
        ),
        (
            "io.ReadChunk",
            "return io.read_chunk(1);",
            &[("io", "std.io.read_chunk")],
        ),
        ("bool", "return io.piped();", &[("io", "std.io.piped")]),
        (
            "io.Write",
            r#"return io.stdout("out");"#,
            &[("io", "std.io.stdout")],
        ),
        (
            "io.Write",
            r#"return io.stderr("err");"#,
            &[("io", "std.io.stderr")],
        ),
        (
            "void",
            r#"io.print("out");"#,
            &[("io", "std.io.print -> std.io.stdout"), print],
        ),
        (
            "void",
            r#"io.eprint(b"err");"#,
            &[
                ("io", "std.io.eprint -> std.io.stderr"),
                ("panic", "std.io.eprint"),
            ],
        ),
        ("void", "assert(true);", &[panic]),
        ("int64", r#"panic("stop");"#, &[panic]),
        ("Decode", r#"return utf8(bytes(lower("ABC")));"#, &[]),
        (
            "bool",
            r#"return contains_byte(slice("abc", 0, 3), 'b');"#,
            &[],
        ),
        ("int64", r#"return find_byte("abc", 'b', 0);"#, &[]),
        (
            "[byte]",
            "var xs: [byte] = []; push(xs, 1); return xs;",
            &[],
        ),
        (
            "void",
            r#"if fs.read("a").ok { io.print(bytes(text(len(args())))); }"#,
            &[args, read, print],
        ),
    ];
    let effects = ["panic", "io", "args"];
    for &(result, body, required) in cases {
        for mask in 0..1 << effects.len() {
            let mut declared = Vec::new();
            let mut expected = Vec::new();
            for (i, effect) in effects.iter().enumerate() {
                let present = mask & (1 << i) != 0;
                if present {
                    declared.push(*effect);
                }
                let path = required.iter().find(|(name, _)| name == effect);
                match (present, path) {
                    (false, Some((_, path))) => {
                        let mut message = format!("E0201 missing effect '{effect}' in 'f'");
                        if !path.is_empty() {
                            message.push_str(&format!(" via f -> {path}"));
                        }
                        expected.push(message);
                    }
                    (true, None) => expected.push(format!("E0202 unused effect '{effect}' in 'f'")),
                    _ => {}
                }
            }
            let clause = if declared.is_empty() {
                String::new()
            } else {
                format!("effects({})", declared.join(", "))
            };
            let mut header = String::new();
            for module in ["fs", "io"] {
                if body.contains(&format!("{module}.")) {
                    header.push_str(&format!("import std.{module};"));
                }
            }
            let src = format!("{header} fn f() -> {result} {clause} {{ {body} }}");
            expected.sort();
            assert_eq!(diagnostics(&src), expected, "{src}");
        }
    }
}

#[test]
fn invalid_effect_clauses_are_rejected_before_inference() {
    for (clause, error) in [
        ("", "E0202 empty effects clause"),
        ("io, panic, io", "E0202 duplicate effect 'io'"),
        ("io, network", "E0202 unknown effect 'network'"),
    ] {
        let src = format!("fn f() -> void effects({clause}) {{}}");
        assert_eq!(diagnostics(&src), [error], "{src}");
    }
}

#[test]
fn recursion_propagates_real_effects_in_both_directions() {
    let src = r#"
        import std.fs;
        fn first(n: uint8) -> bool effects(args, io) {
            if n == 0 { return len(args()) > 0; }
            return second(n - 1);
        }
        fn second(n: uint8) -> bool effects(io, args) {
            if n == 0 { return fs.info(".").ok; }
            return first(n - 1);
        }"#;
    accepts(src);
    let missing = src.replace("args, io", "args").replace("io, args", "io");
    assert_eq!(
        diagnostics(&missing),
        [
            "E0201 missing effect 'args' in 'second' via second -> first",
            "E0201 missing effect 'io' in 'first' via first -> second -> std.fs.info",
        ]
    );
    assert_eq!(
        diagnostics("fn f() -> void effects(io) { f(); }"),
        ["E0202 unused effect 'io' in 'f'"]
    );
}

#[test]
fn implicit_panic_starts_where_the_range_check_is_needed() {
    let src = "
        fn narrow(n: int8(1..3)) -> int8 { return n; }
        fn proven(n: int8(1..3)) -> int8 effects(panic) { return narrow(n); }
        fn checked(n: int8) -> int8 { return narrow(n); }
        fn caller(n: int8) -> int8 { return checked(n); }
    ";
    assert_eq!(
        diagnostics(src),
        [
            "E0201 missing effect 'panic' in 'caller' via caller -> checked",
            "E0201 missing effect 'panic' in 'checked'",
            "E0202 unused effect 'panic' in 'proven'",
        ]
    );
}

#[test]
fn callers_inherit_operations_even_when_a_callee_declares_the_wrong_effect() {
    assert_eq!(
        diagnostics(
            r#"
            import std.io;
            fn top() -> void { middle(); }
            fn middle() -> void effects(args) { leaf(); }
            fn leaf() -> void effects(panic) { assert(io.piped()); }
        "#
        ),
        [
            "E0201 missing effect 'io' in 'leaf' via leaf -> std.io.piped",
            "E0201 missing effect 'io' in 'middle' via middle -> leaf -> std.io.piped",
            "E0201 missing effect 'io' in 'top' via top -> middle -> leaf -> std.io.piped",
            "E0201 missing effect 'panic' in 'middle' via middle -> leaf",
            "E0201 missing effect 'panic' in 'top' via top -> middle -> leaf",
            "E0202 unused effect 'args' in 'middle'",
        ]
    );
}

#[test]
fn each_missing_effect_reports_its_shortest_call_chain_once() {
    assert_eq!(
        diagnostics(
            r#"
            import std.fs;
            import std.io;
            fn top() -> void { middle(); if io.piped() { leaf(); } }
            fn middle() -> void effects(args, io, panic) {
                if fs.info(".").ok && len(args()) > 0 { leaf(); }
            }
            fn leaf() -> void effects(io, panic) { assert(io.piped()); }
        "#
        ),
        [
            "E0201 missing effect 'args' in 'top' via top -> middle",
            "E0201 missing effect 'io' in 'top' via top -> std.io.piped",
            "E0201 missing effect 'panic' in 'top' via top -> leaf",
        ]
    );
}
