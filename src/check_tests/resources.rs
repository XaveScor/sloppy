use super::Result;

fn check(src: &str) -> Result<String> {
    super::check(&format!("import std.fs; {src}"))
}

#[track_caller]
fn accepts(src: &str) {
    check(src).unwrap();
}

#[track_caller]
fn rejects(src: &str, message: &str) {
    super::rejects(&format!("import std.fs; {src}"), message);
}

#[track_caller]
fn fails(src: &str, code: &str) {
    let err = check(src).unwrap_err().to_string();
    assert!(err.contains(code), "{src}\nexpected {code}, got {err}");
}

#[test]
fn file_signatures_and_effects() {
    for (params, result, body) in [
        (
            "path:str",
            "fs.OpenFile",
            "return fs.open_read(bytes(path));",
        ),
        ("path:bytes", "fs.OpenFile", "return fs.open_read(path);"),
        (
            "f:borrow fs.File",
            "fs.Read",
            "return fs.read_all(borrow f);",
        ),
        (
            "f:borrow fs.File,n:size",
            "fs.ReadChunk",
            "return fs.read_chunk(file: borrow f, limit: n);",
        ),
        ("f:fs.File", "void", "fs.close(move f);"),
    ] {
        let sig = format!("fn test_api({params})->{result}");
        accepts(&format!("{sig} effects(fs) {{ {body} }}"));
        rejects(&format!("{sig} {{ {body} }}"), "missing effect 'fs'");
        fails(&format!("{sig} effects(fs,panic) {{ {body} }}"), "E0202");
    }
    for (src, message) in [
        (
            "fn f()->fs.OpenFile effects(fs){return fs.open_read(4);}",
            "expected bytes",
        ),
        (
            "fn f()->fs.OpenFile effects(fs){return fs.open_read();}",
            "takes 1",
        ),
        (
            "fn f()->fs.OpenFile effects(fs){return fs.open_read(bad:\"a\");}",
            "unknown argument",
        ),
        (
            "fn f(x:borrow fs.File)->fs.ReadChunk effects(fs){return fs.read_chunk(borrow x);}",
            "takes 2",
        ),
        (
            "fn f(x:borrow fs.File)->fs.ReadChunk effects(fs){return fs.read_chunk(file: borrow x, limit: -1);}",
            "out of range",
        ),
        (
            "fn f(x:borrow fs.File,n:int64)->fs.ReadChunk effects(fs){return fs.read_chunk(file: borrow x, limit: n);}",
            "expected size",
        ),
        (
            "fn f(x:borrow fs.File)->fs.Read effects(fs){return fs.read_all(borrow x,0);}",
            "takes 1",
        ),
        ("fn f()->void effects(fs){fs.close();}", "takes 1"),
        ("fn f()->void effects(fs){fs.close(42);}", "expected std.fs.File"),
        (
            "fn f()->void effects(fs){fs.open_read(\"x\");}",
            "expected void",
        ),
        (
            "fn f(x:borrow fs.File)->void effects(fs){fs.read_all(borrow x);}",
            "expected void",
        ),
    ] {
        rejects(src, message);
    }
    fails("fn f(x:borrow fs.File)->bytes effects(fs){let r:fs.ReadChunk=fs.read_chunk(file: borrow x, limit: 1);return r.data;}", "E0301");
    fails("fn f(x:borrow fs.File)->bool effects(fs){let r:fs.ReadChunk=fs.read_chunk(file: borrow x, limit: 1);return r.eof;}", "E0301");
    fails("fn f(x:borrow fs.File)->str effects(fs){let r:fs.ReadChunk=fs.read_chunk(file: borrow x, limit: 1);return r.error;}", "E0301");
}

