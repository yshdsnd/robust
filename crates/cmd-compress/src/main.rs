use std::env;
use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().collect();
    let prog = args
        .first()
        .and_then(|s| Path::new(s).file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("compress");
    if prog == "uncompress" {
        cmd_compress::run_uncompress(&args[1..])
    } else {
        cmd_compress::run(&args[1..])
    }
}
