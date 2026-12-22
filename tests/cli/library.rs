use super::{fs, Command, Project};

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
fn main()->uint8 effects(io,panic) {
    let entries:fs.Directory=fs.list_dir("items");
    assert(entries.ok && len(entries.names)==5);
    let names:[bytes]=entries.names;
    assert(names[0]=="A" && names[1]=="a0" && names[2]=="broken" && names[3]=="link" && names[4]=="sub");
    let meta:fs.Info=fs.info("items/broken");
    assert(meta.ok && meta.link && !meta.file && !meta.dir);
    let data:fs.Read=fs.read("items/link");
    assert(data.ok && len(data.data)==131073 && data.data[131072]==255);
    let empty:fs.Read=fs.read("items/a0");
    assert(empty.ok && empty.data=="");
    let missing:fs.Read=fs.read("items/broken");
    assert(!missing.ok && len(missing.error)>0);
    let bad:fs.Directory=fs.list_dir("items/A");
    assert(!bad.ok && len(bad.error)>0);
    let file:fs.Info=fs.info("items/A");
    assert(file.ok && file.file && !file.link && !file.dir);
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
fn main()->uint8 effects(io,panic){
    let plain:process.Wait=process.run(program:"./plain",args:[]);
    assert(!plain.ok && len(plain.error)>0);
    let found:process.Output=process.output(program:"plain",args:[]);
    assert(!found.ok && len(found.error)>0);
    let done:process.Wait=process.run(program:"command",args:[]);
    assert(done.ok && done.status.code==23 && done.status.signal==0);
    return 0;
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
