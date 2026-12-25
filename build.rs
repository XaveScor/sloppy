// Cargo is only a runner for the integration suite. Build the compiler with
// the same previous stable Sloppy and fixed-point checks as standalone builds.
use std::{env, process::Command};

fn main() {
    println!("cargo:rerun-if-env-changed=SLOPPY_STAGE0");
    if let Some(seed) = env::var_os("SLOPPY_STAGE0") {
        println!("cargo:rerun-if-changed={}", seed.to_string_lossy());
    }
    for input in [
        "bootstrap",
        "compiler",
        "libs/ebnf-generator",
        "spec",
        "src/runtime.ll",
        "src/async_runtime.ll",
        "std",
        "tools",
        "Cargo.toml",
    ] {
        println!("cargo:rerun-if-changed={input}");
    }
    let status = Command::new("./bootstrap/llvm.sh")
        .env("SLOPPY_OUT", env::var_os("OUT_DIR").unwrap())
        .status()
        .expect("cannot start bootstrap/llvm.sh");
    assert!(status.success(), "Sloppy bootstrap failed");
}
