use super::{fs, Project};

#[test]
fn cursor_moves_reborrows_chunks_and_eof() {
    let p = Project::new();
    fs::write(p.0.join("input.bin"), [0, 255, 1, 2, 3, 4, 5]).unwrap();
    p.put("empty", "");
    p.put(
        "app.sloppy",
        r#"
fn main()->uint8 effects(fs,panic){
    let path:str="input.bin";
    let opened:OpenFile=open_read(path);
    if !opened.ok {panic(opened.error);}
    let zero:ReadChunk=read_chunk(borrow opened.file,0);
    assert(!zero.ok && len(zero.error)>0);
    let first:ReadChunk=read_chunk(borrow opened.file,2);
    assert(first.ok && !first.eof && first.data==b"\x00\xff");
    let file:File=move opened.file;
    let second:ReadChunk=read_chunk(borrow file,2);
    assert(second.ok && !second.eof && second.data==b"\x01\x02");
    let next:File=move file;
    let tail:Read=read_all(borrow next);
    assert(tail.ok && tail.data==b"\x03\x04\x05");
    let again:Read=read_all(borrow next);
    assert(again.ok && len(again.data)==0);
    let end:ReadChunk=read_chunk(borrow next,1);
    assert(end.ok && end.eof && len(end.data)==0);
    close(move next);
    assert(first.data==b"\x00\xff");

    let reopened:OpenFile=open_read(bytes(path));
    assert(reopened.ok);
    let whole:ReadChunk=read_chunk(borrow reopened.file,9223372036854775807);
    close(move reopened.file);
    assert(whole.ok && !whole.eof && len(whole.data)==7);
    let empty:OpenFile=open_read("empty");
    assert(empty.ok);
    let e:ReadChunk=read_chunk(borrow empty.file,8192);
    assert(e.ok && e.eof && e.data=="");
    close(move empty.file);
    return 0;
}"#,
    );
    let out = p.cmd(&["run", "app.sloppy"]);
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn stream_with_multiple_files_short_final_chunk_and_io_errors() {
    let p = Project::new();
    let data: Vec<u8> = (0..32771).map(|n| n as u8).collect();
    fs::write(p.0.join("blob"), &data).unwrap();
    fs::write(p.0.join("exact"), &data[..8192]).unwrap();
    p.put(
        "app.sloppy",
        r#"
fn main()->uint8 effects(fs,io,panic) {
    let paths:[bytes]=["missing","blob","exact","bad\0path"];
    for path in paths {
        let r:OpenFile=open_read(path);
        if !r.ok {
            assert(len(r.error)>0 && (path=="missing" || path=="bad\0path"));
            continue;
        }
        let f:File=move r.file;
        while true {
            let part:ReadChunk=read_chunk(borrow f,4096);
            if !part.ok {panic(part.error);}
            if part.eof {
                assert(len(part.data)==0);
                break;
            }
            assert(len(part.data)>0 && len(part.data)<=4096);
            print(part.data);
        }
        close(move f);
    }
    let dir:OpenFile=open_read(".");
    if dir.ok {
        let chunk:ReadChunk=read_chunk(borrow dir.file,2);
        assert(!chunk.ok && len(chunk.error)>0);
        let all:Read=read_all(borrow dir.file);
        assert(!all.ok && len(all.error)>0);
        close(move dir.file);
    } else {
        assert(len(dir.error)>0);
    }
    return 0;
}"#,
    );
    let out = p.cmd(&["run", "app.sloppy"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, [&data[..], &data[..8192]].concat());
}

#[test]
fn linear_interfaces_across_modules_and_adjacent_tests() {
    let p = Project::new();
    p.put("input", "abcdefgh");
    p.put(
        "files.sloppy",
        r#"module files;
pub result Handle{success{item:File,label:str}failure{reason:str}}
pub fn wrap(r:OpenFile)->Handle{
    if !r.ok{return new Handle.failure{reason:r.error};}
    return new Handle.success{item:move r.file,label:"input"};
}
pub fn pass(f:File)->File{return move f;}
pub fn chunk(f:borrow File,n:size)->ReadChunk effects(fs){return read_chunk(borrow f,n);}
pub fn remaining(f:File)->Read effects(fs){
    let data:Read=read_all(borrow f);
    close(move f);
    return data;
}"#,
    );
    p.put(
        "app.sloppy",
        r#"import files;
fn open(path:bytes)->files.Handle effects(fs){
    let r:OpenFile=open_read(path);
    return files.wrap(move r);
}
fn next(f:borrow File)->ReadChunk effects(fs){
    return files.chunk(n:2,f:borrow f);
}
fn finish(h:files.Handle)->Read effects(fs,panic){
    if !h.ok {return new Read.failure{error:h.reason};}
    assert(h.label=="input" && h.label=="input");
    let a:ReadChunk=next(borrow h.item);
    assert(a.ok && a.data=="ab");
    let b:ReadChunk=next(borrow h.item);
    assert(b.ok && b.data=="cd");
    return files.remaining(files.pass(move h.item));
}"#,
    );
    p.put(
        "app.test.sloppy",
        r#"
test success effects(fs,panic){
    let data:Read=finish(open("input"));
    assert(data.ok && data.data=="efgh");
}
test failure effects(fs,panic){
    let data:Read=finish(open("absent"));
    assert(!data.ok && len(data.error)>0);
}"#,
    );
    for name in ["files.sloppy", "app.sloppy", "app.test.sloppy"] {
        let out = p.cmd(&["fmt", name]);
        assert!(out.status.success(), "{out:?}");
        assert!(p.cmd(&["fmt", "--check", name]).status.success());
    }
    let formatted = fs::read_to_string(p.0.join("app.sloppy")).unwrap();
    for fragment in ["f: borrow File", "f: borrow f", "move h.item", "move r"] {
        assert!(formatted.contains(fragment), "{formatted}");
    }
    let out = p.cmd(&["inspect", "app.sloppy"]);
    assert!(out.status.success(), "{out:?}");
    let json = String::from_utf8(out.stdout).unwrap();
    for fragment in [
        r#""name":"files.Handle","public":true,"linear":true"#,
        r#""type":"File","linear":true,"mode":"borrow""#,
        r#""type":"File","linear":true,"mode":"move""#,
        r#""type":"OpenFile","linear":true,"mode":"move""#,
        r#""return":"files.Handle","return_linear":true"#,
    ] {
        assert!(json.contains(fragment), "{json}");
    }
    let out = p.cmd(&["test", "app.sloppy"]);
    assert!(out.status.success(), "{out:?}");
    p.put(
        "app.test.sloppy",
        r#"test leak effects(fs) {let h:files.Handle=open("input");if !h.ok{return;}}"#,
    );
    let out = p.cmd(&["check", "app.test.sloppy", "--json"]);
    assert_eq!(out.status.code(), Some(2));
    let json = String::from_utf8(out.stdout).unwrap();
    assert!(
        json.contains("E0702") && json.contains("app.test.sloppy"),
        "{json}"
    );
}

#[test]
fn native_nested_argument_order_and_distinct_loans() {
    let p = Project::new();
    p.put("a", "ABCD");
    p.put("b", "XY");
    p.put(
        "app.sloppy",
        r#"
fn one(f:borrow File)->bytes effects(fs,panic){
    let r:ReadChunk=read_chunk(borrow f,1);
    assert(r.ok);
    return r.data;
}
fn pair(first:borrow File,previous:bytes)->bytes effects(fs,panic){
    return previous+one(borrow first);
}
fn both(first:borrow File,second:borrow File)->bytes effects(fs,panic){
    return one(borrow first)+one(borrow second);
}
fn finish(f:File)->bool effects(fs){close(move f);return true;}
fn main()->uint8 effects(fs,panic){
    let a:OpenFile=open_read("a");
    let b:OpenFile=open_read("b");
    assert(a.ok && b.ok);
    assert(pair(previous:one(borrow a.file),first:borrow a.file)=="AB");
    assert(both(second:borrow b.file,first:borrow a.file)=="CX");
    let x:File=move a.file;
    let y:File=move b.file;
    assert(both(first:borrow x,second:borrow y)=="DY");
    close(move x);
    close(move y);
    let c:OpenFile=open_read("a");
    assert(c.ok && finish(move c.file));
    return 0;
}"#,
    );
    let out = p.cmd(&["run", "app.sloppy"]);
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn ownership_diagnostics_include_original_locations() {
    let p = Project::new();
    p.put(
        "app.sloppy",
        r#"fn bad(f:File)->void effects(fs){
    close(move f);
    close(move f);
}
fn leak(f:File)->void {}
fn reader(f:borrow File)->Read{return read_all(borrow f);}
fn top(f:borrow File)->Read{return reader(borrow f);}"#,
    );
    let out = p.cmd(&["check", "--json", "app.sloppy"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stderr.is_empty());
    let json = String::from_utf8(out.stdout).unwrap();
    for part in [
        r#""code":"E0701""#,
        r#""code":"E0702""#,
        r#""function":"bad""#,
        r#""location":{"file":"app.sloppy","line":3,"column":11}"#,
        r#""label":"binding","location":{"file":"app.sloppy","line":1"#,
        r#""label":"move","location":{"file":"app.sloppy","line":2"#,
        r#""chain":["top","reader"]"#,
    ] {
        assert!(json.contains(part), "{json}");
    }
    for i in 1..=7 {
        let out = p.cmd(&["explain", &format!("E070{i}")]);
        assert!(out.status.success(), "{out:?}");
    }
    p.check_error(
        "fn f(x:File)->void effects(fs){close(move x);close(move x);}",
        "move at app.sloppy:",
    );
    for name in [
        "open_read",
        "read_chunk",
        "read_all",
        "close",
        "OpenFile",
        "ReadChunk",
    ] {
        p.check_error(&format!("fn {name}()->void{{}}"), "reserved declaration");
    }
}

#[cfg(unix)]
#[test]
fn byte_paths_are_not_converted_to_utf8() {
    let p = Project::new();
    // Some filesystems reject non-UTF-8 names. A lossy conversion would
    // silently open the following, different file on any Unix system.
    fs::write(p.0.join("raw-\u{fffd}"), b"\x80\0").unwrap();
    p.put(
        "app.sloppy",
        r#"
fn main()->uint8 effects(fs,panic){
    let invalid:OpenFile=open_read(b"raw-\xff");
    assert(!invalid.ok && len(invalid.error)>0);
    let r:OpenFile=open_read(b"raw-\xef\xbf\xbd");
    assert(r.ok);
    let data:Read=read_all(borrow r.file);
    close(move r.file);
    assert(data.ok && data.data==b"\x80\x00");
    return 0;
}"#,
    );
    let out = p.cmd(&["run", "app.sloppy"]);
    assert!(out.status.success(), "{out:?}");
}
