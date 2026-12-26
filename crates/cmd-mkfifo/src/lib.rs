use std::ffi::{CString, OsString};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::process::ExitCode;

use robust_core::CmdResult;

const BASEMODE: u32 = 0o666;

fn usage() {
    eprintln!("usage: mkfifo [-m mode] fifo_name ...");
}

fn parse_mode(spec: &str, base: u32) -> Result<u32, ()> {
    let val = robust_core::mode::parse_mode(spec, base).map_err(|_| ())?;
    if val > 0o7777 {
        return Err(());
    }
    Ok(val)
}

pub fn run(args: &[OsString]) -> CmdResult {
    let mut mode_str: Option<String> = None;
    let mut i = 0;

    while i < args.len() {
        let s = args[i].to_string_lossy();
        if s == "--" {
            i += 1;
            break;
        }
        if !s.starts_with('-') || s == "-" {
            break;
        }
        if s == "-m" {
            i += 1;
            if i >= args.len() {
                usage();
                return ExitCode::FAILURE;
            }
            mode_str = Some(args[i].to_string_lossy().into_owned());
        } else if let Some(rest) = s.strip_prefix("-m") {
            mode_str = Some(rest.to_string());
        } else {
            eprintln!("mkfifo: illegal option -- {}", s.chars().nth(1).unwrap_or('?'));
            usage();
            return ExitCode::FAILURE;
        }
        i += 1;
    }

    if i >= args.len() {
        usage();
        return ExitCode::FAILURE;
    }

    let fifomode = if let Some(ref spec) = mode_str {
        unsafe {
            libc::umask(0);
        }
        match parse_mode(spec, BASEMODE) {
            Ok(m) => m,
            Err(()) => {
                eprintln!("mkfifo: invalid file mode: {spec}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        BASEMODE
    };

    let mut exit_code = ExitCode::SUCCESS;
    for arg in &args[i..] {
        let c_path = match CString::new(arg.as_bytes()) {
            Ok(c) => c,
            Err(_) => {
                eprintln!("mkfifo: {}: Invalid argument", arg.to_string_lossy());
                exit_code = ExitCode::FAILURE;
                continue;
            }
        };
        if unsafe { libc::mkfifo(c_path.as_ptr(), fifomode as libc::mode_t) } != 0 {
            let err = io::Error::last_os_error();
            eprintln!("mkfifo: {}: {err}", arg.to_string_lossy());
            exit_code = ExitCode::FAILURE;
        }
    }

    exit_code
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_fifo_modes() {
        assert_eq!(parse_mode("0600", BASEMODE), Ok(0o600));
        assert_eq!(parse_mode("u=rw,go=r", BASEMODE), Ok(0o644));
        assert_eq!(parse_mode("go-w", BASEMODE), Ok(0o644));
    }
}
