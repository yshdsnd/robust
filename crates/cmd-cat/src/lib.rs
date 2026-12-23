use std::fs::File;
use std::io::{self, Write};
use std::process::ExitCode;

use robust_core::CmdResult;

pub fn run(args: &[String]) -> CmdResult {
    let stdout = io::stdout();
    let mut out = stdout.lock();

    if args.is_empty() {
        let _ = robust_core::enter_sandbox();
        let stdin = io::stdin();
        let mut inp = stdin.lock();
        if let Err(e) = io::copy(&mut inp, &mut out) {
            eprintln!("cat: stdin: {e}");
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }

    let mut exit_code = ExitCode::SUCCESS;
    for path in args {
        if path == "-" {
            let stdin = io::stdin();
            let mut inp = stdin.lock();
            if let Err(e) = io::copy(&mut inp, &mut out) {
                eprintln!("cat: stdin: {e}");
                exit_code = ExitCode::FAILURE;
            }
            continue;
        }

        match File::open(path) {
            Ok(mut file) => {
                if let Err(e) = io::copy(&mut file, &mut out) {
                    eprintln!("cat: {path}: {e}");
                    exit_code = ExitCode::FAILURE;
                }
            }
            Err(e) => {
                eprintln!("cat: {path}: {e}");
                exit_code = ExitCode::FAILURE;
            }
        }
    }

    if let Err(e) = out.flush() {
        eprintln!("cat: stdout: {e}");
        return ExitCode::FAILURE;
    }

    exit_code
}
