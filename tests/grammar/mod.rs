use crate::{ast::Program, parser};
use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn generated_module_is_reproducible() {
    assert!(
        include_bytes!("../../compiler/dfa.sloppy").as_slice()
            == include_bytes!(concat!(env!("OUT_DIR"), "/dfa.sloppy")).as_slice(),
        "regenerate with bootstrap/sloppy run tools/ebnf.sloppy -- dfa > compiler/dfa.sloppy && bootstrap/sloppy fmt compiler/dfa.sloppy"
    );
    let snapshot = include_bytes!("../../compiler/generated.sloppy");
    let generated = include_bytes!(concat!(env!("OUT_DIR"), "/generated.sloppy"));
    assert!(
        snapshot.as_slice() == generated.as_slice(),
        "refresh with bootstrap/sloppy run tools/ebnf.sloppy > compiler/generated.sloppy && bootstrap/sloppy fmt compiler/generated.sloppy"
    );
}

#[test]
fn invalid_grammars_are_rejected_before_parsing() {
    for (mode, source, reason) in [
        ("lexical", "token = missing ;", "undefined rule"),
        ("lexical", "token = 'a' ; token = 'b' ;", "duplicate rule"),
        ("lexical", "token = 'a' ; dead = 'b' ;", "unreachable rule"),
        ("lexical", "token = item ; item = [ 'a' ] token ;", "left recursion"),
        ("lexical", "token = 'a' { [ 'b' ] } ;", "nullable repetition"),
        ("lexical", "token = 'a' | 'a' ;", "shadowed alternative"),
        ("lexical", "token = word ; word = 'a' [ word ] ;", "recursive lexical rule"),
        ("syntax", "file : bytes = 'a' ; fragment = 'b' ; test_file = 'c' ;", "missing result"),
        ("syntax", "file = @id 'a' ; fragment = 'b' ; test_file = 'c' ;", "bad capture"),
        ("lexical", "token = ?unknown? ;", "unknown special"),
        ("lexical", "token = ( 'a' ;", "unexpected"),
        ("syntax", "file = expr ; fragment = expr ; test_file = expr ; expr = term { '+' term } ; term = prefix { '+' prefix } ; prefix = 'x' ;", "duplicate binary operator"),
        ("syntax", "file = expr ; fragment = expr ; test_file = expr ; expr = prefix { '+' expr } ; prefix = 'x' ;", "mismatched operands"),
    ] {
        let mut child = Command::new(concat!(env!("OUT_DIR"), "/ebnf"))
            .arg(mode)
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(source.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success() && error.contains(reason),
            "{source}: {error}"
        );
    }
}

fn check(entry: &str, source: &str, expected: bool) {
    let mut program = Program::default();
    if entry == "fragment" {
        parser::parse(&mut program, "header", "module demo;", false).unwrap();
    }
    let result = parser::parse(&mut program, "case", source, entry == "test_file");
    assert_eq!(result.is_ok(), expected, "parser {result:?} for {source:?}");
}

#[test]
fn repository_sources() {
    for root in ["compiler", "std", "examples", "tests/check", "tools"] {
        for file in std::fs::read_dir(root).unwrap() {
            let path = file.unwrap().path();
            let name = path.to_str().unwrap();
            if !name.ends_with(".sloppy") {
                continue;
            }
            let entry = if name.ends_with(".test.sloppy") {
                "test_file"
            } else {
                "file"
            };
            let source = std::fs::read_to_string(&path).unwrap();
            eprintln!("{name}");
            check(entry, &source, true);
        }
    }
}

#[test]
fn operator_precedence_and_associativity() {
    use crate::ast::{Expression::Binary, Statement::Return};
    let levels = [
        "||",
        "&&",
        "== !=",
        "< > <= >=",
        "|",
        "^",
        "&",
        "<< >>",
        "+ -",
        "* / %",
    ];
    let ops: Vec<_> = levels
        .iter()
        .enumerate()
        .flat_map(|(level, symbols)| symbols.split_whitespace().map(move |op| (op, level)))
        .collect();
    for &(a, left) in &ops {
        for &(b, right) in &ops {
            let source = format!("fn f()->T{{return x {a} y {b} z;}}");
            let mut program = Program::default();
            parser::parse(&mut program, "case", &source, false).unwrap();
            let Return(Some(expr)) = &program.functions[0].body[0].kind else {
                panic!("{source}")
            };
            let Binary(root, lhs, rhs) = &expr.kind else {
                panic!("{source}")
            };
            let (outer, inner, nested) = if left < right {
                (a, b, rhs)
            } else {
                (b, a, lhs)
            };
            assert_eq!(root, outer, "{source}");
            assert!(
                matches!(&nested.kind, Binary(op,_,_) if op == inner),
                "{source}"
            );
        }
    }
}

