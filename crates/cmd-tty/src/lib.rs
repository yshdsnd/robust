use std::ffi::OsString;
use std::io::{self, Write};
use std::process::ExitCode;

use robust_core::{CmdResult, os_str_bytes};

fn parse_args(args: &[OsString]) -> Result<bool, ()> {
    let mut sflag = false;
    for arg in args {
        let bytes = os_str_bytes(arg);
        if bytes.as_ref() == b"--" {
            break;
        }
        if bytes.len() > 1 && bytes[0] == b'-' {
            for &ch in &bytes[1..] {
                match ch {
                    b's' => sflag = true,
                    other => {
                        eprintln!("tty: illegal option -- {}", other as char);
                        return Err(())
                    }
                }
            }
        } else {
            break;
        }
    }
    Ok(sflag)
}

#[cfg(unix)]
fn stdin_ttyname() -> Option<Vec<u8>> {
    let ptr = unsafe { libc::ttyname(libc::STDIN_FILENO) };
    if ptr.is_null() {
        return None;
    }
    let cstr = unsafe { std::ffi::CStr::from_ptr(ptr) };
    Some(cstr.to_bytes().to_vec())
}

#[cfg(not(unix))]
fn stdin_ttyname() -> Option<Vec<u8>> {
    None
}

pub fn run(args: &[OsString]) -> CmdResult {
    let sflag = match parse_args(args) {
        Ok(s) => s,
        Err(()) => {
            eprintln!("usage: tty [-s]");
            return ExitCode::from(2);
        }
    };

    let tty = stdin_ttyname();
    if !sflag {
        let stdout = io::stdout();
        let mut out = stdout.lock();
        let msg: &[u8] = tty.as_deref().unwrap_or(b"not a tty");
        let _ = out
            .write_all(msg)
            .and_then(|()| out.write_all(b"\n"))
            .and_then(|()| out.flush());
    }

    if tty.is_some() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_s_flag() {
        assert_eq!(parse_args(&[]), Ok(false));
        assert_eq!(parse_args(&[OsString::from("-s")]), Ok(true));
        assert!(parse_args(&[OsString::from("-x")]).is_err());
    }
}
