// Cargo exposes the same native executable to integration tests and cargo run.
use std::os::unix::process::CommandExt;

fn main() {
    let error = std::process::Command::new(concat!(env!("OUT_DIR"), "/sloppy"))
        .args(std::env::args_os().skip(1))
        .exec();
    eprintln!("cannot start Sloppy: {error}");
    std::process::exit(2);
}
