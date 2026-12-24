//! Host I/O for command plans produced by compiler/cli.sloppy.
use super::*;
use crate::ast::Result;
use crate::{Options, Request, Scratch, Translation};
use compile::Backend;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

impl Str {
    fn checked_text(&self) -> Result<&str> {
        std::str::from_utf8(self.bytes()).map_err(|_| "expected UTF-8 text".into())
    }
}

pub fn source_pair(path: &Path) -> Result<(PathBuf, PathBuf)> {
    match fM3_cli_pair(Str::path(path)) {
        outM3_cli_pair::Done(p) => Ok((p.m_source.os().into(), p.m_suite.os().into())),
        outM3_cli_pair::errM3_cli_Problem(e) => Err(e.m_message.text().into()),
    }
}

pub fn discover(name: &std::ffi::OsStr, directory: bool) -> bool {
    fM3_cli_discover(Str::owned(name.as_encoded_bytes().to_vec()), directory)
}

pub fn native(
    backend: Backend,
    unit: &Translation,
    tests: bool,
    output: &Path,
    scratch: &Scratch,
) -> Result<()> {
    let plan = fM3_cli_native(
        backend.tag().into(),
        tests,
        Str::path(&scratch.0),
        Str::path(output),
        list(unit.adapters.iter().map(|p| Str::path(p))),
    );
    std::fs::write(plan.m_source.os(), &unit.code).map_err(|e| e.to_string())?;
    for step in plan.m_steps.iter() {
        let tool = step.m_program.text();
        let status = Command::new(tool)
            .args(step.m_arguments.iter().map(Str::os))
            .status()
            .map_err(|e| format!("cannot start {tool}: {e}"))?;
        if !status.success() {
            return Err(format!("{} ({status})", step.m_failure.os().to_string_lossy()).into());
        }
    }
    Ok(())
}

pub fn run() -> Result<u8> {
    let argv = list(
        std::env::args_os()
            .skip(1)
            .map(|arg| Str::owned(arg.as_encoded_bytes().to_vec())),
    );
    let command = match f_command(
        argv,
        env!("CARGO_PKG_VERSION").into(),
        cfg!(all(unix, not(sloppy_bootstrap))),
    ) {
        out_command::Done(c) => c,
        out_command::errM3_cli_Problem(e) => {
            return result(
                Err(e.m_message.os().to_string_lossy().into_owned().into()),
                e.m_machine,
            )
        }
    };
    result(dispatch(&command), command.m_machine)
}

fn result(status: Result<u8>, machine: bool) -> Result<u8> {
    match status {
        Err(e) if machine => {
            println!("{}", e.json());
            Ok(2)
        }
        other => other,
    }
}

fn dispatch(c: &sM3_cli_Command) -> Result<u8> {
    let input = Path::new(c.m_input.os());
    let options = Options {
        backend: Some(if c.m_backend.bytes() == b"rust" {
            Backend::Rust
        } else {
            Backend::Llvm
        }),
        stats: c.m_stats,
        uncached: c.m_uncached,
        local: c.m_local,
        socket: (c.m_socket.len() != 0).then(|| PathBuf::from(c.m_socket.os())),
    };
    match c.m_operation.text() {
        "message" => println!("{}", c.m_output.text()),
        "explain" => println!(
            "{}",
            diagnostic::explain(c.m_symbol.checked_text()?).ok_or("unknown diagnostic code")?
        ),
        #[cfg(all(unix, not(sloppy_bootstrap)))]
        "daemon" => {
            return crate::daemon::execute(
                c.m_action.text(),
                input,
                options.socket.as_deref(),
                c.m_stats,
                c.m_idle,
            )
        }
        "session" => return crate::session(input, c.m_stats),
        "test" => return crate::test(input, &options),
        "fmt" => {
            let (_, suite) = source_pair(input)?;
            let problem = |e| format!("{}: {e}", input.display());
            let source = std::fs::read_to_string(input).map_err(problem)?;
            let formatted = parser::format(&input.to_string_lossy(), &source, input == suite)?;
            if source != formatted {
                if c.m_verify {
                    return Err(format!("{} needs formatting", input.display()).into());
                }
                std::fs::write(input, formatted).map_err(problem)?;
            }
        }
        "build" | "run" => {
            let scratch = Scratch::new()?;
            let Some((unit, _)) = options.translation(input, false)? else {
                return Ok(2);
            };
            if c.m_emit {
                if c.m_output.bytes() == b"-" {
                    std::io::stdout()
                        .write_all(unit.code.as_bytes())
                        .map_err(|e| e.to_string())?;
                } else {
                    std::fs::write(c.m_output.os(), unit.code)
                        .map_err(|e| format!("{}: {e}", c.m_output.os().to_string_lossy()))?;
                }
            } else if c.m_operation.bytes() == b"run" {
                let binary = scratch.0.join("program");
                options.native(&unit, false, &binary, &scratch)?;
                let status = Command::new(binary)
                    .args(c.m_arguments.iter().map(Str::os))
                    .status()
                    .map_err(|e| e.to_string())?;
                return Ok(status.code().unwrap_or(1) as u8);
            } else {
                options.native(&unit, false, Path::new(c.m_output.os()), &scratch)?;
            }
        }
        op => {
            let request = match op {
                "check" => Request::Check,
                "inspect" => Request::Inspect,
                "type" => Request::Type {
                    symbol: c.m_symbol.checked_text()?,
                    locals: c.m_locals,
                    json: c.m_machine,
                },
                _ => unreachable!(),
            };
            let data = options.analyze(input, request, c.m_machine)?;
            let Some(data) = data else {
                return Ok(2);
            };
            if op != "check" || c.m_machine {
                println!("{data}");
            }
        }
    }
    Ok(0)
}
