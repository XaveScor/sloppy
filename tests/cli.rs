use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Project(PathBuf);
impl Project {
    fn new() -> Self {
        static ID: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "sloppy-cli-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
    fn put(&self, name: &str, source: &str) {
        fs::write(self.0.join(name), source).unwrap();
    }
    fn cmd(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_sloppy"))
            .current_dir(&self.0)
            .args(args)
            .output()
            .unwrap()
    }
}
impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn type_system_and_validation() {
    let status = Command::new(env!("CARGO_BIN_EXE_sloppy"))
        .args(["test", "tests/check"])
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn compiler_reproduces_its_bootstrapped_frontend() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let out = PathBuf::from(env!("OUT_DIR"));
    let project = Project::new();
    let rebuilt = project.0.join("rebuilt.rs");
    let result = Command::new(env!("CARGO_BIN_EXE_sloppy"))
        .current_dir(&out)
        .env("SLOPPY_STD", root.join("std"))
        .env("PATH", root.join("bootstrap"))
        .args(["build", "fmt.sloppy", "-o"])
        .arg(&rebuilt)
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    assert!(
        fs::read(rebuilt).unwrap() == fs::read(out.join("unit.rs")).unwrap(),
        "the seed and final compilers generated different frontends"
    );
}

#[test]
fn checked_in_sources_are_formatted() {
    for file in fs::read_dir("examples")
        .unwrap()
        .chain(fs::read_dir("compiler").unwrap())
        .chain(fs::read_dir("std").unwrap())
        .chain(fs::read_dir("tests/check").unwrap())
    {
        let path = file.unwrap().path();
        if path.extension().is_some_and(|s| s == "sloppy") {
            let out = Command::new(env!("CARGO_BIN_EXE_sloppy"))
                .args(["fmt", "--check"])
                .arg(&path)
                .output()
                .unwrap();
            assert!(out.status.success(), "{}: {out:?}", path.display());
        }
    }
}

#[cfg(unix)]
#[path = "cli/io.rs"]
mod io;
#[path = "cli/resources.rs"]
mod resources;
#[path = "cli/srg.rs"]
mod srg;

#[path = "cli/library.rs"]
mod library;
