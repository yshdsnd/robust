use std::env;
use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().collect();
    let prog = args
        .first()
        .and_then(|s| Path::new(s).file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("xz");
    match prog {
        "unxz" => cmd_xz::run_unxz(&args[1..]),
        "xzcat" => cmd_xz::run_xzcat(&args[1..]),
        _ => cmd_xz::run(&args[1..]),
    }
}
