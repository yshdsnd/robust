use std::env;
use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().collect();
    let prog = args
        .first()
        .and_then(|s| Path::new(s).file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("grep");
    match prog {
        "egrep" => cmd_grep::run_egrep(&args[1..]),
        "fgrep" => cmd_grep::run_fgrep(&args[1..]),
        _ => cmd_grep::run(&args[1..]),
    }
}
