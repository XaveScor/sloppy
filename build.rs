use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

fn compile(root: &Path, compiler: &Path, out: &Path, module: &str, source: &str) {
    let input = format!("{module}.sloppy");
    // The build command needs an executable entry point.
    fs::write(
        out.join(&input),
        format!("{source}\nfn main() -> uint8 {{ return 0; }}\n"),
    )
    .unwrap();
    let status = Command::new(compiler)
        .current_dir(out)
        .env("SLOPPY_STD", root.join("std"))
        // Only this process sees the capture script as rustc.
        .env("PATH", root.join("bootstrap"))
        .args(["build", &input, "-o", "unit.rs"])
        .status()
        .expect("cannot run bootstrap compiler");
    assert!(
        status.success(),
        "failed to compile {module} with {}",
        compiler.display()
    );
    let unit = fs::read_to_string(out.join("unit.rs")).unwrap();
    let generated = unit
        .strip_prefix("#![allow(warnings)]\n")
        .expect("unexpected Sloppy code generation");
    fs::write(out.join(format!("{module}.rs")), generated).unwrap();
}

fn main() {
    println!("cargo:rustc-check-cfg=cfg(sloppy_seed)");
    for path in [
        "src",
        "compiler/ast.sloppy",
        "compiler/parser.sloppy",
        "compiler/lexer.sloppy",
        "compiler/token.sloppy",
        "bootstrap/lexer.rs",
        "bootstrap/parser.rs",
        "bootstrap/token.sloppy",
        "std/ascii.sloppy",
        "bootstrap/rustc",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    println!("cargo:rerun-if-env-changed=SLOPPY_BOOTSTRAP");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let bootstrap = env::var_os("SLOPPY_BOOTSTRAP")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("bootstrap/sloppy-0.1.0-macos-arm64"));
    println!("cargo:rerun-if-changed={}", bootstrap.display());
    let bootstrap = bootstrap.canonicalize().expect(
        "run ./bootstrap/fetch or set SLOPPY_BOOTSTRAP to the path of the Sloppy v0.1.0 compiler",
    );

    // v0.1.0 predates sum types and uses commas between exceptions. Use the
    // same scanner with the old token representation for one host build.
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let seed = out.join("seed");
    let source = fs::read_to_string("compiler/lexer.sloppy").unwrap();
    let legacy = source.replace(
        "throws LexError | IntegerOverflow",
        "throws LexError, IntegerOverflow",
    );
    fs::create_dir_all(&seed).unwrap();
    fs::copy("bootstrap/token.sloppy", seed.join("token.sloppy")).unwrap();
    compile(&root, &bootstrap, &seed, "lexer", &legacy);

    let compiler = seed.join("sloppy");
    let status = Command::new(env::var_os("RUSTC").unwrap())
        .env("OUT_DIR", &seed)
        .args([
            "--edition=2021",
            "--cfg",
            "sloppy_seed",
            "src/main.rs",
            "-o",
        ])
        .arg(&compiler)
        .status()
        .expect("cannot compile intermediate compiler");
    assert!(status.success(), "failed to build intermediate compiler");

    // Build a single front end. Only the seed needs the Rust lexer bridge
    // and Rust parser. The final compiler calls Sloppy once per source file.
    for file in ["token.sloppy", "lexer.sloppy", "ast.sloppy"] {
        fs::copy(root.join("compiler").join(file), out.join(file)).unwrap();
    }
    let parser = fs::read_to_string("compiler/parser.sloppy").unwrap();
    compile(&root, &compiler, &out, "parser", &parser);
}