#[test]
fn resources_cannot_be_fabricated_or_stored_in_copyable_types() {
    for src in [
        "struct fs.File {}",
        "fn f()->fs.File{return new fs.File {};}",
        "fn f()->fs.File{return fs.File(0);}",
        "type Alias=fs.File;",
        "fn move()->void{}",
        "fn borrow()->void{}",
        "fn f(borrow:fs.File)->void{}",
        "fn f(move:fs.File)->void{}",
    ] {
        assert!(check(src).is_err(), "{src}");
    }
    for src in [
        "struct S { file:fs.File }",
        "struct S { files:[[fs.File]] }",
        "result R {success{} failure{file:fs.File}}",
        "result R {success{a:fs.File,b:fs.File} failure{}}",
        "fn f(x:[fs.File])->void{}",
        "fn f()->[fs.OpenFile]{return [];}",
        "fn f(x:fs.File)->void{var y:fs.File=move x;}",
        "fn f()->void effects(fs){var r:fs.OpenFile=fs.open_read(\"x\");}",
        "fn f()->void{let a:[fs.File]=[];}",
    ] {
        fails(src, "E0705");
    }
    fails("struct S{r:fs.OpenFile}", "E0301");
    fails("result R{success{r:fs.OpenFile}failure{}}", "E0301");
    rejects("fn f(x:fs.File,y:fs.File)->void{x=move y;}", "immutable");
}

#[test]
fn ownership_transfers_and_unused_resources() {
    accepts(
        r#"
        fn identity(f:fs.File)->fs.File{return move f;}
        fn use_file(f:fs.File)->fs.Read effects(fs){
            let a:fs.File=identity(move f);
            let b:fs.File=move a;
            let data:fs.Read=fs.read_all(borrow b);
            fs.close(move b);
            return data;
        }
        fn forward(r:fs.OpenFile)->fs.OpenFile{return move r;}
        fn direct(f:fs.File)->void effects(fs){fs.close(identity(move f));}
    "#,
    );
    for src in [
        "fn f(x:fs.File)->void{}",
        "fn f(x:fs.File)->void{return;}",
        "fn f(x:fs.File)->void{let a:fs.File=move x;}",
        "fn f(x:fs.File)->fs.Read effects(fs){return fs.read_all(borrow x);}",
        "fn f(x:fs.File,b:bool)->void effects(fs){if b{return;}fs.close(move x);}",
        "fn f(x:fs.OpenFile)->bool{return x.ok;}",
        "fn f()->bool effects(fs){return fs.open_read(\"x\").ok;}",
        "fn f(x:fs.OpenFile)->bool{return (move x).ok;}",
        "fn f(x:fs.OpenFile)->void{if x.ok{return;}}",
    ] {
        fails(src, "E0702");
    }
    for src in [
        "fn f(x:fs.File)->fs.File{return x;}",
        "fn f(x:fs.File)->void effects(fs){fs.close(x);}",
        "fn f(x:fs.File)->fs.File{let y:fs.File=x;return move y;}",
        "fn f(x:fs.OpenFile)->fs.OpenFile{return x;}",
        "fn f(x:fs.OpenFile)->void effects(fs){if x.ok{fs.close(x.file);}}",
        "fn f()->fs.OpenFile effects(fs){return move fs.open_read(\"x\");}",
        "fn f(x:fs.File)->fs.File{return move move x;}",
    ] {
        fails(src, "E0703");
    }
    for src in [
        "fn f(x:fs.File)->void effects(fs){fs.close(move x);fs.close(move x);}",
        "fn f(x:fs.File)->fs.Read effects(fs){fs.close(move x);return fs.read_all(borrow x);}",
        "fn f(x:fs.File)->fs.File effects(fs){let y:fs.File=move x;fs.close(move y);return move x;}",
        "fn f(x:fs.OpenFile)->void effects(fs){if x.ok{fs.close(move x.file);fs.close(move x.file);}}",
        "fn f(x:fs.OpenFile)->bool effects(fs){if x.ok{fs.close(move x.file);}return x.ok;}",
        "fn f(x:fs.OpenFile)->fs.OpenFile effects(fs){if x.ok{fs.close(move x.file);}return move x;}",
        "fn f(x:fs.OpenFile)->bool effects(fs){let y:fs.OpenFile=move x;if y.ok{fs.close(move y.file);}return x.ok;}",
    ] {
        fails(src, "E0701");
    }
}

