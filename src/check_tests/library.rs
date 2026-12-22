use super::{accepts, rejects};

#[test]
fn resource_types_are_nominal_linear_and_not_specific_to_files() {
    accepts(
        r#"
        resource Ticket {number:uint16}
        result Issue {success{ticket:Ticket} failure{reason:str}}
        fn number(t:borrow Ticket)->uint16{return t.number;}
        fn issue()->Issue{return new Issue.success{ticket:new Ticket{number:12}};}
        fn redeem(t:Ticket)->uint16{
            let id:uint16=number(borrow t);
            release(move t);
            return id;
        }
    "#,
    );
    for (src, msg) in [
        ("fn f(x:A)->B{return move x;}", "expected B"),
        ("fn f(x:int64)->int64{return move x;}", "E0703"),
        ("fn f(x:bytes)->bytes{return move x;}", "E0703"),
        ("fn f(x:borrow bytes)->void{}", "E0704"),
        ("fn f(x:borrow A)->void{release(move x);}", "E0704"),
        ("fn f(x:A)->void{release(move x);release(move x);}", "E0701"),
        ("fn f(x:A)->void{}", "E0702"),
        ("fn f(x:A)->A{return x;}", "E0703"),
        ("fn f()->void{release(5);}", "E0703"),
        ("struct Bad{a:A}", "E0705"),
        ("resource Bad{a:A}", "E0705"),
        ("fn f(x:borrow A)->void{release(borrow x);}", "E0704"),
    ] {
        rejects(&format!("resource A{{}} resource B{{}} {src}"), msg);
    }
}

#[test]
fn cleanup_is_checked_and_contributes_effects_to_release() {
    let src = "resource R cleanup finish {id:uint8} fn finish(r:borrow R)->void effects(args){if len(args())==size(r.id){return;}}";
    accepts(&format!(
        "{src} fn consume(r:R)->void effects(args){{release(move r);}}"
    ));
    rejects(
        &format!("{src} fn consume(r:R)->void{{release(move r);}}"),
        "via consume -> finish",
    );
    rejects(
        &format!("{src} fn consume(r:borrow R)->void effects(args){{finish(borrow r);}}"),
        "only by resource release",
    );
    for cleanup in [
        "",
        "fn finish(r:R)->void{release(move r);}",
        "fn finish(r:borrow R)->bool{return r.id==0;}",
        "fn finish(r:borrow R)->void effects(panic){assert(r.id==1);}",
        "pub fn finish(r:borrow R)->void{if r.id==1{return;}}",
    ] {
        rejects(
            &format!("pub resource R cleanup finish {{id:uint8}} {cleanup}"),
            "E0705",
        );
    }
}

#[test]
fn constants_and_bitwise_operators_are_width_checked() {
    accepts(
        r#"
        const FLAG:uint8=8;
        const LOW:int16=-32768;
        fn flag()->uint8(8..8){return FLAG;}
        fn low()->int16(-32768..-32768){return LOW;}
        fn bit(n:uint8(0..7))->uint8{return 1 << n;}
        fn checked(n:uint8)->uint8 effects(panic){return FLAG >> n;}
        fn invert(x:int32)->int32{return ~x;}
        fn require(x:uint8)->uint8 requires(x==FLAG){return x;}
        fn test_flag()->uint8{return require(FLAG);}
    "#,
    );
    for (src, msg) in [
        ("const X: uint8 = 256;", "out of range"),
        ("const X: uint8 = -1;", "out of range"),
        ("const X: str = 1;", "integer base type"),
        ("const X: int8=1; const X: int8=2;", "duplicate"),
        (
            "const X: byte = 1; fn f(X:byte)->byte{return X;}",
            "shadows",
        ),
        (
            "const X: int32 = 0; fn f()->uint8{return X;}",
            "expected uint8",
        ),
        ("fn f(x:uint8)->uint8{return x << 8;}", "E0101"),
        ("fn f(x:int8)->int8{return x >> -1;}", "E0101"),
        (
            "fn f(x:uint8)->uint8{return 1 << x;}",
            "missing effect 'panic'",
        ),
        (
            "fn f(x:uint8,y:uint16)->uint8{return x & y;}",
            "expected uint8",
        ),
        ("fn f(x:size)->size{return ~x;}", "fixed-width"),
        ("fn f(x:bool)->bool{return x | true;}", "fixed-width"),
    ] {
        rejects(src, msg);
    }
}

#[test]
fn buffers_require_exclusive_access_and_one_consumer() {
    for (src, msg) in [
        ("fn f(b:Buffer)->bytes{return freeze(b);}", "E0703"),
        (
            "fn f(b:Buffer)->void{release(move b);release(move b);}",
            "E0701",
        ),
        (
            "fn f(b:Buffer)->void{buffer_append(borrow b,freeze(move b));}",
            "E0704",
        ),
        (
            "fn f(b:Buffer)->size{return buffer_len(borrow b);}",
            "E0702",
        ),
        (
            "fn f(b:borrow Buffer)->bytes{return buffer_prefix(borrow b,1).data;}",
            "E0301",
        ),
        ("fn f(b:[Buffer])->void{}", "E0705"),
    ] {
        rejects(src, msg);
    }
}