#[test]
fn file_modes() {
    for (source, modes) in [
        ("", [true, true, true]),
        ("module m; import a.b.c;", [true, false, false]),
        (r#"extern "C" async fn f()->void;"#, [true, true, false]),
        (r#"extern "\x43" fn f()->void;"#, [true, true, false]),
        ("async test t throws E | m.F {}", [false, false, true]),
        ("pub fn cleanup()->void{}", [true, true, true]),
        ("pub test t {}", [false; 3]),
        ("test t() {}", [false; 3]),
        ("test t requires(true) {}", [false; 3]),
        ("fn f()->void{} import m;", [false; 3]),
        (r#"pub extern "C" fn f()->void;"#, [false; 3]),
        (r#"extern "Rust" fn f()->void;"#, [false; 3]),
    ] {
        for (entry, valid) in ["file", "fragment", "test_file"].into_iter().zip(modes) {
            check(entry, source, valid);
        }
    }
}

#[test]
fn declarations_and_lexical_boundaries() {
    for source in [
        "pub const min:int8=-128; const max:uint64=18446744073709551615;",
        "type T<A,B,>=m.Pair<A,B,>|[byte(0..256)]|int8(-128..=-1);",
        "resource File cleanup close {private fd:int32,} struct Box<T,>{x:T,}",
        "fn f<T,op:fn(borrow T,)->T throws E,cb:fn(a:A,b:B)->B,>(x:borrow T,)->T requires(true) ensures(false) requires(true){}",
        "fn f(a:$Index<x>,b:$Offset<x>,c:$LastIndex<x>)->void{}",
        "fn f()->void{let x:A<B<C>>=id<A<B<C>>>(a); let y:A<B>=x;}",
        "fn\x0c_0\t()// λ\r\n->void{}",
        r#"fn f()->void{"λ\xC2\xA2"; b"\xff"; '\xFF'; '\''; "\n\r\t\0\"\\";}"#,
    ] {
        check("file", source, true);
    }
    for source in [
        "fn main<T>()->void{}",
        "resource R<T>{}",
        "struct S<F:fn()->T>{}",
        "type X<> = T;",
        "type X = A<>;",
        "type X = $Index<m.x>;",
        "fn f<F:fn(T,T)->T>()->T{}",
        "fn f()->borrow T{}",
        "struct S{x:borrow T}",
        "fn f(x:T,,)->T{}",
        "fn f()->T throws E|{}",
        "fn f()->T requires true {}",
        "const x:int8=128;",
        "const x:byte=-1;",
        "const x:bool=true;",
        "type T=byte(2..2);",
        "type T=int8(-129..0);",
        "type T=byte(0..=256);",
        "fn 0x()->T{}",
        "fn λ()->T{}",
        "fn $foo()->T{}",
        "fn bool()->T{}",
        "fn push()->T{}",
        "fn\x0bfoo()->T{}",
        "/* comment */",
        "fn f()->T{18446744073709551616;}",
        r#"fn f()->T{"\xff";}"#,
        r#"fn f()->T{b"\x0";}"#,
        r#"fn f()->T{"\q";}"#,
        "fn f()->T{'λ';}",
        "fn f()->T{'';}",
        "fn f()->T{\"a\nb\";}",
    ] {
        check("file", source, false);
    }
}

#[test]
fn statements_and_expressions() {
    for body in [
        "if let a:T=x{} else if y{} else{} let a:T=x else{return;}",
        "for i,x in xs{continue;} for x in 0..=5{break;} while a{a-=1;}",
        "try{throw e;}catch{(_:E){return;}(f:F){throw f;}}",
        "match v{(a:A){}(_:B){}} match x{(1),2..4=>{},else=>{},}",
        "return match v{(x:T)=>x,1,2..=4=>3,else=>0,};",
        "var a:[T]=[x,y,]; push(a,x); a[0]+=1; a=a[..];",
        "a[..=x][y..][i..j][n].field; -1; ~!(-2).x;",
        "try await m.f<T>(.a,borrow .b,move .c,x:new S{.y,z:1,},);",
        "((m)).f(); a<score(b>(c)); T(byte:byte(x));",
    ] {
        let source = format!("fn f()->T{{{body}}}");
        check("file", &source, true);
        // Single-character deletions exercise both valid and invalid neighbours.
        for (i, _) in source.char_indices() {
            let mut changed = source.clone();
            changed.remove(i);
            let parsed = parser::parse(&mut Program::default(), "case", &changed, false);
            let formatted = parser::format("case", &changed, false);
            assert_eq!(
                parsed.is_ok(),
                formatted.is_ok(),
                "{changed:?} {parsed:?} {formatted:?}"
            );
            if let Ok(text) = formatted {
                check("file", &text, true);
            }
        }
    }
    for body in [
        "let x=1;",
        "var x:T=y else{}",
        "let x:T=y else{};",
        "push(a,b,);",
        "try{}",
        "try{}catch{}",
        "try{}catch{(_:E){}}",
        "match x{}",
        "match x{(a:A)=>{}}",
        "match x{1=>1}",
        "return match x{1=>{}};",
        "match x{1=>{},(a:A)=>{}}",
        "match x{()=>{}}",
        "match x{a,=>{}}",
        "a.b.c();",
        "f().g();",
        "a[];",
        "a[..=];",
        "-1.x;",
        "await try f();",
        "try x;",
        "a<>() ;",
        "f(,);",
        "new S{x};",
        "a*=1;",
        "return 1",
    ] {
        check("file", &format!("fn f()->T{{{body}}}"), false);
    }
}

#[test]
fn syntax_terminals_have_lexical_witnesses() {
    use super::{
        fM3_dfa_scanner, fM5_lexer_next_token, fM5_lexer_start, outM5_lexer_next_token,
        sM5_token_Kind, Str,
    };
    let mut comment = false;
    let mut action = false;
    for word in include_str!("../../spec/grammar.ebnf").split_whitespace() {
        if action {
            action = word != "}}";
        } else if word == "{{" {
            action = true;
        } else if comment {
            comment = word != "*)";
        } else if word == "(*" {
            comment = true;
        } else if word.starts_with(['\'', '"']) {
            let spelling = &word[1..word.len() - 1];
            let mut cursor = fM5_lexer_start();
            let mut scanner = fM3_dfa_scanner(Str::literal(spelling.as_bytes()));
            let outM5_lexer_next_token::Done(token) =
                fM5_lexer_next_token(&mut scanner, &mut cursor)
            else {
                panic!("unlexable terminal {word}")
            };
            assert!(matches!(token.m_kind, sM5_token_Kind::V0(_)), "{word}");
            assert_eq!(cursor.m_offset as usize, spelling.len(), "{word}");
        }
    }
}
