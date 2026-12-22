use super::{accepts, check, rejects};

#[track_caller]
fn fails(src: &str, code: &str) {
    let err = check(src).unwrap_err().to_string();
    assert!(err.contains(code), "{src}\nexpected {code}, got {err}");
}

#[test]
fn file_signatures_and_effects() {
    for (params, result, body) in [
        ("path:str", "OpenFile", "return open_read(path);"),
        ("path:bytes", "OpenFile", "return open_read(path);"),
        ("f:borrow File", "Read", "return read_all(borrow f);"),
        (
            "f:borrow File,n:size",
            "ReadChunk",
            "return read_chunk(borrow f,n);",
        ),
        ("f:File", "void", "close(move f);"),
    ] {
        let sig = format!("fn test_api({params})->{result}");
        accepts(&format!("{sig} effects(fs) {{ {body} }}"));
        rejects(&format!("{sig} {{ {body} }}"), "missing effect 'fs'");
        fails(&format!("{sig} effects(fs,panic) {{ {body} }}"), "E0202");
    }
    for (src, message) in [
        (
            "fn f()->OpenFile effects(fs){return open_read(4);}",
            "expected bytes",
        ),
        (
            "fn f()->OpenFile effects(fs){return open_read();}",
            "takes 1",
        ),
        (
            "fn f()->OpenFile effects(fs){return open_read(path:\"a\");}",
            "positional",
        ),
        (
            "fn f(x:borrow File)->ReadChunk effects(fs){return read_chunk(borrow x);}",
            "takes 2",
        ),
        (
            "fn f(x:borrow File)->ReadChunk effects(fs){return read_chunk(borrow x,-1);}",
            "out of range",
        ),
        (
            "fn f(x:borrow File,n:int64)->ReadChunk effects(fs){return read_chunk(borrow x,n);}",
            "expected size",
        ),
        (
            "fn f(x:borrow File)->Read effects(fs){return read_all(borrow x,0);}",
            "takes 1",
        ),
        ("fn f()->void effects(fs){close();}", "takes 1"),
        ("fn f()->void effects(fs){close(42);}", "expected File"),
        (
            "fn f()->void effects(fs){open_read(\"x\");}",
            "expected void",
        ),
        (
            "fn f(x:borrow File)->void effects(fs){read_all(borrow x);}",
            "expected void",
        ),
    ] {
        rejects(src, message);
    }
    fails("fn f(x:borrow File)->bytes effects(fs){let r:ReadChunk=read_chunk(borrow x,1);return r.data;}", "E0301");
    fails("fn f(x:borrow File)->bool effects(fs){let r:ReadChunk=read_chunk(borrow x,1);return r.eof;}", "E0301");
    fails("fn f(x:borrow File)->str effects(fs){let r:ReadChunk=read_chunk(borrow x,1);return r.error;}", "E0301");
}

#[test]
fn resources_cannot_be_fabricated_or_stored_in_copyable_types() {
    for src in [
        "struct File {}",
        "fn f()->File{return new File {};}",
        "fn f()->File{return File(0);}",
        "type Alias=File;",
        "fn move()->void{}",
        "fn borrow()->void{}",
        "fn f(borrow:File)->void{}",
        "fn f(move:File)->void{}",
    ] {
        assert!(check(src).is_err(), "{src}");
    }
    for src in [
        "struct S { file:File }",
        "struct S { files:[[File]] }",
        "result R {success{} failure{file:File}}",
        "result R {success{a:File,b:File} failure{}}",
        "fn f(x:[File])->void{}",
        "fn f()->[OpenFile]{return [];}",
        "fn f(x:File)->void{var y:File=move x;}",
        "fn f()->void effects(fs){var r:OpenFile=open_read(\"x\");}",
        "fn f()->void{let a:[File]=[];}",
    ] {
        fails(src, "E0705");
    }
    fails("struct S{r:OpenFile}", "E0301");
    fails("result R{success{r:OpenFile}failure{}}", "E0301");
    rejects("fn f(x:File,y:File)->void{x=move y;}", "immutable");
}

