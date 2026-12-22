//! End-to-end checks against the real 64 KiB read boundary.
use super::{fs, Command, Project};

const BLOCK: usize = 65536;

fn run(p: &Project, args: &[&str], code: i32, stdout: &[u8]) {
    let out = Command::new(p.0.join("srg"))
        .current_dir(&p.0)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(code),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(!out.stderr.is_empty(), code == 2, "{args:?}");
    if out.stdout != stdout {
        let offset = out
            .stdout
            .iter()
            .zip(stdout)
            .take_while(|(a, b)| a == b)
            .count();
        panic!(
            "{args:?}: first difference at byte {offset}, got {} bytes, expected {}",
            out.stdout.len(),
            stdout.len()
        );
    }
}

fn split_lines(p: &Project) {
    // The first hit straddles one boundary. The second has CR and LF on
    // different sides of the next. The last line has no terminator.
    let mut data = b"first\n".to_vec();
    data.resize(BLOCK - 4, b'x');
    data.extend_from_slice(b"\nNeEdLe\r\n");
    data.resize(2 * BLOCK - 8, b'y');
    data.extend_from_slice(b"\nneedle\r\n\nneedle");
    fs::write(p.0.join("split"), &data).unwrap();
    run(
        p,
        &["-in", "^needle$", "split"],
        0,
        b"3:NeEdLe\n5:needle\n7:needle\n",
    );
    run(
        p,
        &["-HinF", "needle", "split"],
        0,
        b"split:3:NeEdLe\nsplit:5:needle\nsplit:7:needle\n",
    );
    run(p, &["-in", "^$", "split"], 0, b"6:\n");
    run(p, &["-ic", "^needle$", "split"], 0, b"3\n");
    run(p, &["-ivc", "^needle$", "split"], 0, b"4\n");
    run(p, &["-icl", "^needle$", "split"], 0, b"split\n");
    run(p, &["-il", "absent", "split"], 1, b"");

    // One line spans several full reads. Split a UTF-8 sequence across reads
    // and preserve an invalid UTF-8 byte in the output.
    let mut long = vec![b'x'; 2 * BLOCK - 1];
    long.extend_from_slice("ёж".as_bytes());
    long.resize(5 * BLOCK + 3, 0xff);
    fs::write(p.0.join("long"), &long).unwrap();
    long.push(b'\n');
    run(p, &["-F", "ёж", "long"], 0, &long);
    run(p, &["-acF", "ёж", "long"], 0, b"1\n");
}

fn exact_blocks_and_eof(p: &Project) {
    p.put("empty", "");
    run(p, &["^$", "empty"], 1, b"");
    run(p, &["-c", "", "empty"], 1, b"");
    for ending in [b"hit\n".as_slice(), b"hit"] {
        let mut data = vec![b'x'; BLOCK - ending.len() - 1];
        data.push(b'\n');
        data.extend_from_slice(ending);
        fs::write(p.0.join("exact"), data).unwrap();
        run(p, &["-an", "^hit$", "exact"], 0, b"2:hit\n");
        run(p, &["-c", "", "exact"], 0, b"2\n");
        run(p, &["-n", "^$", "exact"], 1, b"");
    }
    fs::write(p.0.join("blanks"), vec![b'\n'; BLOCK * 2]).unwrap();
    run(p, &["-c", "^$", "blanks"], 0, b"131072\n");
}

fn late_nul(p: &Project) {
    let mut data = b"hit\n".to_vec();
    data.resize(2 * BLOCK + 9, b'z');
    data.extend_from_slice(b"\0\nhit\n");
    fs::write(p.0.join("binary"), data).unwrap();
    for flag in ["-n", "-c", "-l", "-vl", "-vc"] {
        run(p, &[flag, "hit", "binary"], 1, b"");
    }
    run(p, &["-an", "hit", "binary"], 0, b"1:hit\n3:hit\n");
    run(p, &["-ac", "hit", "binary"], 0, b"2\n");
    run(p, &["-al", "hit", "binary"], 0, b"binary\n");
    // The NUL is already in the unfinished line when -l finds its first hit.
    p.put("tail", "hit\nunfinished\0");
    run(p, &["-l", "hit", "tail"], 1, b"");
    run(p, &["-al", "hit", "tail"], 0, b"tail\n");
    p.put("text", "hit\n");
    run(p, &["hit", "binary", "text"], 0, b"text:hit\n");
    run(p, &["-I", "hit", "missing", "text"], 2, b"hit\n");
}

