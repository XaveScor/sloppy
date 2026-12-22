use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

fn frontend(root: &Path, compiler: &Path, out: &Path) {
    for file in ["token.sloppy", "lexer.sloppy", "ast.sloppy"] {
        fs::copy(root.join("compiler").join(file), out.join(file)).unwrap();
    }
    // The build command needs an executable entry point.
    let parser = fs::read_to_string("compiler/parser.sloppy").unwrap();
    fs::write(
        out.join("parser.sloppy"),
        format!("{parser}\nfn main() -> uint8 {{ return 0; }}\n"),
    )
    .unwrap();
    let status = Command::new(compiler)
        .current_dir(out)
        .env("SLOPPY_STD", root.join("std"))
        .env("PATH", root.join("bootstrap"))
        .args(["build", "parser.sloppy", "-o", "unit.rs"])
        .status()
        .expect("cannot run bootstrap compiler");
    assert!(
        status.success(),
        "failed to compile parser with {}",
        compiler.display()
    );
    let unit = fs::read_to_string(out.join("unit.rs")).unwrap();
    let generated = unit
        .strip_prefix("#![allow(warnings)]\n")
        .expect("unexpected Sloppy code generation");
    fs::write(out.join("parser.rs"), generated).unwrap();
}

fn main() {
    for path in [
        "src",
        "compiler/ast.sloppy",
        "compiler/parser.sloppy",
        "compiler/lexer.sloppy",
        "compiler/token.sloppy",
        "std/ascii.sloppy",
        "bootstrap/rustc",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    println!("cargo:rerun-if-env-changed=SLOPPY_STAGE0");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let previous = env::var_os("SLOPPY_STAGE0")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("bootstrap/sloppy"));
    println!("cargo:rerun-if-changed={}", previous.display());
    let previous = previous.canonicalize().expect(
        "place a Sloppy compiler built from e8d3b4d in bootstrap/sloppy or set SLOPPY_STAGE0",
    );
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let seed = out.join("seed");
    fs::create_dir_all(&seed).unwrap();
    frontend(&root, &previous, &seed);

    let compiler = seed.join("sloppy");
    let status = Command::new(env::var_os("RUSTC").unwrap())
        .env("OUT_DIR", &seed)
        .args(["--edition=2021", "src/main.rs", "-o"])
        .arg(&compiler)
        .status()
        .expect("cannot compile intermediate compiler");
    assert!(status.success(), "failed to build intermediate compiler");

    // Regenerate with the current backend even when stage 0 used a different ABI.
    frontend(&root, &compiler, &out);
}
