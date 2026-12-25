use std::env;
use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().collect();
    let prog = args
        .first()
        .and_then(|s| Path::new(s).file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("hexdump");
    match prog {
        "hd" => cmd_hexdump::run_hd(&args[1..]),
        "od" => cmd_hexdump::run_od(&args[1..]),
        _ => cmd_hexdump::run(&args[1..]),
    }
}
