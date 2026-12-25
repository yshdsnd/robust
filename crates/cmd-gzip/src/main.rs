use std::env;
use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().collect();
    let prog = args
        .first()
        .and_then(|s| Path::new(s).file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("gzip");
    match prog {
        "gunzip" => cmd_gzip::run_gunzip(&args[1..]),
        "zcat" => cmd_gzip::run_zcat(&args[1..]),
        _ => cmd_gzip::run(&args[1..]),
    }
}