#[test]
fn ownership_transfers_and_unused_resources() {
    accepts(
        r#"
        fn identity(f:File)->File{return move f;}
        fn use_file(f:File)->Read effects(fs){
            let a:File=identity(move f);
            let b:File=move a;
            let data:Read=read_all(borrow b);
            close(move b);
            return data;
        }
        fn forward(r:OpenFile)->OpenFile{return move r;}
        fn direct(f:File)->void effects(fs){close(identity(move f));}
    "#,
    );
    for src in [
        "fn f(x:File)->void{}",
        "fn f(x:File)->void{return;}",
        "fn f(x:File)->void{let a:File=move x;}",
        "fn f(x:File)->Read effects(fs){return read_all(borrow x);}",
        "fn f(x:File,b:bool)->void effects(fs){if b{return;}close(move x);}",
        "fn f(x:OpenFile)->bool{return x.ok;}",
        "fn f()->bool effects(fs){return open_read(\"x\").ok;}",
        "fn f(x:OpenFile)->bool{return (move x).ok;}",
        "fn f(x:OpenFile)->void{if x.ok{return;}}",
    ] {
        fails(src, "E0702");
    }
    for src in [
        "fn f(x:File)->File{return x;}",
        "fn f(x:File)->void effects(fs){close(x);}",
        "fn f(x:File)->File{let y:File=x;return move y;}",
        "fn f(x:OpenFile)->OpenFile{return x;}",
        "fn f(x:OpenFile)->void effects(fs){if x.ok{close(x.file);}}",
        "fn f(x:int64)->int64{return move x;}",
        "fn f(x:bytes)->bytes{return move x;}",
        "fn f()->OpenFile effects(fs){return move open_read(\"x\");}",
        "fn f(x:File)->File{return move move x;}",
    ] {
        fails(src, "E0703");
    }
    for src in [
        "fn f(x:File)->void effects(fs){close(move x);close(move x);}",
        "fn f(x:File)->Read effects(fs){close(move x);return read_all(borrow x);}",
        "fn f(x:File)->File effects(fs){let y:File=move x;close(move y);return move x;}",
        "fn f(x:OpenFile)->void effects(fs){if x.ok{close(move x.file);close(move x.file);}}",
        "fn f(x:OpenFile)->bool effects(fs){if x.ok{close(move x.file);}return x.ok;}",
        "fn f(x:OpenFile)->OpenFile effects(fs){if x.ok{close(move x.file);}return move x;}",
        "fn f(x:OpenFile)->bool effects(fs){let y:OpenFile=move x;if y.ok{close(move y.file);}return x.ok;}",
    ] {
        fails(src, "E0701");
    }
}

#[test]
fn conditional_ownership_and_contracts() {
    accepts(
        r#"
        result Handle { success { file: File, path: bytes } failure { error:str } }
        fn wrap(f:File)->Handle{return new Handle.success{file:move f,path:"x"};}
        fn use_handle(h:Handle)->bytes effects(fs){
            if !h.ok {return bytes(h.error);}
            let p:bytes=h.path;
            close(move h.file);
            return p;
        }
        fn checked(h:OpenFile)->File effects(panic){assert(h.ok);return move h.file;}
        fn get(h:OpenFile)->File requires(h.ok){return move h.file;}
        fn error(h:OpenFile)->str requires(!h.ok){return h.error;}
        fn handle(h:OpenFile)->void effects(fs){if false!=h.ok {close(move h.file);}}
        fn only_empty(h:OpenFile)->void effects(panic){assert(!h.ok);}
        fn fallback(h:OpenFile)->OpenFile effects(fs){
            if h.ok {close(move h.file);return open_read("another");}
            return move h;
        }
    "#,
    );
    for src in [
        "fn f(h:OpenFile)->File{return move h.file;}",
        "fn f(h:OpenFile)->Read effects(fs){return read_all(borrow h.file);}",
        "fn f(h:OpenFile)->void effects(fs){if !h.ok{close(move h.file);}}",
        "fn f(h:OpenFile)->str effects(fs){if h.ok{return h.error;}return \"\";}",
    ] {
        fails(src, "E0301");
    }
    fails(
        "fn f(x:OpenFile)->OpenFile effects(panic) ensures(x.ok){return move x;}",
        "E0701",
    );
    fails(
        "fn f(x:File)->File requires(move x){return move x;}",
        "E0501",
    );
}

