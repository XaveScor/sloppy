use super::{fs, Command, Output, Project};

fn sys(p: &Project, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sloppy"))
        .current_dir(&p.0)
        .env("SLOPPY_STD", p.0.join("sys"))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn search_library_enforces_public_contracts() {
    let p = Project::new();
    for (source, error) in [
        (
            r#"import std.byteops;
fn f()->int64 effects(panic){return byteops.find(data:"a",pattern:"a",start:2);}"#,
            "precondition of 'std.byteops.find' is false",
        ),
        (
            r#"import std.lines;
fn f()->lines.Line effects(panic){return lines.next(data:"a",start:1);}"#,
            "precondition of 'std.lines.next' is false",
        ),
        (
            "import std.regex; fn f(re:regex.Regex)->bytes{return re.literal;}",
            "private field",
        ),
        (
            "import std.regex; fn f()->regex.Regex{return new regex.Regex{};}",
            "opaque type",
        ),
        (
            "import std.regex; fn f(re:regex.Inst)->byte{return re.op;}",
            "private or unknown declaration",
        ),
        (
            r#"import std.regex;
fn f()->regex.Regex effects(panic){
    return regex.compile(pattern:"a",fixed:false,insensitive:false).re;
}"#,
            "E0301",
        ),
    ] {
        p.check_error(source, error);
    }
}

#[test]
fn nested_modules_constants_and_opaque_records() {
    let p = Project::new();
    fs::create_dir_all(p.0.join("pkg/core")).unwrap();
    p.put(
        "pkg/core/tickets.sloppy",
        r#"module tickets;
pub const LIMIT: uint8 = 7;
const MASK:uint8=15;
type Key=uint8;
pub struct Label {visible: uint8, private key: Key}
pub resource Ticket {number:uint8}
pub fn make()->Label{return new Label{visible:LIMIT,key:Key(MASK)};}
pub fn issue(label:Label)->Ticket{return new Ticket{number:uint8(label.key)};}
pub fn use_ticket(t:Ticket)->uint8{
    let n:uint8=t.number;
    release(move t);
    return n;
}"#,
    );
    let header = "import pkg.core.tickets;";
    p.put(
        "app.sloppy",
        r#"import pkg.core.tickets;
fn main()->uint8 effects(panic){
    let label:tickets.Label=tickets.make();
    let ticket:tickets.Ticket=tickets.issue(label);
    assert(label.visible==tickets.LIMIT);
    assert(tickets.use_ticket(move ticket)==15);
    return 0;
}"#,
    );
    let out = p.cmd(&["run", "app.sloppy"]);
    assert!(out.status.success(), "{out:?}");
    let out = p.cmd(&["inspect", "app.sloppy"]);
    let json = String::from_utf8(out.stdout).unwrap();
    for needle in [
        "pkg.core.tickets.LIMIT",
        "pkg.core.tickets.Ticket",
        "\"resource\":true",
        "\"opaque\":true",
        "visible",
    ] {
        assert!(json.contains(needle), "{json}");
    }
    for needle in ["MASK", "key", "number", "Key"] {
        assert!(!json.contains(needle), "{json}");
    }
    for (body, err) in [
        (
            "fn x()->tickets.Label{return new tickets.Label{visible:2};}",
            "opaque type",
        ),
        (
            "fn x()->tickets.Ticket{return new tickets.Ticket{number:4};}",
            "opaque type",
        ),
        (
            "fn x(t:borrow tickets.Ticket)->uint8{return t.number;}",
            "private field",
        ),
        (
            "fn x(t:tickets.Ticket)->void{release(move t);}",
            "only the defining module",
        ),
        (
            "fn x(a:tickets.Label)->uint8{return uint8(a.key);}",
            "private field",
        ),
        (
            "fn x()->tickets.Label{var a:tickets.Label=tickets.make();a.key=1;return a;}",
            "private field",
        ),
        ("fn x()->uint8{return tickets.MASK;}", "private or unknown"),
        ("import other.tickets;", "duplicate import"),
    ] {
        p.check_error(&format!("{header}{body}"), err);
    }
}

#[test]
fn buffer_snapshots_bits_and_shift_guards() {
    let p = Project::new();
    p.put(
        "app.sloppy",
        r#"
const HIGH: uint8 = 128;
fn shift(n:uint8)->uint8 effects(panic){return HIGH >> n;}
fn main()->uint8 effects(args,panic){
    if len(args())>0{return shift(8);}
    let b:Buffer=buffer(2);
    let old:BufferPart=buffer_prefix(borrow b,2);
    buffer_append(borrow b,b"\xff\0");
    assert(buffer_len(borrow b)==4);
    let bad:BufferPart=buffer_prefix(borrow b,5);
    assert(!bad.ok && len(bad.error)>0);
    let data:bytes=freeze(move b);
    assert(old.ok && old.data==b"\0\0" && data==b"\0\0\xff\0");
    assert(shift(7)==1 && (HIGH << 1)==0 && ~HIGH==127);
    assert((HIGH | 1 ^ 6 & 3)==131);
    assert((int8(-2) >> 1)==-1);
    return 0;
}"#,
    );
    for args in [
        &["fmt", "app.sloppy"][..],
        &["fmt", "--check", "app.sloppy"],
        &["build", "app.sloppy", "-o", "runbits"],
    ] {
        let out = p.cmd(args);
        assert!(out.status.success(), "{out:?}");
    }
    let binary = p.0.join("runbits");
    let out = Command::new(&binary).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let out = Command::new(binary).arg("bad").output().unwrap();
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("integer out of range 0..7"),
        "{out:?}"
    );
}