#[test]
fn conditional_ownership_and_contracts() {
    accepts(
        r#"
        result Handle { success { file: fs.File, path: bytes } failure { error:str } }
        fn wrap(f:fs.File)->Handle{return new Handle.success{file:move f,path:"x"};}
        fn use_handle(h:Handle)->bytes effects(fs){
            if !h.ok {return bytes(h.error);}
            let p:bytes=h.path;
            fs.close(move h.file);
            return p;
        }
        fn checked(h:fs.OpenFile)->fs.File effects(panic){assert(h.ok);return move h.file;}
        fn get(h:fs.OpenFile)->fs.File requires(h.ok){return move h.file;}
        fn error(h:fs.OpenFile)->str requires(!h.ok){return h.error;}
        fn handle(h:fs.OpenFile)->void effects(fs){if false!=h.ok {fs.close(move h.file);}}
        fn only_empty(h:fs.OpenFile)->void effects(panic){assert(!h.ok);}
        fn fallback(h:fs.OpenFile)->fs.OpenFile effects(fs){
            if h.ok {fs.close(move h.file);return fs.open_read("another");}
            return move h;
        }
    "#,
    );
    for src in [
        "fn f(h:fs.OpenFile)->fs.File{return move h.file;}",
        "fn f(h:fs.OpenFile)->fs.Read effects(fs){return fs.read_all(borrow h.file);}",
        "fn f(h:fs.OpenFile)->void effects(fs){if !h.ok{fs.close(move h.file);}}",
        "fn f(h:fs.OpenFile)->str effects(fs){if h.ok{return h.error;}return \"\";}",
    ] {
        fails(src, "E0301");
    }
    fails(
        "fn f(x:fs.OpenFile)->fs.OpenFile effects(panic) ensures(x.ok){return move x;}",
        "E0701",
    );
    fails(
        "fn f(x:fs.File)->fs.File requires(move x){return move x;}",
        "E0501",
    );
}

#[test]
fn borrows_are_exclusive_temporary_and_explicit() {
    accepts(
        r#"
        fn inspect_file(x:borrow fs.File)->fs.Read effects(fs){return fs.read_all(borrow x);}
        fn call(x:borrow fs.File)->bool effects(fs){
            return inspect_file(borrow x).ok && inspect_file(borrow x).ok;
        }
        fn call_field(r:fs.OpenFile)->bool effects(fs){
            if !r.ok {return false;}
            let ok:bool=call(borrow r.file);
            fs.close(move r.file);
            return ok;
        }
    "#,
    );
    for src in [
        "fn f(x:borrow fs.File)->fs.File{return move x;}",
        "fn f(x:borrow fs.File)->void effects(fs){fs.close(move x);}",
        "fn f(x:fs.File)->fs.File{return borrow x;}",
        "fn f(x:fs.File)->void effects(fs){fs.close(borrow x);}",
        "fn f(x:fs.File)->void{let y:fs.File=borrow x;}",
        "fn f(x:fs.File)->void{let y:borrow fs.File=borrow x;}",
        "fn f(x:fs.File)->borrow fs.File{return borrow x;}",
        "struct S{x:borrow fs.File}",
        "fn f(x:borrow fs.OpenFile)->void{}",
        "fn f(x:bytes)->fs.Read effects(fs){return fs.read_all(borrow x);}",
        "fn f(x:borrow fs.File)->fs.Read effects(fs){return fs.read_all(x);}",
        "fn f(x:fs.File)->fs.Read effects(fs){return fs.read_all(move x);}",
        "fn f(x:fs.File)->fs.Read effects(fs){return fs.read_all(x);}",
        "fn f(x:fs.File)->fs.Read effects(fs){return fs.read_all(borrow move x);}",
        "fn f(x:fs.OpenFile)->fs.Read effects(fs){return fs.read_all(borrow x);}",
    ] {
        fails(src, "E0704");
    }
}