#[test]
fn borrows_are_exclusive_temporary_and_explicit() {
    accepts(
        r#"
        fn inspect_file(x:borrow File)->Read effects(fs){return read_all(borrow x);}
        fn call(x:borrow File)->bool effects(fs){
            return inspect_file(borrow x).ok && inspect_file(borrow x).ok;
        }
        fn call_field(r:OpenFile)->bool effects(fs){
            if !r.ok {return false;}
            let ok:bool=call(borrow r.file);
            close(move r.file);
            return ok;
        }
    "#,
    );
    for src in [
        "fn f(x:borrow File)->File{return move x;}",
        "fn f(x:borrow File)->void effects(fs){close(move x);}",
        "fn f(x:File)->File{return borrow x;}",
        "fn f(x:File)->void effects(fs){close(borrow x);}",
        "fn f(x:File)->void{let y:File=borrow x;}",
        "fn f(x:File)->void{let y:borrow File=borrow x;}",
        "fn f(x:File)->borrow File{return borrow x;}",
        "struct S{x:borrow File}",
        "fn f(x:borrow OpenFile)->void{}",
        "fn f(x:borrow bytes)->void{}",
        "fn f(x:bytes)->Read effects(fs){return read_all(borrow x);}",
        "fn f(x:borrow File)->Read effects(fs){return read_all(x);}",
        "fn f(x:File)->Read effects(fs){return read_all(move x);}",
        "fn f(x:File)->Read effects(fs){return read_all(x);}",
        "fn f(x:File)->Read effects(fs){return read_all(borrow move x);}",
        "fn f(x:OpenFile)->Read effects(fs){return read_all(borrow x);}",
    ] {
        fails(src, "E0704");
    }
}

#[test]
fn argument_evaluation_uses_source_order_including_nested_calls() {
    let funcs = r#"
        fn one(a:borrow File,b:bool)->bool effects(fs){return read_all(borrow a).ok && b;}
        fn two(a:borrow File,b:borrow File)->bool effects(fs){return read_all(borrow a).ok && read_all(borrow b).ok;}
        fn both(a:borrow File,b:File)->bool effects(fs){close(move b);return read_all(borrow a).ok;}
        fn sink(a:File,b:File)->void effects(fs){close(move a);close(move b);}
    "#;
    accepts(&format!("{funcs} fn f(x:borrow File)->bool effects(fs){{return one(b:read_all(borrow x).ok,a:borrow x);}}"));
    for (call, code) in [
        ("one(a:borrow x,b:read_all(borrow x).ok)", "E0704"),
        ("two(a:borrow x,b:borrow x)", "E0704"),
        ("both(a:borrow x,b:move x)", "E0704"),
        ("both(b:move x,a:borrow x)", "E0701"),
    ] {
        fails(
            &format!("{funcs} fn f(x:File)->bool effects(fs){{return {call};}}"),
            code,
        );
    }
    fails(
        &format!("{funcs} fn f(x:File)->void effects(fs){{sink(a:move x,b:move x);}}"),
        "E0701",
    );
}

#[test]
fn ownership_at_branches_short_circuits_and_panics() {
    accepts(
        r#"
        fn end(x:File)->bool effects(fs){close(move x);return true;}
        fn direct(x:File,b:bool)->void effects(fs){if b {close(move x);}else{close(move x);}}
        fn early(x:File,b:bool)->void effects(fs){if b {close(move x);return;}close(move x);}
        fn die(x:File,b:bool)->void effects(fs,panic){if b {panic("aborted");}close(move x);}
        fn guard(r:OpenFile)->bool effects(fs){return r.ok && end(move r.file);}
        fn either(r:OpenFile)->bool effects(fs){return !r.ok || end(move r.file);}
    "#,
    );
    fails(
        "fn f(x:File,b:bool)->void effects(fs){if b{close(move x);}}",
        "E0706",
    );
    for op in ["&&", "||"] {
        fails(
            &format!(
                "fn end(x:File)->bool effects(fs){{close(move x);return true;}}
            fn f(x:File,b:bool)->bool effects(fs){{return b {op} end(move x);}}"
            ),
            "E0706",
        );
    }
    fails("fn f(x:File,b:bool)->void effects(fs){if b{close(move x);}else{close(move x);}close(move x);}", "E0701");
}

