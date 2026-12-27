use std::ffi::OsString;
use std::io;
use std::os::unix::process::CommandExt;
use std::process::{Command, ExitCode};

use robust_core::CmdResult;

const DEFNICE: i32 = 10;

fn usage() -> ExitCode {
    eprintln!("usage: nice [-n increment] utility [argument ...]");
    ExitCode::FAILURE
}

fn parse_nice_value(s: &str) -> Result<i32, ()> {
    s.parse::<i32>().map_err(|_| ())
}

pub fn run(args: &[OsString]) -> CmdResult {
    let mut niceness: i32 = DEFNICE;
    let mut i = 0;

    // Obsolescent syntax: -number, --number (e.g. nice -5 cmd, nice --5 cmd)
    if let Some(first) = args.first() {
        let s = first.to_string_lossy();
        if s != "--"
            && s.starts_with('-')
            && s.len() >= 2
            && (s.as_bytes()[1] == b'-' || s.as_bytes()[1].is_ascii_digit())
        {
            let val_str = &s[1..];
            match parse_nice_value(val_str) {
                Ok(v) => {
                    niceness = v;
                    i = 1;
                }
                Err(()) => {
                    eprintln!("nice: {val_str}: invalid nice value");
                    return ExitCode::FAILURE;
                }
            }
        }
    }

    while i < args.len() {
        let s = args[i].to_string_lossy();
        if s == "--" {
            i += 1;
            break;
        }
        if !s.starts_with('-') || s == "-" {
            break;
        }
        if s == "-n" {
            i += 1;
            if i >= args.len() {
                return usage();
            }
            let val_str = args[i].to_string_lossy();
            match parse_nice_value(&val_str) {
                Ok(v) => niceness = v,
                Err(()) => {
                    eprintln!("nice: {val_str}: invalid nice value");
                    return ExitCode::FAILURE;
                }
            }
        } else if let Some(rest) = s.strip_prefix("-n") {
            match parse_nice_value(rest) {
                Ok(v) => niceness = v,
                Err(()) => {
                    eprintln!("nice: {rest}: invalid nice value");
                    return ExitCode::FAILURE;
                }
            }
        } else {
            eprintln!("nice: illegal option -- {}", s.chars().nth(1).unwrap_or('?'));
            return usage();
        }
        i += 1;
    }

    if i >= args.len() {
        return usage();
    }

    // Read current priority, clearing errno first
    unsafe {
        #[cfg(any(target_os = "freebsd", target_os = "macos"))]
        {
            *libc::__error() = 0;
        }
        #[cfg(target_os = "linux")]
        {
            *libc::__errno_location() = 0;
        }
    }
    let cur = unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) };
    let gp_err = io::Error::last_os_error();
    if cur == -1 && gp_err.raw_os_error().unwrap_or(0) != 0 {
        eprintln!("nice: getpriority: {gp_err}");
    } else {
        let new_prio = cur.saturating_add(niceness);
        if unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, new_prio) } != 0 {
            let sp_err = io::Error::last_os_error();
            eprintln!("nice: setpriority: {sp_err}");
        }
    }

    let err = Command::new(&args[i]).args(&args[i + 1..]).exec();
    let code = if err.kind() == io::ErrorKind::NotFound {
        127
    } else {
        126
    };
    eprintln!("nice: {}: {err}", args[i].to_string_lossy());
    ExitCode::from(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nice_values() {
        assert_eq!(parse_nice_value("10"), Ok(10));
        assert_eq!(parse_nice_value("-5"), Ok(-5));
        assert!(parse_nice_value("abc").is_err());
    }
}