#[test]
fn argument_evaluation_uses_source_order_including_nested_calls() {
    let funcs = r#"
        fn one(a:borrow fs.File,b:bool)->bool effects(fs){return fs.read_all(borrow a).ok && b;}
        fn two(a:borrow fs.File,b:borrow fs.File)->bool effects(fs){return fs.read_all(borrow a).ok && fs.read_all(borrow b).ok;}
        fn both(a:borrow fs.File,b:fs.File)->bool effects(fs){fs.close(move b);return fs.read_all(borrow a).ok;}
        fn sink(a:fs.File,b:fs.File)->void effects(fs){fs.close(move a);fs.close(move b);}
    "#;
    accepts(&format!("{funcs} fn f(x:borrow fs.File)->bool effects(fs){{return one(b:fs.read_all(borrow x).ok,a:borrow x);}}"));
    for (call, code) in [
        ("one(a:borrow x,b:fs.read_all(borrow x).ok)", "E0704"),
        ("two(a:borrow x,b:borrow x)", "E0704"),
        ("both(a:borrow x,b:move x)", "E0704"),
        ("both(b:move x,a:borrow x)", "E0701"),
    ] {
        fails(
            &format!("{funcs} fn f(x:fs.File)->bool effects(fs){{return {call};}}"),
            code,
        );
    }
    fails(
        &format!("{funcs} fn f(x:fs.File)->void effects(fs){{sink(a:move x,b:move x);}}"),
        "E0701",
    );
}

#[test]
fn ownership_at_branches_short_circuits_and_panics() {
    accepts(
        r#"
        fn end(x:fs.File)->bool effects(fs){fs.close(move x);return true;}
        fn direct(x:fs.File,b:bool)->void effects(fs){if b {fs.close(move x);}else{fs.close(move x);}}
        fn early(x:fs.File,b:bool)->void effects(fs){if b {fs.close(move x);return;}fs.close(move x);}
        fn die(x:fs.File,b:bool)->void effects(fs,panic){if b {panic("aborted");}fs.close(move x);}
        fn guard(r:fs.OpenFile)->bool effects(fs){return r.ok && end(move r.file);}
        fn either(r:fs.OpenFile)->bool effects(fs){return !r.ok || end(move r.file);}
    "#,
    );
    fails(
        "fn f(x:fs.File,b:bool)->void effects(fs){if b{fs.close(move x);}}",
        "E0706",
    );
    for op in ["&&", "||"] {
        fails(
            &format!(
                "fn end(x:fs.File)->bool effects(fs){{fs.close(move x);return true;}}
            fn f(x:fs.File,b:bool)->bool effects(fs){{return b {op} end(move x);}}"
            ),
            "E0706",
        );
    }
    fails("fn f(x:fs.File,b:bool)->void effects(fs){if b{fs.close(move x);}else{fs.close(move x);}fs.close(move x);}", "E0701");
}