#[test]
fn loops_check_normal_back_edges_break_continue_and_return() {
    accepts(
        r#"
        fn loop_files(xs:[bytes])->void effects(fs){
            for path in xs {
                let r:OpenFile=open_read(path);
                if !r.ok {continue;}
                let file:File=move r.file;
                if !read_all(borrow file).ok {close(move file);break;}
                close(move file);
            }
        }
        fn loop_outer(f:File,b:bool)->void effects(fs){
            while b {if read_chunk(borrow f,1).ok {continue;}break;}
            close(move f);
        }
        fn loop_return(f:File,b:bool)->File{while b {return move f;}return move f;}
    "#,
    );
    for edge in ["", "continue;", "break;"] {
        fails(&format!("fn f(x:File,b:bool)->void effects(fs){{while b{{close(move x);{edge}}}close(move x);}}"), "E0707");
    }
    for edge in ["", "break;", "continue;", "return;"] {
        fails(&format!("fn f(b:bool)->void effects(fs){{while b{{let r:OpenFile=open_read(\"a\");if !r.ok{{break;}}let x:File=move r.file;{edge}}}}}"), "E0702");
    }
    fails("fn f(r:OpenFile)->void{while r.ok {break;}}", "E0707");
    fails("fn end(x:File)->bool effects(fs){close(move x);return true;}fn f(x:File)->void effects(fs){while end(move x){continue;}}", "E0707");
    fails("fn f(b:bool)->void effects(fs){while b{let r:OpenFile=open_read(\"a\");if !r.ok{continue;}while b{break;}break;}}", "E0702");
}

#[test]
fn result_proofs_follow_moves_and_contract_arguments() {
    accepts(
        r#"
        fn take(r:OpenFile)->File requires(r.ok){return move r.file;}
        fn forward(r:OpenFile)->void effects(fs){
            if r.ok {
                let moved:OpenFile=move r;
                close(take(move moved));
            }
        }
        fn failed(r:OpenFile)->str effects(fs){
            if !r.ok {
                let moved:OpenFile=move r;
                return moved.error;
            }
            close(move r.file);
            return "";
        }
        fn proven(f:File)->void effects(fs){
            let r:OpenFile=new OpenFile.success{file:move f};
            close(move r.file);
        }
        fn empty()->OpenFile effects(panic) ensures(!result.ok){
            return new OpenFile.failure{error:"no"};
        }
        fn use_empty()->str effects(panic){
            let r:OpenFile=empty();
            return r.error;
        }
    "#,
    );
    fails(
        r#"fn take(r:OpenFile)->File requires(r.ok){return move r.file;}
        fn f(r:OpenFile)->File effects(panic){
            if !r.ok {return take(move r);}
            return move r.file;
        }"#,
        "E0501",
    );
    fails(
        r#"fn f()->void{let r:OpenFile=new OpenFile.failure{error:"missing"};}"#,
        "E0301",
    );
    fails(
        r#"fn f(b:bool)->bool{let r:OpenFile=new OpenFile.failure{error:"missing"};return b && r.ok;}"#,
        "E0301",
    );
}

#[test]
fn nested_consumption_obeys_evaluation_order() {
    let prelude = r#"
        fn consume(x:File)->int64(0..0) effects(fs){close(move x);return 0;}
        fn probe(x:borrow File)->int64(0..0) effects(fs){
            if read_all(borrow x).ok {return 0;}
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
            &format!("{prelude} fn f(x:File)->int64 effects(fs,panic){{{body}}}"),
            "E0701",
        );
    }
    accepts(&format!("{prelude} fn f(x:File)->Pair effects(fs){{return new Pair{{b:probe(borrow x),a:consume(move x)}};}}"));
}
