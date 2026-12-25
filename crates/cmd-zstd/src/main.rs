use std::env;
use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().collect();
    let prog = args
        .first()
        .and_then(|s| Path::new(s).file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("zstd");
    match prog {
        "unzstd" => cmd_zstd::run_unzstd(&args[1..]),
        "zstdcat" => cmd_zstd::run_zstdcat(&args[1..]),
        _ => cmd_zstd::run(&args[1..]),
    }
}
