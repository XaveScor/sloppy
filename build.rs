use std::{
    env, fs,
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    process::Command,
};

const IMPORTS: &[&str] = &[
    "syntax.sloppy",
    "actions.sloppy",
    "token.sloppy",
    "lexer.sloppy",
    "ast.sloppy",
    "cache.sloppy",
    "incremental.sloppy",
    "trees.sloppy",
    "parser.sloppy",
    "printer.sloppy",
    "fmt.sloppy",
    "diagnostic.sloppy",
    "inspect.sloppy",
    "query.sloppy",
    "integer.sloppy",
    "places.sloppy",
    "keys.sloppy",
    "facts.sloppy",
    "predicate.sloppy",
    "contracts.sloppy",
    "ir.sloppy",
    "symbols.sloppy",
    "operators.sloppy",
    "alternatives.sloppy",
    "patterns.sloppy",
    "typing.sloppy",
    "checker.sloppy",
    "rust.sloppy",
    "llvm.sloppy",
    "walk.sloppy",
    "resolve.sloppy",
    "generics.sloppy",
    "types.sloppy",
    "layout.sloppy",
    "signatures.sloppy",
    "effects.sloppy",
    "flow.sloppy",
    "ownership.sloppy",
    "liveness.sloppy",
    "compiler.sloppy",
    "frontend.sloppy",
];

const GENERATED: &[&str] = &[
    "dfa.sloppy",
    "peg.sloppy",
    "generated.sloppy",
    "codec.sloppy",
];

fn generate(root: &Path, compiler: &Path, out: &Path) -> Vec<Vec<u8>> {
    let generator = out.join("ebnf");
    let status = Command::new(compiler)
        .env("SLOPPY_STD", root.join("std"))
        .args(["build", "libs/ebnf-generator/main.sloppy", "-o"])
        .arg(&generator)
        .status()
        .expect("building EBNF compiler");
    assert!(status.success(), "cannot build the grammar compiler");
    let status = Command::new(&generator)
        .args(["spec/lexical.ebnf", "spec/grammar.ebnf", "-o"])
        .arg(out)
        .args(["--runtime", "libs/ebnf-generator/runtime"])
        .status()
        .unwrap();
    assert!(status.success(), "invalid EBNF");
    for file in IMPORTS {
        fs::copy(root.join("compiler").join(file), out.join(file)).unwrap();
    }
    let schema = out.join("cache_schema");
    fs::copy(
        root.join("tools/cache_schema.sloppy"),
        out.join("cache_schema.sloppy"),
    )
    .unwrap();
    let status = Command::new(compiler)
        .env("SLOPPY_STD", root.join("std"))
        .arg("build")
        .arg(out.join("cache_schema.sloppy"))
        .arg("-o")
        .arg(&schema)
        .status()
        .unwrap();
    assert!(status.success(), "cannot build AST cache generator");
    let codec = Command::new(schema).output().unwrap();
    assert!(codec.status.success(), "cannot generate AST codec");
    fs::write(out.join("codec.sloppy"), codec.stdout).unwrap();
    // Compare the generator output before applying version-specific formatting.
    let raw = GENERATED
        .iter()
        .map(|name| fs::read(out.join(name)).unwrap())
        .collect();
    for module in GENERATED {
        let path = out.join(module);
        assert!(
            Command::new(compiler)
                .arg("fmt")
                .arg(&path)
                .status()
                .unwrap()
                .success(),
            "cannot format {module}"
        );
    }
    raw
}

// The host still embeds these two Rust translation units. The stable
// bootstrap predates --backend and already emits Rust by default.
fn rust_unit(compiler: &Path) -> Command {
    let mut command = Command::new(compiler);
    command.arg("build");
    let help = Command::new(compiler).arg("--help").output().unwrap();
    if [&help.stdout, &help.stderr]
        .iter()
        .any(|text| String::from_utf8_lossy(text).contains("--backend"))
    {
        command.args(["--backend", "rust", "--no-cache"]);
    }
    command
}

fn frontend(root: &Path, compiler: &Path, out: &Path) {
    let status = rust_unit(compiler)
        .current_dir(out)
        .env("SLOPPY_STD", root.join("std"))
        .env("PATH", root.join("bootstrap"))
        .args(["frontend.sloppy", "-o", "unit.rs"])
        .status()
        .expect("cannot run bootstrap compiler");
    assert!(
        status.success(),
        "failed to compile frontend with {}",
        compiler.display()
    );
    let unit = fs::read_to_string(out.join("unit.rs")).unwrap();
    let generated = unit
        .strip_prefix("#![allow(warnings)]\n")
        .expect("unexpected Sloppy code generation");
    fs::write(out.join("frontend.rs"), generated).unwrap();
}

