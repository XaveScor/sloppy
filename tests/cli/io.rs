use super::{fs, Command, Project};
use std::io::{pipe, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::process::Stdio;
use std::time::Duration;

fn build(p: &Project, source: &str) -> Command {
    p.put("app.sloppy", source);
    let out = p.cmd(&["build", "app.sloppy", "-o", "app"]);
    assert!(out.status.success(), "{out:?}");
    Command::new(p.0.join("app"))
}

#[test]
fn redirected_files_preserve_bytes_offsets_and_eof() {
    let p = Project::new();
    let mut app = build(
        &p,
        r#"import std.io;
fn main()->uint8 effects(io, panic) {
    if io.piped() {
        assert(!io.read_chunk(0).ok);
        let first:io.ReadChunk = io.read_chunk(2);
        assert(first.ok && !first.eof && first.data == b"\0\xff");
        io.print(first.data);
        let rest:io.Input = io.stdin();
        assert(rest.ok && io.stdout(rest.data).ok);
        io.println("ёж");
        assert(io.stderr(b"\xff\0").ok);
        io.eprint("err");
        io.eprintln("");
    }
    let end:io.ReadChunk = io.read_chunk(9223372036854775807);
    assert(end.ok && end.eof && end.data == "");
    let again:io.Input = io.stdin();
    assert(again.ok && again.data == "");
    return 0;
}"#,
    );
    let empty = app.stdin(Stdio::null()).output().unwrap();
    assert!(empty.status.success(), "{empty:?}");
    assert!(empty.stdout.is_empty() && empty.stderr.is_empty());

    let path = p.0.join("input");
    let mut data = vec![0, 255];
    data.extend((0..2 * 65536 + 3).map(|i| i as u8));
    fs::write(&path, &data).unwrap();
    let out = app.stdin(fs::File::open(path).unwrap()).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    data.extend_from_slice("ёж\n".as_bytes());
    assert_eq!(out.stdout, data);
    assert_eq!(out.stderr, b"\xff\0err\n");
}

#[test]
fn a_short_read_and_an_unterminated_write_do_not_wait_for_eof() {
    let p = Project::new();
    let mut app = build(
        &p,
        r#"import std.io;
fn main()->uint8 effects(io, panic) {
    assert(io.piped());
    let part:io.ReadChunk = io.read_chunk(65536);
    assert(part.ok && !part.eof);
    io.print(part.data);
    let tail:io.Input = io.stdin();
    assert(tail.ok && tail.data == "tail");
    return 0;
}"#,
    );
    // The parent sends the tail only after the child answers on stdout.
    let (mut reader, writer) = UnixStream::pair().unwrap();
    reader
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut child = app
        .stdin(Stdio::piped())
        .stdout(OwnedFd::from(writer))
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    input.write_all(b"x").unwrap();
    let mut reply = [0];
    reader.read_exact(&mut reply).unwrap();
    assert_eq!(&reply, b"x");
    input.write_all(b"tail").unwrap();
    drop(input);
    assert!(child.wait().unwrap().success());
}

#[test]
fn broken_pipe_and_wrong_descriptor_modes_return_errors_or_panic_as_requested() {
    let p = Project::new();
    let mut app = build(
        &p,
        r#"import std.io;
fn failures()->bool effects(io) {
    let input:io.Input = io.stdin();
    if input.ok || len(input.error) == 0 { return false; }
    let out:io.Write = io.stdout("x");
    if out.ok || len(out.error) == 0 { return false; }
    let err:io.Write = io.stderr("x");
    return !err.ok && len(err.error) > 0;
}
fn main()->uint8 effects(args, io, panic) {
    if len(args()) > 0 {
        io.print("x");
        return 1;
    }
    if failures() { return 0; }
    return 2;
}"#,
    );
    let path = p.0.join("file");
    let (reader, writer) = pipe().unwrap();
    drop(reader);
    let status = app
        .stdin(fs::File::create(&path).unwrap())
        .stdout(writer)
        .stderr(fs::File::open(&path).unwrap())
        .status()
        .unwrap();
    assert!(status.success(), "{status}");

    let out = app.arg("panic").stderr(Stdio::piped()).output().unwrap();
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(
        !out.status.success() && err.contains("panic:") && err.contains("stdout:"),
        "{err}"
    );
}