fn recursive_and_ignore_files(p: &Project) {
    fs::create_dir_all(p.0.join("tree/sub")).unwrap();
    // Both the comment and a rule cross reads. The negation has no final LF.
    let mut rules = vec![b'#'; 2 * BLOCK - 4];
    rules.extend_from_slice(b"\ndrop*.tmp\r\n!drop-keep.tmp");
    fs::write(p.0.join("tree/.gitignore"), rules).unwrap();
    p.put("tree/.ignore", "skip.txt\n");
    p.put("tree/sub/.rgignore", "skip-too.txt\n");
    for name in ["drop.tmp", "drop-keep.tmp", "skip.txt", "skip-too.txt"] {
        p.put(&format!("tree/sub/{name}"), "needle");
    }
    fs::copy(p.0.join("split"), p.0.join("tree/sub/input")).unwrap();
    run(
        p,
        &["-ic", "needle", "tree"],
        0,
        b"tree/sub/drop-keep.tmp:1\ntree/sub/input:3\n",
    );
    run(
        p,
        &["--no-ignore", "-il", "needle", "tree"],
        0,
        b"tree/sub/drop-keep.tmp\ntree/sub/drop.tmp\ntree/sub/input\n\
          tree/sub/skip-too.txt\ntree/sub/skip.txt\n",
    );
}

#[test]
fn batch_reader_leaves_later_blocks_unread() {
    let p = Project::new();
    p.put("reader.sloppy", "module reader;");
    let mut input = vec![b'x'; BLOCK - 5];
    input.extend_from_slice(b"\nneedle\nnext\nlast");
    fs::write(p.0.join("input"), input).unwrap();
    fs::write(p.0.join("raw"), b"a\r\n\xff\0\nx").unwrap();
    p.put("early", "abcd\0xend\n");
    p.put("empty", "");
    p.put(
        "reader.test.sloppy",
        r#"
import std.fs;
import std.lines;

test cursor effects(io, panic) {
    let r: fs.OpenFile = fs.open_read("input");
    assert(r.ok);
    let f: fs.File = move r.file;
    let first: lines.Batch = lines.read_batch(file: borrow f, tail: "", limit: 65536);
    assert(first.ok && !first.eof && len(first.data) == 65532 && first.tail == "need");
    let next: fs.ReadChunk = fs.read_chunk(file: borrow f, limit: 2);
    assert(next.ok && next.data == "le");
    let second: lines.Batch = lines.read_batch(file: borrow f, tail: first.tail + next.data, limit: 65536);
    assert(second.ok && !second.eof && second.data == "needle\nnext\n" && second.tail == "last");
    let final: lines.Batch = lines.read_batch(file: borrow f, tail: second.tail, limit: 65536);
    assert(final.ok && !final.eof && final.data == "last" && final.tail == "");
    let end: lines.Batch = lines.read_batch(file: borrow f, tail: final.tail, limit: 65536);
    assert(end.ok && end.eof && end.data == "" && end.tail == "");
    fs.close(move f);
}

test one_byte_reads effects(io, panic) {
    let r: fs.OpenFile = fs.open_read("raw");
    assert(r.ok);
    let f: fs.File = move r.file;
    let zero: lines.Batch = lines.read_batch(file: borrow f, tail: "", limit: 0);
    assert(!zero.ok && len(zero.error) > 0);
    let bad: lines.Batch = lines.read_batch(file: borrow f, tail: "bad\n", limit: 1);
    assert(!bad.ok && len(bad.error) > 0);
    let first: lines.Batch = lines.read_batch(file: borrow f, tail: "", limit: 1);
    assert(first.ok && first.data == "a\r\n" && first.tail == "");
    let second: lines.Batch = lines.read_batch(file: borrow f, tail: first.tail, limit: 1);
    assert(second.ok && second.data == b"\xff\0\n" && second.tail == "");
    let last: lines.Batch = lines.read_batch(file: borrow f, tail: second.tail, limit: 1);
    fs.close(move f);
    assert(last.ok && !last.eof && last.data == "x" && last.tail == "");
}

test empty_file effects(io, panic) {
    let r: fs.OpenFile = fs.open_read("empty");
    assert(r.ok);
    let end: lines.Batch = lines.read_batch(file: borrow r.file, tail: "", limit: 1);
    fs.close(move r.file);
    assert(end.ok && end.eof && end.data == "" && end.tail == "");
}

test stop_mid_line_and_resume effects(io, panic) {
    let r: fs.OpenFile = fs.open_read("early");
    assert(r.ok);
    let f: fs.File = move r.file;
    let first: lines.Batch = lines.read_batch_until(file: borrow f, tail: "", limit: 3, stop: 0);
    assert(first.ok && !first.eof && first.data == "" && first.tail == b"abcd\0x");
    let second: lines.Batch = lines.read_batch_until(file: borrow f, tail: first.tail, limit: 3, stop: 0);
    assert(second.ok && !second.eof && second.data == b"abcd\0xend\n" && second.tail == "");
    fs.close(move f);
}"#,
    );
    let out = p.cmd(&["test", "reader.sloppy"]);
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn streaming_file_search() {
    let p = Project::new();
    let source = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/srg.sloppy");
    let out = p.cmd(&["build", source, "-o", "srg"]);
    assert!(out.status.success(), "{out:?}");
    split_lines(&p);
    exact_blocks_and_eof(&p);
    late_nul(&p);
    recursive_and_ignore_files(&p);
}
