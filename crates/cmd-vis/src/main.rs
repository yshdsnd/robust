use std::env;
use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().collect();
    let prog = args
        .first()
        .and_then(|s| Path::new(s).file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("vis");
    if prog == "unvis" {
        cmd_vis::run_unvis(&args[1..])
    } else {
        cmd_vis::run_vis(&args[1..])
    }
}
