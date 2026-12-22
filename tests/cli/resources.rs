use super::{fs, Project};

#[test]
fn cursor_moves_reborrows_chunks_and_eof() {
    let p = Project::new();
    fs::write(p.0.join("input.bin"), [0, 255, 1, 2, 3, 4, 5]).unwrap();
    p.put("empty", "");
    p.put(
        "app.sloppy",
        r#"import std.fs;
fn main()->uint8 effects(io,panic){
    let path:str="input.bin";
    let opened:fs.OpenFile=fs.open_read(bytes(path));
    if !opened.ok {panic(opened.error);}
    let zero:fs.ReadChunk=fs.read_chunk(file: borrow opened.file, limit: 0);
    assert(!zero.ok && len(zero.error)>0);
    let first:fs.ReadChunk=fs.read_chunk(file: borrow opened.file, limit: 2);
    assert(first.ok && !first.eof && first.data==b"\x00\xff");
    let file:fs.File=move opened.file;
    let second:fs.ReadChunk=fs.read_chunk(file: borrow file, limit: 2);
    assert(second.ok && !second.eof && second.data==b"\x01\x02");
    let next:fs.File=move file;
    let tail:fs.Read=fs.read_all(borrow next);
    assert(tail.ok && tail.data==b"\x03\x04\x05");
    let again:fs.Read=fs.read_all(borrow next);
    assert(again.ok && len(again.data)==0);
    let end:fs.ReadChunk=fs.read_chunk(file: borrow next, limit: 1);
    assert(end.ok && end.eof && len(end.data)==0);
    fs.close(move next);
    assert(first.data==b"\x00\xff");

    let reopened:fs.OpenFile=fs.open_read(bytes(path));
    assert(reopened.ok);
    let whole:fs.ReadChunk=fs.read_chunk(file: borrow reopened.file, limit: 9223372036854775807);
    fs.close(move reopened.file);
    assert(whole.ok && !whole.eof && len(whole.data)==7);
    let empty:fs.OpenFile=fs.open_read("empty");
    assert(empty.ok);
    let e:fs.ReadChunk=fs.read_chunk(file: borrow empty.file, limit: 8192);
    assert(e.ok && e.eof && e.data=="");
    fs.close(move empty.file);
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
        r#"import std.fs; import std.io;
fn main()->uint8 effects(io,panic) {
    let paths:[bytes]=["missing","blob","exact","bad\0path"];
    for path in paths {
        let r:fs.OpenFile=fs.open_read(path);
        if !r.ok {
            assert(len(r.error)>0 && (path=="missing" || path=="bad\0path"));
            continue;
        }
        let f:fs.File=move r.file;
        while true {
            let part:fs.ReadChunk=fs.read_chunk(file: borrow f, limit: 4096);
            if !part.ok {panic(part.error);}
            if part.eof {
                assert(len(part.data)==0);
                break;
            }
            assert(len(part.data)>0 && len(part.data)<=4096);
            io.print(part.data);
        }
        fs.close(move f);
    }
    let dir:fs.OpenFile=fs.open_read(".");
    if dir.ok {
        let chunk:fs.ReadChunk=fs.read_chunk(file: borrow dir.file, limit: 2);
        assert(!chunk.ok && len(chunk.error)>0);
        let all:fs.Read=fs.read_all(borrow dir.file);
        assert(!all.ok && len(all.error)>0);
        fs.close(move dir.file);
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
        r#"module files; import std.fs;
pub result Handle{success{item:fs.File,label:str}failure{reason:str}}
pub fn wrap(r:fs.OpenFile)->Handle{
    if !r.ok{return new Handle.failure{reason:r.error};}
    return new Handle.success{item:move r.file,label:"input"};
}
pub fn pass(f:fs.File)->fs.File{return move f;}
pub fn chunk(f:borrow fs.File,n:size)->fs.ReadChunk effects(io){return fs.read_chunk(file: borrow f, limit: n);}
pub fn remaining(f:fs.File)->fs.Read effects(io){
    let data:fs.Read=fs.read_all(borrow f);
    fs.close(move f);
    return data;
}"#,
    );
    p.put(
        "app.sloppy",
        r#"import files; import std.fs;
fn open(path:bytes)->files.Handle effects(io){
    let r:fs.OpenFile=fs.open_read(path);
    return files.wrap(move r);
}
fn next(f:borrow fs.File)->fs.ReadChunk effects(io){
    return files.chunk(n:2,f:borrow f);
}
fn finish(h:files.Handle)->fs.Read effects(io,panic){
    if !h.ok {return new fs.Read.failure{error:h.reason};}
    assert(h.label=="input" && h.label=="input");
    let a:fs.ReadChunk=next(borrow h.item);
    assert(a.ok && a.data=="ab");
    let b:fs.ReadChunk=next(borrow h.item);
    assert(b.ok && b.data=="cd");
    return files.remaining(files.pass(move h.item));
}"#,
    );
    p.put(
        "app.test.sloppy",
        r#"
test success effects(io,panic){
    let data:fs.Read=finish(open("input"));
    assert(data.ok && data.data=="efgh");
}
test failure effects(io,panic){
    let data:fs.Read=finish(open("absent"));
    assert(!data.ok && len(data.error)>0);
}"#,
    );
    for name in ["files.sloppy", "app.sloppy", "app.test.sloppy"] {
        let out = p.cmd(&["fmt", name]);
        assert!(out.status.success(), "{out:?}");
        assert!(p.cmd(&["fmt", "--check", name]).status.success());
    }
    let formatted = fs::read_to_string(p.0.join("app.sloppy")).unwrap();
    for fragment in ["f: borrow fs.File", "f: borrow f", "move h.item", "move r"] {
        assert!(formatted.contains(fragment), "{formatted}");
    }
    let out = p.cmd(&["inspect", "app.sloppy"]);
    assert!(out.status.success(), "{out:?}");
    let json = String::from_utf8(out.stdout).unwrap();
    for fragment in [
        r#""name":"files.Handle","public":true,"linear":true"#,
        r#""type":"std.fs.File","linear":true,"mode":"borrow""#,
        r#""type":"std.fs.File","linear":true,"mode":"move""#,
        r#""type":"std.fs.OpenFile","linear":true,"mode":"move""#,
        r#""return":"files.Handle","return_linear":true"#,
        r#""return":"std.fs.ReadChunk","effects":["io"]"#,
    ] {
        assert!(json.contains(fragment), "{json}");
    }
    let out = p.cmd(&["test", "app.sloppy"]);
    assert!(out.status.success(), "{out:?}");
    p.put(
        "app.test.sloppy",
        r#"test leak effects(io) {let h:files.Handle=open("input");if !h.ok{return;}}"#,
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
        r#"import std.fs;
fn one(f:borrow fs.File)->bytes effects(io,panic){
    let r:fs.ReadChunk=fs.read_chunk(file: borrow f, limit: 1);
    assert(r.ok);
    return r.data;
}
fn pair(first:borrow fs.File,previous:bytes)->bytes effects(io,panic){
    return previous+one(borrow first);
}
fn both(first:borrow fs.File,second:borrow fs.File)->bytes effects(io,panic){
    return one(borrow first)+one(borrow second);
}
fn finish(f:fs.File)->bool effects(io){fs.close(move f);return true;}
fn main()->uint8 effects(io,panic){
    let a:fs.OpenFile=fs.open_read("a");
    let b:fs.OpenFile=fs.open_read("b");
    assert(a.ok && b.ok);
    assert(pair(previous:one(borrow a.file),first:borrow a.file)=="AB");
    assert(both(second:borrow b.file,first:borrow a.file)=="CX");
    let x:fs.File=move a.file;
    let y:fs.File=move b.file;
    assert(both(first:borrow x,second:borrow y)=="DY");
    fs.close(move x);
    fs.close(move y);
    let c:fs.OpenFile=fs.open_read("a");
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
        r#"import std.fs;fn bad(f:fs.File)->void effects(io){
    fs.close(move f);
    fs.close(move f);
}
fn leak(f:fs.File)->void {}
fn reader(f:borrow fs.File)->fs.Read{return fs.read_all(borrow f);}
fn top(f:borrow fs.File)->fs.Read{return reader(borrow f);}"#,
    );
    let out = p.cmd(&["check", "--json", "app.sloppy"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stderr.is_empty());
    let json = String::from_utf8(out.stdout).unwrap();
    for part in [
        r#""code":"E0701""#,
        r#""code":"E0702""#,
        r#""function":"bad""#,
        r#""location":{"file":"app.sloppy","line":3,"column":14}"#,
        r#""label":"binding","location":{"file":"app.sloppy","line":1"#,
        r#""label":"move","location":{"file":"app.sloppy","line":2"#,
        r#""chain":["top","reader","std.fs.read_all","std.fs.read_chunk"]"#,
    ] {
        assert!(json.contains(part), "{json}");
    }
    for i in 1..=7 {
        let out = p.cmd(&["explain", &format!("E070{i}")]);
        assert!(out.status.success(), "{out:?}");
    }
    p.check_error(
        "import std.fs; fn f(x:fs.File)->void effects(io){fs.close(move x);fs.close(move x);}",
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
        p.put("app.sloppy", &format!("fn {name}()->void{{}}"));
        assert!(p.cmd(&["check", "app.sloppy"]).status.success(), "{name}");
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
        r#"import std.fs;
fn main()->uint8 effects(io,panic){
    let invalid:fs.OpenFile=fs.open_read(b"raw-\xff");
    assert(!invalid.ok && len(invalid.error)>0);
    let r:fs.OpenFile=fs.open_read(b"raw-\xef\xbf\xbd");
    assert(r.ok);
    let data:fs.Read=fs.read_all(borrow r.file);
    fs.close(move r.file);
    assert(data.ok && data.data==b"\x80\x00");
    return 0;
}"#,
    );
    let out = p.cmd(&["run", "app.sloppy"]);
    assert!(out.status.success(), "{out:?}");
}