#[test]
fn a_different_standard_library_can_bind_c_and_declare_an_effect() {
    let p = Project::new();
    fs::create_dir_all(p.0.join("sys/os")).unwrap();
    p.put(
        "sys/os/device.sloppy",
        r#"module device;
pub effect device_io;
extern "C" fn transfer(src:bytes,dst:borrow Buffer)->int32 effects(device_io);
extern "C" fn bump(value:uint8)->void effects(device_io);
extern "C" fn count()->uint8 effects(device_io);
pub resource Device cleanup dispose {unit:uint8}
fn dispose(d:borrow Device)->void effects(device_io){bump(d.unit);}
pub fn make()->Device{return new Device{unit:3};}
pub fn finish(d:Device)->void effects(device_io){release(move d);}
pub fn total()->uint8 effects(device_io){return count();}
pub fn copy(src:bytes,dst:borrow Buffer)->int32 effects(device_io){
    return transfer(src:src,dst:borrow dst);
}"#,
    );
    p.put("sys/os/device.c", "#error wrong target");
    p.put(
        &format!("sys/os/device.{}.c", std::env::consts::FAMILY),
        r#"
#include <stdint.h>
#include <stddef.h>
#include <string.h>
static uint8_t counter;
void bump(uint8_t value) {counter += value;}
uint8_t count(void) {return counter;}
int32_t transfer(const uint8_t *src, size_t n, uint8_t *dst, size_t cap) {
    if (n > cap || src[n] != 0) return -1;
    memcpy(dst,src,n);
    return (int32_t)n;
}"#,
    );
    p.put(
        "app.sloppy",
        r#"import std.os.device;
fn main()->uint8 effects(device_io,panic){
    let owner:device.Device=device.make();
    let next:device.Device=move owner;
    assert(device.total()==0);
    device.finish(move next);
    assert(device.total()==3);
    let buf:Buffer=buffer(3);
    assert(device.copy(dst:borrow buf,src:"long")==-1);
    assert(device.copy(src:b"\0\xffx",dst:borrow buf)==3);
    assert(freeze(move buf)==b"\0\xffx");
    return 0;
}"#,
    );
    for args in [
        &["fmt", "sys/os/device.sloppy"][..],
        &["fmt", "--check", "sys/os/device.sloppy"],
        &["run", "app.sloppy"],
    ] {
        let out = sys(&p, args);
        assert!(out.status.success(), "{out:?}");
    }
    p.put(
        "app.sloppy",
        "import std.os.device; fn f()->uint8{return device.total();}",
    );
    let out = sys(&p, &["check", "app.sloppy", "--json"]);
    let json = String::from_utf8(out.stdout).unwrap();
    assert!(
        json.contains("missing effect 'device_io'") && json.contains("std.os.device.total"),
        "{json}"
    );
    p.put(
        "app.sloppy",
        "import std.os.device; fn f()->uint8 effects(device_io){return device.count();}",
    );
    let out = sys(&p, &["check", "app.sloppy", "--json"]);
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("private or unknown"),
        "{out:?}"
    );
}

