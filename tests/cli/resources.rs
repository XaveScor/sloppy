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
