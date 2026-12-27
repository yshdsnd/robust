use std::ffi::{CString, OsString};
use std::io;
use std::process::ExitCode;

use robust_core::CmdResult;

const PRIO_MIN: i32 = -20;
const PRIO_MAX: i32 = 20;

fn usage() -> ExitCode {
    eprintln!("usage: renice priority [[-p] pid ...] [[-g] pgrp ...] [[-u] user ...]");
    eprintln!("       renice -n increment [[-p] pid ...] [[-g] pgrp ...] [[-u] user ...]");
    ExitCode::FAILURE
}

fn parse_num(com: &str, s: &str) -> Result<i32, ()> {
    match s.parse::<i32>() {
        Ok(v) => Ok(v),
        Err(_) => {
            eprintln!("renice: {com} argument {s} is invalid.");
            Err(())
        }
    }
}

fn do_nice(which: libc::c_int, who: libc::id_t, prio: i32, incr: bool) -> bool {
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
    let old_prio = unsafe { libc::getpriority(which as _, who as _) };
    let err = io::Error::last_os_error();
    if old_prio == -1 && err.raw_os_error().unwrap_or(0) != 0 {
        eprintln!("renice: {who}: getpriority: {err}");
        return false;
    }

    let mut new_prio = if incr {
        old_prio.saturating_add(prio)
    } else {
        prio
    };
    new_prio = new_prio.clamp(PRIO_MIN, PRIO_MAX);

    if unsafe { libc::setpriority(which as _, who as _, new_prio) } < 0 {
        let err = io::Error::last_os_error();
        eprintln!("renice: {who}: setpriority: {err}");
        return false;
    }

    eprintln!("{who}: old priority {old_prio}, new priority {new_prio}");
    true
}

pub fn run(args: &[OsString]) -> CmdResult {
    let mut have_delim = false;
    let mut have_prio = false;
    let mut incr = false;
    let mut prio = 0i32;
    let mut which = libc::PRIO_PROCESS;
    let mut errs = false;

    let mut i = 0;
    while i < args.len() {
        let s = args[i].to_string_lossy();
        if !have_delim {
            if s == "-g" {
                which = libc::PRIO_PGRP;
                i += 1;
                continue;
            }
            if s == "-u" {
                which = libc::PRIO_USER;
                i += 1;
                continue;
            }
            if s == "-p" {
                which = libc::PRIO_PROCESS;
                i += 1;
                continue;
            }
            if s == "--" {
                have_delim = true;
                i += 1;
                continue;
            }
            if s == "-n" {
                if have_prio || incr || i + 1 >= args.len() {
                    return usage();
                }
                incr = true;
                i += 1;
                // fall through to parse priority
            }
        }

        let s = args[i].to_string_lossy();
        if !have_prio {
            match parse_num("priority", &s) {
                Ok(v) => {
                    prio = v;
                    have_prio = true;
                    i += 1;
                    continue;
                }
                Err(()) => return ExitCode::FAILURE,
            }
        }

        let who: libc::id_t = if which == libc::PRIO_USER {
            let mut found = None;
            if let Ok(c) = CString::new(s.as_ref()) {
                let pw = unsafe { libc::getpwnam(c.as_ptr()) };
                if !pw.is_null() {
                    found = Some(unsafe { (*pw).pw_uid as libc::id_t });
                }
            }
            if let Some(u) = found {
                u
            } else {
                match parse_num("uid", &s) {
                    Ok(v) if v >= 0 => v as libc::id_t,
                    Ok(_) => {
                        eprintln!("renice: {s}: bad value");
                        errs = true;
                        i += 1;
                        continue;
                    }
                    Err(()) => {
                        errs = true;
                        i += 1;
                        continue;
                    }
                }
            }
        } else {
            match parse_num("pid", &s) {
                Ok(v) if v >= 0 => v as libc::id_t,
                Ok(_) => {
                    eprintln!("renice: {s}: bad value");
                    errs = true;
                    i += 1;
                    continue;
                }
                Err(()) => {
                    errs = true;
                    i += 1;
                    continue;
                }
            }
        };

        if !do_nice(which as libc::c_int, who, prio, incr) {
            errs = true;
        }
        i += 1;
    }

    if !have_prio {
        return usage();
    }

    if errs {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_priority_numbers() {
        assert_eq!(parse_num("priority", "10"), Ok(10));
        assert_eq!(parse_num("priority", "-5"), Ok(-5));
        assert!(parse_num("priority", "xyz").is_err());
    }
}
