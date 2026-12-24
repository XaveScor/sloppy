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
fn main()->uint8 {
    return try run() match {
        (e:io.ReadError)=>{panic(e.message);},
        (write_error:io.WriteError)=>{panic(write_error.message);},
    };
}
fn reject_empty_chunk()->bool {
    panic((try io.read_chunk(0) match { (e:io.ReadError)=>return len(e.message)>0 }).data);
}
fn run()->Result<uint8,io.ReadError|io.WriteError> {
    if io.piped() {
        assert(reject_empty_chunk());
        let first:io.ReadChunk = try io.read_chunk(2);
        assert(!first.eof && first.data == b"\0\xff");
        try io.print(first.data);
        let rest:bytes=try io.stdin();
        try io.stdout(rest);
        try io.println("ёж");
        try io.stderr(b"\xff\0");
        try io.eprint("err");
        try io.eprintln("");
    }
    let end:io.ReadChunk = try io.read_chunk(18446744073709551615);
    assert(end.eof && end.data == "");
    assert(try io.stdin() == "");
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
fn main()->uint8 {
    return try run() match {
        (e:io.ReadError)=>{panic(e.message);},
        (write_error:io.WriteError)=>{panic(write_error.message);},
    };
}
fn run()->Result<uint8,io.ReadError|io.WriteError> {
    assert(io.piped());
    let part:io.ReadChunk = try io.read_chunk(65536);
    assert(!part.eof);
    try io.print(part.data);
    assert(try io.stdin() == "tail");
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
fn main()->uint8 {
    if len(args())>0 {
        try io.print("x") match { (e:io.WriteError)=>{panic("stdout: " + e.message);} };
        return 1;
    }
    assert(read_fails());
    if !stdout_fails() {return 2;}
    if !stderr_fails() {return 3;}
    return 0;
}
fn read_fails()->bool {
    panic(try io.stdin() match {(e:io.ReadError)=>return len(e.message)>0});
}
fn stdout_fails()->bool {
    try io.stdout("x") match {(e:io.WriteError)=>return len(e.message)>0};
    return false;
}
fn stderr_fails()->bool {
    try io.stderr("x") match {(e:io.WriteError)=>return len(e.message)>0};
    return false;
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