#[test]
fn native_declarations_are_restricted_and_checked_before_linking() {
    let p = Project::new();
    fs::create_dir(p.0.join("sys")).unwrap();
    p.check_error(r#"extern "C" fn raw()->int32 effects(io);"#, "E0801");
    p.check_error(r#"pub extern "C" fn raw()->int32 effects(io);"#, "E0801");
    for decl in [
        r#"extern "Rust" fn raw()->int32 effects(io);"#,
        r#"extern "C" fn raw()->int32;"#,
        r#"extern "C" fn raw(x:str)->int32 effects(io);"#,
        r#"extern "C" fn raw(x:Buffer)->void effects(io);"#,
        r#"extern "C" fn raw(x:bytes)->bytes effects(io);"#,
        r#"extern "C" fn raw(x:uint32(1..3))->void effects(io);"#,
        r#"extern "C" fn raw(x:size)->void effects(io);"#,
        r#"extern "C" fn raw(x:int32)->void effects(io) requires(x>0);"#,
    ] {
        p.put("sys/raw.sloppy", decl);
        let out = sys(&p, &["check", "sys/raw.sloppy", "--json"]);
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("E0801"),
            "{decl}: {out:?}"
        );
    }
    p.put(
        "app.sloppy",
        "import std.fs; fn f()->fs.Info effects(io){return fs.info(\".\");}",
    );
    let out = sys(&p, &["check", "app.sloppy", "--json"]);
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("cannot import 'std.fs'"),
        "{out:?}"
    );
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
    for (src, err) in [
        (
            "fn fake()->fs.File{return new fs.File{fd:0};}",
            "opaque type",
        ),
        (
            "fn fd(f:borrow fs.File)->int32{return f.fd;}",
            "private field",
        ),
        (
            "fn x()->int32 effects(io){return fs.sl_open(\".\");}",
            "private or unknown",
        ),
        (
            "fn x(f:fs.File)->void{release(move f);}",
            "only the defining module",
        ),
        (
            "fn bad(path:str)->fs.Read effects(io){return fs.read(path);}",
            "expected bytes",
        ),
        (
            "fn bad(f:borrow fs.File)->fs.ReadChunk effects(io){return fs.read_chunk(borrow f,2);}",
            "named arguments",
        ),
    ] {
        p.check_error(&format!("import std.fs; {src}"), err);
    }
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

#[cfg(unix)]
#[test]
fn standard_modules_adapters_and_suites_stay_in_the_trusted_root() {
    use std::os::unix::fs::symlink;
    let p = Project::new();
    fs::create_dir(p.0.join("sys")).unwrap();
    p.put(
        "sys/api.sloppy",
        r#"module api;
        extern "C" fn abs(n:int32)->int32 effects(io);
        pub fn magnitude(n:int32)->int32 effects(io){return abs(n);}"#,
    );
    p.put("app.sloppy","import std.api; fn main()->uint8 effects(io,panic){assert(api.magnitude(-3)==3);return 0;}");
    let out = sys(&p, &["run", "app.sloppy"]);
    assert!(out.status.success(), "{out:?}");

    symlink("sys/api.sloppy", p.0.join("api.sloppy")).unwrap();
    p.put(
        "api.test.sloppy",
        "test inner effects(io,panic){ assert(abs(-1)==1); }",
    );
    let out = sys(&p, &["check", "api.test.sloppy", "--json"]);
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("E0801"),
        "{out:?}"
    );

    p.put("outside.c", "#error outside");
    symlink("../outside.c", p.0.join("sys/api.c")).unwrap();
    let out = sys(&p, &["check", "app.sloppy", "--json"]);
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("native adapter outside"),
        "{out:?}"
    );

    p.put("outside.sloppy", "module outside; pub fn x()->void{}");
    symlink("../outside.sloppy", p.0.join("sys/outside.sloppy")).unwrap();
    p.put(
        "app.sloppy",
        "import std.outside; fn f()->void{outside.x();}",
    );
    let out = sys(&p, &["check", "app.sloppy", "--json"]);
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("module outside"),
        "{out:?}"
    );
}
