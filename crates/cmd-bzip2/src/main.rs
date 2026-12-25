use std::env;
use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().collect();
    let prog = args
        .first()
        .and_then(|s| Path::new(s).file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("bzip2");
    match prog {
        "bunzip2" => cmd_bzip2::run_bunzip2(&args[1..]),
        "bzcat" => cmd_bzip2::run_bzcat(&args[1..]),
        _ => cmd_bzip2::run(&args[1..]),
    }
}
