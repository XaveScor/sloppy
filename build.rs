use std::{env, fs, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=compiler/lexer.sloppy");
    println!("cargo:rerun-if-changed=std/ascii.sloppy");
    println!("cargo:rerun-if-changed=bootstrap/rustc");
    println!("cargo:rerun-if-env-changed=SLOPPY_BOOTSTRAP");

    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let bootstrap = env::var_os("SLOPPY_BOOTSTRAP")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("bootstrap/sloppy-0.1.0-macos-arm64"));
    println!("cargo:rerun-if-changed={}", bootstrap.display());
    let bootstrap = bootstrap.canonicalize().expect(
        "run ./bootstrap/fetch or set SLOPPY_BOOTSTRAP to the path of the Sloppy v0.1.0 compiler",
    );

    // The release compiler requires an executable entry point. Keep it out of
    // the library source and use stable relative paths in generated diagnostics.
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let mut source = fs::read_to_string("compiler/lexer.sloppy").unwrap();
    source.push_str("\nfn main() -> uint8 { return 0; }\n");
    fs::write(out.join("lexer.sloppy"), source).unwrap();
    let status = Command::new(bootstrap)
        .current_dir(&out)
        .env("SLOPPY_STD", root.join("std"))
        // Only this process sees the capture script as rustc.
        .env("PATH", root.join("bootstrap"))
        .args(["build", "lexer.sloppy", "-o", "unit.rs"])
        .status()
        .expect("cannot run Sloppy v0.1.0");
    assert!(
        status.success(),
        "failed to bootstrap compiler/lexer.sloppy"
    );

    let unit = fs::read_to_string(out.join("unit.rs")).unwrap();
    let module = unit
        .strip_prefix("#![allow(warnings)]\n")
        .expect("unexpected Sloppy v0.1.0 code generation");
    fs::write(out.join("lexer.rs"), module).unwrap();
}
