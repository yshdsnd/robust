use std::env;
use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().collect();
    let prog = args
        .first()
        .and_then(|s| Path::new(s).file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("stat");
    if prog == "readlink" {
        cmd_stat::run_readlink(&args[1..])
    } else {
        cmd_stat::run(&args[1..])
    }
}
