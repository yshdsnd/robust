use std::env;
use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().collect();
    let prog = args
        .first()
        .and_then(|s| Path::new(s).file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("ncal");
    if prog == "cal" {
        cmd_ncal::run_cal(&args[1..])
    } else {
        cmd_ncal::run(&args[1..])
    }
}
