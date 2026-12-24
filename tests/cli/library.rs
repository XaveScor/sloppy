use super::{fs, Command, Project};

#[cfg(unix)]
#[test]
fn astik_library_suites_run_with_the_default_backend() {
    // The native SQLite and zlib bindings need a trusted standard library root.
    let std = Project::new();
    fs::copy("std/byteops.sloppy", std.0.join("byteops.sloppy")).unwrap();
    for lib in ["sha256", "sqlite", "zlib"] {
        for entry in fs::read_dir(format!("libs/{lib}")).unwrap() {
            let file = entry.unwrap();
            fs::copy(file.path(), std.0.join(file.file_name())).unwrap();
        }
    }
    let status = Command::new(env!("CARGO_BIN_EXE_sloppy"))
        .env("SLOPPY_STD", &std.0)
        .current_dir(&std.0)
        .args(["test", ".", "--no-cache"])
        .status()
        .unwrap();
    assert!(status.success());
}

#[cfg(unix)]
#[test]
fn files_are_a_library_and_paths_preserve_byte_order_and_links() {
    let p = Project::new();
    fs::create_dir_all(p.0.join("items/sub")).unwrap();
    fs::write(p.0.join("items/A"), vec![255u8; 131073]).unwrap();
    p.put("items/a0", "");
    std::os::unix::fs::symlink("absent", p.0.join("items/broken")).unwrap();
    std::os::unix::fs::symlink("A", p.0.join("items/link")).unwrap();
    p.put("app.sloppy",r#"import std.fs;
fn main()->uint8 {
    return try run() match {(e:fs.FileError)=>{panic(e.message);}};
}
fn broken()->bool {
    panic(try fs.read("items/broken") match {(e:fs.FileError)=>return e.missing && len(e.message)>0});
}
fn not_dir()->bool {
    panic(text(len(try fs.list_dir("items/A") match {(e:fs.FileError)=>return len(e.message)>0})));
}
fn run()->Result<uint8,fs.FileError> {
        let names:[bytes]=try fs.list_dir("items");
        assert(len(names)==5);
        assert(names[0]=="A" && names[1]=="a0" && names[2]=="broken" && names[3]=="link" && names[4]=="sub");
        let meta:fs.Info=try fs.info("items/broken");
        assert(meta.link && !meta.file && !meta.dir);
        let data:bytes=try fs.read("items/link");
        assert(len(data)==131073 && data[131072]==255);
        assert(try fs.read("items/a0")=="");
        assert(broken() && not_dir());
        let file:fs.Info=try fs.info("items/A");
        assert(file.file && !file.link && !file.dir);
        return 0;

}"#);
    let out = p.cmd(&["run", "app.sloppy"]);
    assert!(out.status.success(), "{out:?}");
}

#[cfg(unix)]
#[test]
fn process_run_inherits_stdio_cwd_and_environment_without_implicit_shell() {
    use std::os::unix::fs::PermissionsExt;

    let p = Project::new();
    p.put("input", "from stdin\n");
    p.put("plain", "exit 42\n");
    p.put(
        "command",
        "#!/bin/sh\nread -r line\nprintf '%s' \"$line\"\nprintf '%s' \"$SLOPPY_CHILD\" >&2\nexit 23\n",
    );
    for name in ["plain", "command"] {
        fs::set_permissions(p.0.join(name), fs::Permissions::from_mode(0o755)).unwrap();
    }
    p.put(
        "app.sloppy",
        r#"import std.process;
fn main()->uint8{
    assert(run_fails() && output_fails());
    let done:process.Status=try process.run(program:"command",arguments:[]) match {
        (e:process.ProcessError)=>{panic(e.message);},
    };
    assert(done.code==23 && done.signal==0);
    return 0;
}
fn run_fails()->bool {
    panic(text((try process.run(program:"./plain",arguments:[]) match {
        (e:process.ProcessError)=>return len(e.message)>0,
    }).code));
}
fn output_fails()->bool {
    panic((try process.output(program:"plain",arguments:[]) match {
        (e:process.ProcessError)=>return len(e.message)>0,
    }).stdout);
}"#,
    );
    let out = p.cmd(&["build", "app.sloppy", "-o", "app"]);
    assert!(out.status.success(), "{out:?}");
    let out = Command::new(p.0.join("app"))
        .current_dir(&p.0)
        .env("PATH", "missing:.:/usr/bin:/bin")
        .env("SLOPPY_CHILD", "from env")
        .stdin(fs::File::open(p.0.join("input")).unwrap())
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, b"from stdin");
    assert_eq!(out.stderr, b"from env");
}

#[cfg(unix)]
#[test]
fn async_http_get_preserves_binary_data_and_error_status() {
    for backend in ["rust", "llvm"] {
        check_http_get(backend);
    }
}

#[cfg(unix)]
fn check_http_get(backend: &str) {
    use std::io::{BufRead, BufReader, ErrorKind, Write};
    use std::net::TcpListener;
    use std::time::{Duration, Instant};

    let p = Project::new();
    p.put(
        "app.sloppy",
        r#"import std.http;
async fn main()->uint8 {
    let argv:[bytes]=args();
    assert(len(argv)==1);
    let url:str=try utf8(argv[0]) match {(e:Utf8Error)=>{panic(e.message);}};
    let res:http.Response=try await http.get(url) match {(http_error:http.Error)=>{panic(http_error.message);}};
    assert(res.status==404 && res.body==b"a\0\xff200");
    return 0;
}"#,
    );
    let out = p.cmd(&["build", "app.sloppy", "--backend", backend, "-o", "app"]);
    assert!(out.status.success(), "{out:?}");

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/items?x=[1-2]", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let mut child = Command::new(p.0.join("app"))
        .arg(url)
        .env_clear()
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut socket = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                if let Some(status) = child.try_wait().unwrap() {
                    panic!("client exited before connecting: {status}");
                }
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("timeout waiting for local client");
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => panic!("{e}"),
        }
    };
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut lines = BufReader::new(&socket).lines();
    assert_eq!(
        lines.next().unwrap().unwrap(),
        "GET /items?x=[1-2] HTTP/1.1"
    );
    for line in lines {
        if line.unwrap().is_empty() {
            break;
        }
    }
    socket
        .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 6\r\n\r\na\0\xff200")
        .unwrap();
    drop(socket);
    assert!(child.wait().unwrap().success());
}
