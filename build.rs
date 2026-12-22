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

// Only the old bootstrap inputs need the distinct type returned by len().
// Keep uint64 for integer literals and their full range in every stage.
fn lexer_source(legacy_size: bool) -> String {
    let source = fs::read_to_string("compiler/lexer.sloppy").unwrap();
    if legacy_size {
        source.replace("    offset: uint64,", "    offset: size,")
    } else {
        source
    }
}

fn frontend(root: &Path, compiler: &Path, out: &Path, legacy_size: bool) {
    for file in ["token.sloppy", "ast.sloppy"] {
        fs::copy(root.join("compiler").join(file), out.join(file)).unwrap();
    }
    fs::write(out.join("lexer.sloppy"), lexer_source(legacy_size)).unwrap();
    let mut parser = fs::read_to_string("compiler/parser.sloppy").unwrap();
    if legacy_size {
        parser = parser
            .replace("    end: uint64,", "    end: size,")
            .replace("    index: uint64,", "    index: size,");
    }
    compile(root, compiler, out, "parser", &parser);
}

// v0.1.0 predates sum types and uses commas between exceptions. Only this
// bootstrap needs the old token representation and the Rust parser.
fn legacy_lexer(root: &Path, seed: &Path) {
    println!("cargo:rerun-if-env-changed=SLOPPY_BOOTSTRAP");
    let bootstrap = env::var_os("SLOPPY_BOOTSTRAP")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("bootstrap/sloppy-0.1.0-macos-arm64"));
    println!("cargo:rerun-if-changed={}", bootstrap.display());
    let bootstrap = bootstrap.canonicalize().expect(
        "run ./bootstrap/fetch or set SLOPPY_BOOTSTRAP to the path of the Sloppy v0.1.0 compiler",
    );
    let legacy = lexer_source(true).replace(
        "throws LexError | IntegerOverflow",
        "throws LexError, IntegerOverflow",
    );
    fs::copy("bootstrap/token.sloppy", seed.join("token.sloppy")).unwrap();
    compile(root, &bootstrap, seed, "lexer", &legacy);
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
    println!("cargo:rerun-if-env-changed=SLOPPY_STAGE0");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let seed = out.join("seed");
    fs::create_dir_all(&seed).unwrap();

    let mut rustc = Command::new(env::var_os("RUSTC").unwrap());
    if let Some(path) = env::var_os("SLOPPY_STAGE0") {
        let previous = PathBuf::from(path);
        println!("cargo:rerun-if-changed={}", previous.display());
        let previous = previous.canonicalize().expect("invalid SLOPPY_STAGE0 path");
        // A compiler built from this checkout can itself serve as stage 0.
        // Probe only the legacy type, independently of the actual sources.
        let probe = seed.join("length.sloppy");
        fs::write(&probe, "fn length(s: str) -> size { return len(s); }").unwrap();
        let legacy_size = Command::new(&previous)
            .arg("check")
            .arg(probe)
            .output()
            .expect("cannot run SLOPPY_STAGE0")
            .status
            .success();
        frontend(&root, &previous, &seed, legacy_size);
    } else {
        legacy_lexer(&root, &seed);
        rustc.args(["--cfg", "sloppy_seed"]);
    }
    let compiler = seed.join("sloppy");
    let status = rustc
        .env("OUT_DIR", &seed)
        .args(["--edition=2021", "src/main.rs", "-o"])
        .arg(&compiler)
        .status()
        .expect("cannot compile intermediate compiler");
    assert!(status.success(), "failed to build intermediate compiler");

    // Regenerate with the current backend even when stage 0 used a different ABI.
    frontend(&root, &compiler, &out, false);
}
