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
    if !spec.is_empty() && spec.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
        let val = u32::from_str_radix(spec, 8).map_err(|_| ())?;
        if val > 0o7777 {
            return Err(());
        }
        return Ok(val);
    }

    let mut mode = base;
    for clause in spec.split(',') {
        if clause.is_empty() {
            return Err(());
        }
        let bytes = clause.as_bytes();
        let mut idx = 0;
        let mut who = 0u32;
        while idx < bytes.len() {
            match bytes[idx] {
                b'u' => who |= 1,
                b'g' => who |= 2,
                b'o' => who |= 4,
                b'a' => who |= 7,
                _ => break,
            }
            idx += 1;
        }
        if who == 0 {
            who = 7;
        }
        if idx >= bytes.len() {
            return Err(());
        }
        while idx < bytes.len() {
            let op = bytes[idx] as char;
            if op != '+' && op != '-' && op != '=' {
                return Err(());
            }
            idx += 1;
            let mut perms = 0u32;
            while idx < bytes.len() && !matches!(bytes[idx], b'+' | b'-' | b'=') {
                match bytes[idx] {
                    b'r' => perms |= 4,
                    b'w' => perms |= 2,
                    b'x' => perms |= 1,
                    other => {
                        eprintln!("mkfifo: illegal option -- {}", other as char);
                        return Err(())
                    }
                }
                idx += 1;
            }
            let mut mask = 0u32;
            let mut clear_mask = 0u32;
            if (who & 1) != 0 {
                mask |= perms << 6;
                clear_mask |= 0o700;
            }
            if (who & 2) != 0 {
                mask |= perms << 3;
                clear_mask |= 0o070;
            }
            if (who & 4) != 0 {
                mask |= perms;
                clear_mask |= 0o007;
            }
            match op {
                '+' => mode |= mask,
                '-' => mode &= !mask,
                '=' => mode = (mode & !clear_mask) | mask,
                _ => {}
            }
        }
    }
    Ok(mode & 0o7777)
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
