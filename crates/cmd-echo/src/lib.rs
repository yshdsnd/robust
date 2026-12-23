use std::io::{self, Write};
use std::process::ExitCode;

use robust_core::CmdResult;

pub fn run(args: &[String]) -> CmdResult {
    let _ = robust_core::enter_sandbox();

    let (no_newline, rest) = match args.first() {
        Some(first) if first == "-n" => (true, &args[1..]),
        _ => (false, args),
    };

    let stdout = io::stdout();
    let mut out = stdout.lock();

    for (i, arg) in rest.iter().enumerate() {
        if i > 0 && write!(out, " ").is_err() {
            return ExitCode::FAILURE;
        }
        if write!(out, "{arg}").is_err() {
            return ExitCode::FAILURE;
        }
    }

    if !no_newline && writeln!(out).is_err() {
        return ExitCode::FAILURE;
    }

    if out.flush().is_err() {
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}
