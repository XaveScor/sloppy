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

fn frontend(root: &Path, compiler: &Path, out: &Path) {
    let status = Command::new(compiler)
        .current_dir(out)
        .env("SLOPPY_STD", root.join("std"))
        .env("PATH", root.join("bootstrap"))
        .args(["build", "frontend.sloppy", "-o", "unit.rs"])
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
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                path.hash(state);
                fs::read(path).unwrap().hash(state);
            }
        }
    }
    let mut state = DefaultHasher::new();
    env!("CARGO_PKG_VERSION").hash(&mut state);
    env::var("TARGET").unwrap().hash(&mut state);
    fs::read(out.join("frontend.rs")).unwrap().hash(&mut state);
    hash_sources(Path::new("src"), &mut state);
    state.finish()
}

fn main() {
    for file in IMPORTS {
        println!("cargo:rerun-if-changed=compiler/{file}");
    }
    for path in [
        "src",
        "std",
        "libs/ebnf-generator",
        "tools/cache_schema.sloppy",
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
        .args(["--edition=2021", "src/main.rs", "-o"])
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
    println!(
        "cargo:rustc-env=SLOPPY_CACHE_VERSION={:016x}",
        cache_version(&out)
    );
}