#[test]
fn file_types_and_operations_require_an_import() {
    accepts("struct File{} struct Read{} fn read()->void{} fn close()->void{}");
    rejects("fn f()->File{return new File{};}", "unknown type");
    rejects("fn f()->bool{return read(\"x\").ok;}", "unknown function");
}

#[test]
fn standard_streams_require_an_import_and_checked_results() {
    accepts("struct Input{} fn stdin()->void{} fn piped()->void{} fn print()->void{} fn eprint()->void{}");
    rejects("fn f(x:Input)->void{}", "unknown type");
    for call in ["stdin()", "piped()", r#"print("x")"#, r#"eprint("x")"#] {
        rejects(&format!("fn f()->void{{{call};}}"), "unknown function");
    }
    for (body, message) in [
        ("fn f()->void{io.sl_piped();}", "private or unknown"),
        ("fn f(s:str)->void{io.print(s);}", "expected bytes"),
        (
            "fn f()->bool{return io.read_chunk(1).eof;}",
            "unchecked result field",
        ),
        (
            r#"fn f()->void{let out:io.Write=io.stdout("x");}"#,
            "unchecked result",
        ),
        (
            r#"fn f()->str{return io.stderr("x").error;}"#,
            "unchecked result field",
        ),
    ] {
        rejects(&format!("import std.io; {body}"), message);
    }
}

#[test]
fn child_processes_are_opaque_and_have_one_owner_until_wait() {
    accepts(
        r#"import std.process;
        fn run(program:bytes,args:[bytes])->process.Wait effects(io){
            let started:process.Spawn=process.spawn(program:program,args:args);
            if !started.ok {return new process.Wait.failure{error:started.error};}
            let child:process.Child=move started.child;
            return process.wait(move child);
        }"#,
    );
    for (body, error) in [
        ("fn f()->process.Child{return new process.Child{handle:1};}", "opaque type"),
        ("fn f(c:borrow process.Child)->int64{return c.handle;}", "private field"),
        ("fn f(c:process.Child)->void{release(move c);}", "only the defining module"),
        ("fn f()->int32{return process.current_pid();}", "missing effect 'io'"),
        (r#"fn f()->process.Wait{return process.run(program:"true",args:[]);}"#, "missing effect 'io'"),
        (r#"fn f()->void effects(io){let s:process.Spawn=process.spawn(program:"true",args:[]);if !s.ok{return;}}"#, "E0702"),
        ("fn f(c:borrow process.Child)->process.Wait effects(io){return process.wait(move c);}", "E0704"),
        ("fn f(c:process.Child)->bool effects(io){let r:process.Wait=process.wait(move c);return process.kill(borrow c).ok && r.ok;}", "E0701"),
        ("fn f(c:process.Child)->void effects(io){let r:process.Wait=process.wait(move c);}", "unchecked result"),
        (r#"fn f()->bytes effects(io){return process.output(program:"true",args:[]).stdout;}"#, "unchecked result field"),
    ] {
        rejects(&format!("import std.process; {body}"), error);
    }
}

#[test]
fn custom_effect_declarations_are_checked() {
    rejects("fn f()->void effects(log){}", "unknown effect");
    rejects("effect log; effect log;", "duplicate effect");
    rejects("effect panic;", "duplicate effect");
    rejects(
        "effect custom; fn f()->void effects(custom){}",
        "unused effect",
    );
}

#[test]
fn search_and_line_processing_do_not_require_panic() {
    accepts(
        r#"
        import std.byteops;
        import std.fs;
        import std.glob;
        import std.lines;
        import std.regex;
        fn find(data:bytes,pattern:bytes,start:size)->int64 requires(start<=len(data)) {
            return byteops.find(data:data, pattern:pattern, start:start);
        }
        fn search(pattern:bytes,s:bytes)->bool {
            let c:regex.Compiled=regex.compile(pattern:pattern,fixed:false,insensitive:false);
            if !c.ok {return false;}
            return regex.matches(re:c.re,line:s) || glob.matches(pattern:pattern,path:s)
                || byteops.contains(data:s,pattern:pattern);
        }
        fn read(s:bytes,start:$Index<s>)->lines.Line {
            return lines.next(data:s,start:start);
        }
        fn complete(s:bytes)->bytes {
            let end:size=lines.complete_prefix(s);
            return slice(s,0,end);
        }
        fn batch(f:borrow fs.File)->lines.Batch effects(io) {
            return lines.read_batch(file:borrow f,tail:"",limit:64);
        }
        fn until(f:borrow fs.File)->lines.Batch effects(io) {
            return lines.read_batch_until(file:borrow f,tail:"",limit:64,stop:0);
        }
    "#,
    );
    for src in [
        "import std.lines; fn f(s:bytes,n:size)->lines.Line{return lines.next(data:s,start:n);}",
        "import std.byteops; fn f(s:bytes,n:size)->int64{return byteops.find(data:s,pattern:s,start:n);}",
    ] {
        rejects(src, "missing effect 'panic' in 'f'");
    }
}