// A separate Sloppy unit keeps native socket adapters out of the frontend
// and the intermediate compiler. Capture exactly the objects Sloppy selected.
fn transport(root: &Path, compiler: &Path, out: &Path) {
    let mut paths = vec![root.join("bootstrap")];
    paths.extend(env::split_paths(&env::var_os("PATH").unwrap()));
    let unit = out.join("transport.rs");
    let archive = out.join("libtransport.a");
    if archive.exists() {
        fs::remove_file(&archive).unwrap();
    }
    assert!(rust_unit(compiler)
        .env("SLOPPY_STD", root.join("std"))
        .env("SLOPPY_ADAPTER_ARCHIVE", &archive)
        .env("PATH", env::join_paths(paths).unwrap())
        .args(["tools/daemon.sloppy", "-o"])
        .arg(&unit)
        .status()
        .unwrap()
        .success());
    let source = fs::read_to_string(&unit).unwrap();
    fs::write(&unit, source.strip_prefix("#![allow(warnings)]\n").unwrap()).unwrap();
    let signals = out.join("signals.o");
    assert!(Command::new("cc")
        .args(["-std=c11", "-O2", "-c", "tools/daemon.unix.c", "-o"])
        .arg(&signals)
        .status()
        .unwrap()
        .success());
    assert!(Command::new("ar")
        .arg("rcs")
        .arg(archive)
        .arg(signals)
        .status()
        .unwrap()
        .success());
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=transport");
}

// A package version alone does not distinguish local changes to the checker.
// Fingerprint both the generated frontend and the host once, at build time.
fn cache_version(out: &Path) -> u64 {
    fn hash_sources(dir: &Path, state: &mut DefaultHasher) {
        let mut files: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        files.sort();
        for path in files {
            if path.is_dir() {
                hash_sources(&path, state);
            } else if path
                .extension()
                .is_some_and(|ext| ext == "rs" || ext == "ll")
            {
                path.hash(state);
                fs::read(path).unwrap().hash(state);
            }
        }
    }
    let mut state = DefaultHasher::new();
    env!("CARGO_PKG_VERSION").hash(&mut state);
    env::var("TARGET").unwrap().hash(&mut state);
    fs::read(out.join("frontend.rs")).unwrap().hash(&mut state);
    if env::var_os("CARGO_CFG_UNIX").is_some() {
        fs::read(out.join("transport.rs")).unwrap().hash(&mut state);
        fs::read("tools/daemon.unix.c").unwrap().hash(&mut state);
        fs::read("std/net.unix.c").unwrap().hash(&mut state);
    }
    hash_sources(Path::new("src"), &mut state);
    state.finish()
}

fn main() {
    println!("cargo:rustc-check-cfg=cfg(sloppy_bootstrap)");
    for file in IMPORTS {
        println!("cargo:rerun-if-changed=compiler/{file}");
    }
    for path in [
        "src",
        "std",
        "libs/ebnf-generator",
        "tools/cache_schema.sloppy",
        "tools/daemon.sloppy",
        "tools/daemon.unix.c",
        "spec",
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
    let previous = previous
        .canonicalize()
        .expect("place a Sloppy v0.10.0 compiler in bootstrap/sloppy or set SLOPPY_STAGE0");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let seed = out.join("seed");
    fs::create_dir_all(&seed).unwrap();
    let original = generate(&root, &previous, &seed);
    frontend(&root, &previous, &seed);

    let compiler = seed.join("sloppy");
    let status = Command::new(env::var_os("RUSTC").unwrap())
        .env("OUT_DIR", &seed)
        .args([
            "--edition=2021",
            "--cfg",
            "sloppy_bootstrap",
            "src/main.rs",
            "-o",
        ])
        .arg(&compiler)
        .status()
        .expect("cannot compile intermediate compiler");
    assert!(status.success(), "failed to build intermediate compiler");

    // Regenerate with the current backend even when stage 0 used a different ABI.
    let rebuilt = generate(&root, &compiler, &out);
    for (i, module) in GENERATED.iter().enumerate() {
        assert!(
            original[i] == rebuilt[i],
            "bootstrap produced different versions of {module}"
        );
    }
    frontend(&root, &compiler, &out);
    if env::var_os("CARGO_CFG_UNIX").is_some() {
        transport(&root, &previous, &out);
    }
    println!(
        "cargo:rustc-env=SLOPPY_CACHE_VERSION={:016x}",
        cache_version(&out)
    );
}
