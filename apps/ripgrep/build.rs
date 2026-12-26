use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let root = manifest.parent().unwrap().parent().unwrap();
    let compiler = env::var_os("SLOPPY").map(PathBuf::from)
        .unwrap_or_else(|| root.join("target/llvm/sloppy"));
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let build_dir = out.ancestors().find(|p| p.file_name().is_some_and(|n| n == "build"))
        .expect("Cargo OUT_DIR is not inside a build directory");
    let profile_dir = build_dir.parent().unwrap();
    let binary = profile_dir.join(format!("rg{}", env::consts::EXE_SUFFIX));
    println!("cargo:rerun-if-env-changed=SLOPPY");
    println!("cargo:rerun-if-changed={}", compiler.display());
    println!("cargo:rerun-if-changed={}", manifest.join("src").display());
    println!("cargo:rerun-if-changed={}", root.join("std").display());
    println!("cargo:rerun-if-changed={}", root.join("src").display());
    let status = Command::new(&compiler)
        .current_dir(root)
        .arg("build").arg(manifest.join("src/srg.sloppy"))
        .arg("-o").arg(&binary)
        .status().expect("failed to run Sloppy compiler; set SLOPPY to its path");
    assert!(status.success(), "Sloppy compilation failed: {status}");
}
