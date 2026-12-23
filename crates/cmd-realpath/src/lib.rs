use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;

use robust_core::{CmdResult, os_str_bytes};

fn parse_args(args: &[OsString]) -> Result<(bool, Vec<OsString>), ()> {
    let mut qflag = false;
    let mut paths = Vec::new();
    let mut parsing_opts = true;

    for arg in args {
        if parsing_opts {
            let bytes = os_str_bytes(arg);
            if bytes.as_ref() == b"--" {
                parsing_opts = false;
                continue;
            }
            if bytes.len() > 1 && bytes[0] == b'-' {
                for &ch in &bytes[1..] {
                    match ch {
                        b'q' => qflag = true,
                        _ => return Err(()),
                    }
                }
                continue;
            }
            parsing_opts = false;
        }
        paths.push(arg.clone());
    }

    Ok((qflag, paths))
}

pub fn run(args: &[OsString]) -> CmdResult {
    let (qflag, mut paths) = match parse_args(args) {
        Ok(parsed) => parsed,
        Err(()) => {
            eprintln!("usage: realpath [-q] [path ...]");
            return ExitCode::FAILURE;
        }
    };

    if paths.is_empty() {
        paths.push(OsString::from("."));
    }

    let stdout = io::stdout();
    let mut out = stdout.lock();
    let mut exit_code = ExitCode::SUCCESS;

    for arg in &paths {
        let path = Path::new(arg);
        match fs::canonicalize(path) {
            Ok(resolved) => {
                if let Err(e) = out
                    .write_all(&os_str_bytes(resolved.as_os_str()))
                    .and_then(|()| out.write_all(b"\n"))
                {
                    eprintln!("realpath: stdout: {e}");
                    return ExitCode::FAILURE;
                }
            }
            Err(e) => {
                if !qflag {
                    eprintln!("realpath: {}: {e}", path.display());
                }
                exit_code = ExitCode::FAILURE;
            }
        }
    }

    if let Err(e) = out.flush() {
        eprintln!("realpath: stdout: {e}");
        return ExitCode::FAILURE;
    }

    exit_code
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_q_and_paths() {
        assert_eq!(parse_args(&[]), Ok((false, vec![])));
        assert_eq!(
            parse_args(&[OsString::from("-q"), OsString::from("/tmp")]),
            Ok((true, vec![OsString::from("/tmp")]))
        );
        assert_eq!(
            parse_args(&[OsString::from("--"), OsString::from("-q")]),
            Ok((false, vec![OsString::from("-q")]))
        );
        assert!(parse_args(&[OsString::from("-z")]).is_err());
    }
}
