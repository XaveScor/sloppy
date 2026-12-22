use super::{fs, Project};

#[test]
fn cursor_moves_reborrows_chunks_and_eof() {
    let p = Project::new();
    fs::write(p.0.join("input.bin"), [0, 255, 1, 2, 3, 4, 5]).unwrap();
    p.put("empty", "");
    p.put(
        "app.sloppy",
        r#"import std.fs;
fn main()->uint8{ try {
    let path:str="input.bin";
    let opened:fs.File=fs.open_read(bytes(path));
    try { panic(fs.read_chunk(file: borrow opened, limit: 0).data); }
    catch { (e:fs.FileError) {assert(len(e.message)>0);} }
    let first:fs.ReadChunk=fs.read_chunk(file: borrow opened, limit: 2);
    assert(!first.eof && first.data==b"\x00\xff");
    let file:fs.File=move opened;
    let second:fs.ReadChunk=fs.read_chunk(file: borrow file, limit: 2);
    assert(!second.eof && second.data==b"\x01\x02");
    let next:fs.File=move file;
    let tail:bytes=fs.read_all(borrow next);
    assert(tail==b"\x03\x04\x05");
    let again:bytes=fs.read_all(borrow next);
    assert(len(again)==0);
    let end:fs.ReadChunk=fs.read_chunk(file: borrow next, limit: 1);
    assert(end.eof && len(end.data)==0);
    fs.close(move next);
    assert(first.data==b"\x00\xff");

    let reopened:fs.File=fs.open_read(bytes(path));
    let whole:fs.ReadChunk=fs.read_chunk(file: borrow reopened, limit: 18446744073709551615);
    fs.close(move reopened);
    assert(!whole.eof && len(whole.data)==7);
    let empty:fs.File=fs.open_read("empty");
    let e:fs.ReadChunk=fs.read_chunk(file: borrow empty, limit: 8192);
    assert(e.eof && e.data=="");
    fs.close(move empty);
    return 0;
    } catch { (e:fs.FileError) {panic(e.message);} }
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
fn main()->uint8 { try {
    let paths:[bytes]=["missing","blob","exact","bad\0path"];
    for path in paths {
        try {
        let f:fs.File=fs.open_read(path);
        while true {
            let part:fs.ReadChunk=fs.read_chunk(file: borrow f, limit: 4096);
            if part.eof {
                assert(len(part.data)==0);
                break;
            }
            assert(len(part.data)>0 && len(part.data)<=4096);
            io.print(part.data);
        }
        fs.close(move f);
        } catch { (e:fs.FileError) {
            assert(len(e.message)>0 && (path=="missing" || path=="bad\0path"));
        } }
    }
    } catch { (e:io.WriteError) { panic(e.message); } }
    try {
        let dir:fs.File=fs.open_read(".");
        try { panic(fs.read_chunk(file:borrow dir,limit:2).data); }
        catch { (e:fs.FileError) {assert(len(e.message)>0);} }
        try { panic(fs.read_all(borrow dir)); }
        catch { (e:fs.FileError) {assert(len(e.message)>0);} }
        fs.close(move dir);
    } catch { (e:fs.FileError) {assert(len(e.message)>0);} }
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
fn main()->uint8{ try {
    try { fs.close(fs.open_read(b"raw-\xff")); panic("opened invalid path"); }
    catch { (e:fs.FileError) {assert(len(e.message)>0);} }
    let r:fs.File=fs.open_read(b"raw-\xef\xbf\xbd");
    let data:bytes=fs.read_all(borrow r);
    fs.close(move r);
    assert(data==b"\x80\x00");
    return 0;
    } catch { (e:fs.FileError) {panic(e.message);} }
}"#,
    );
    let out = p.cmd(&["run", "app.sloppy"]);
    assert!(out.status.success(), "{out:?}");
}
