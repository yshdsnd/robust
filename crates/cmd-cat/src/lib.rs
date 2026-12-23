use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;

use robust_core::CmdResult;

pub fn run(args: &[OsString]) -> CmdResult {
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
    for arg in args {
        if arg == "-" {
            let stdin = io::stdin();
            let mut inp = stdin.lock();
            if let Err(e) = io::copy(&mut inp, &mut out) {
                eprintln!("cat: stdin: {e}");
                exit_code = ExitCode::FAILURE;
            }
            continue;
        }

        let path = Path::new(arg);
        match File::open(path) {
            Ok(mut file) => {
                if let Err(e) = io::copy(&mut file, &mut out) {
                    eprintln!("cat: {}: {e}", path.display());
                    exit_code = ExitCode::FAILURE;
                }
            }
            Err(e) => {
                eprintln!("cat: {}: {e}", path.display());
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