#[test]
fn loops_check_normal_back_edges_break_continue_and_return() {
    accepts(
        r#"
        fn loop_files(xs:[bytes])->void effects(fs){
            for path in xs {
                let r:fs.OpenFile=fs.open_read(path);
                if !r.ok {continue;}
                let file:fs.File=move r.file;
                if !fs.read_all(borrow file).ok {fs.close(move file);break;}
                fs.close(move file);
            }
        }
        fn loop_outer(f:fs.File,b:bool)->void effects(fs){
            while b {if fs.read_chunk(file: borrow f, limit: 1).ok {continue;}break;}
            fs.close(move f);
        }
        fn loop_return(f:fs.File,b:bool)->fs.File{while b {return move f;}return move f;}
    "#,
    );
    for edge in ["", "continue;", "break;"] {
        fails(&format!("fn f(x:fs.File,b:bool)->void effects(fs){{while b{{fs.close(move x);{edge}}}fs.close(move x);}}"), "E0707");
    }
    for edge in ["", "break;", "continue;", "return;"] {
        fails(&format!("fn f(b:bool)->void effects(fs){{while b{{let r:fs.OpenFile=fs.open_read(\"a\");if !r.ok{{break;}}let x:fs.File=move r.file;{edge}}}}}"), "E0702");
    }
    fails("fn f(r:fs.OpenFile)->void{while r.ok {break;}}", "E0707");
    fails("fn end(x:fs.File)->bool effects(fs){fs.close(move x);return true;}fn f(x:fs.File)->void effects(fs){while end(move x){continue;}}", "E0707");
    fails("fn f(b:bool)->void effects(fs){while b{let r:fs.OpenFile=fs.open_read(\"a\");if !r.ok{continue;}while b{break;}break;}}", "E0702");
}

#[test]
fn result_proofs_follow_moves_and_contract_arguments() {
    accepts(
        r#"
        fn take(r:fs.OpenFile)->fs.File requires(r.ok){return move r.file;}
        fn forward(r:fs.OpenFile)->void effects(fs){
            if r.ok {
                let moved:fs.OpenFile=move r;
                fs.close(take(move moved));
            }
        }
        fn failed(r:fs.OpenFile)->str effects(fs){
            if !r.ok {
                let moved:fs.OpenFile=move r;
                return moved.error;
            }
            fs.close(move r.file);
            return "";
        }
        fn proven(f:fs.File)->void effects(fs){
            let r:fs.OpenFile=new fs.OpenFile.success{file:move f};
            fs.close(move r.file);
        }
        fn empty()->fs.OpenFile effects(panic) ensures(!result.ok){
            return new fs.OpenFile.failure{error:"no"};
        }
        fn use_empty()->str effects(panic){
            let r:fs.OpenFile=empty();
            return r.error;
        }
    "#,
    );
    fails(
        r#"fn take(r:fs.OpenFile)->fs.File requires(r.ok){return move r.file;}
        fn f(r:fs.OpenFile)->fs.File effects(panic){
            if !r.ok {return take(move r);}
            return move r.file;
        }"#,
        "E0501",
    );
    fails(
        r#"fn f()->void{let r:fs.OpenFile=new fs.OpenFile.failure{error:"missing"};}"#,
        "E0301",
    );
    fails(
        r#"fn f(b:bool)->bool{let r:fs.OpenFile=new fs.OpenFile.failure{error:"missing"};return b && r.ok;}"#,
        "E0301",
    );
}

#[test]
fn nested_consumption_obeys_evaluation_order() {
    let prelude = r#"
        fn consume(x:fs.File)->int64(0..0) effects(fs){fs.close(move x);return 0;}
        fn probe(x:borrow fs.File)->int64(0..0) effects(fs){
            if fs.read_all(borrow x).ok {return 0;}
            return 0;
        }
        struct Pair {a:int64,b:int64}
    "#;
    for body in [
        "let a:Pair=new Pair{b:consume(move x),a:probe(borrow x)};return a.a;",
        "let a:[int64]=[consume(move x),consume(move x)];return a[0];",
        "var a:[int64]=[0];a[consume(move x)]=probe(borrow x);return a[0];",
        "var a:[int64]=[];push(a,consume(move x));return probe(borrow x);",
        "for i in consume(move x)..probe(borrow x) {return i;}return 0;",
        "let a:int64=consume(move x);return consume(move x);",
    ] {
        fails(
            &format!("{prelude} fn f(x:fs.File)->int64 effects(fs,panic){{{body}}}"),
            "E0701",
        );
    }
    accepts(&format!("{prelude} fn f(x:fs.File)->Pair effects(fs){{return new Pair{{b:probe(borrow x),a:consume(move x)}};}}"));
}
