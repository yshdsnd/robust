use std::env;
use std::ffi::OsString;
use std::io::{self, BufWriter, Write};
use std::process::ExitCode;

use robust_core::{CmdResult, os_str_bytes};

fn parse_args(args: &[OsString]) -> Result<Option<OsString>, ()> {
    let mut i = 0;
    while i < args.len() {
        let bytes = os_str_bytes(&args[i]);
        if bytes.as_ref() == b"--" {
            i += 1;
            break;
        }
        if bytes.len() > 1 && bytes[0] == b'-' {
            return Err(());
        }
        break;
    }

    match args.len() - i {
        0 => Ok(None),
        1 => Ok(Some(args[i].clone())),
        _ => Err(()),
    }
}

pub fn run(args: &[OsString]) -> CmdResult {
    if let Err(e) = robust_core::enter_sandbox() {
        eprintln!("printenv: capsicum: {e}");
        return ExitCode::FAILURE;
    }

    let name = match parse_args(args) {
        Ok(n) => n,
        Err(()) => {
            eprintln!("usage: printenv [name]");
            return ExitCode::FAILURE;
        }
    };

    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());

    match name {
        None => {
            for (k, v) in env::vars_os() {
                if let Err(e) = out
                    .write_all(&os_str_bytes(&k))
                    .and_then(|()| out.write_all(b"="))
                    .and_then(|()| out.write_all(&os_str_bytes(&v)))
                    .and_then(|()| out.write_all(b"\n"))
                {
                    eprintln!("printenv: stdout: {e}");
                    return ExitCode::FAILURE;
                }
            }
        }
        Some(key) => match env::var_os(&key) {
            Some(val) => {
                if let Err(e) = out
                    .write_all(&os_str_bytes(&val))
                    .and_then(|()| out.write_all(b"\n"))
                {
                    eprintln!("printenv: stdout: {e}");
                    return ExitCode::FAILURE;
                }
            }
            None => return ExitCode::FAILURE,
        },
    }

    if let Err(e) = out.flush() {
        eprintln!("printenv: stdout: {e}");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_zero_one_or_error() {
        assert_eq!(parse_args(&[]), Ok(None));
        assert_eq!(
            parse_args(&[OsString::from("HOME")]),
            Ok(Some(OsString::from("HOME")))
        );
        assert!(parse_args(&[OsString::from("A"), OsString::from("B")]).is_err());
        assert!(parse_args(&[OsString::from("-z")]).is_err());
    }
}
