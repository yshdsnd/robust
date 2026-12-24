use std::ffi::OsString;
use std::io::{self, Write};
use std::process::ExitCode;

use robust_core::{CmdResult, os_str_bytes};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OptKind {
    None,
    Flag,
    WithArg,
}

fn lookup_opt(optstring: &[u8], ch: u8) -> OptKind {
    if ch == b':' {
        return OptKind::None;
    }
    let mut i = 0;
    while i < optstring.len() {
        if optstring[i] == ch {
            if i + 1 < optstring.len() && optstring[i + 1] == b':' {
                return OptKind::WithArg;
            }
            return OptKind::Flag;
        }
        i += 1;
    }
    OptKind::None
}

/// Core FreeBSD `/usr/src/usr.bin/getopt/getopt.c` logic.
pub fn run_getopt<W: Write, E: Write>(
    args: &[OsString],
    out: &mut W,
    err: &mut E,
) -> io::Result<bool> {
    if args.is_empty() {
        out.write_all(b" --\n")?;
        out.flush()?;
        return Ok(true);
    }

    let optstring = os_str_bytes(&args[0]);
    let silent = optstring.first() == Some(&b':');
    let rest = &args[1..];

    let mut status_ok = true;
    let mut i = 0;

    while i < rest.len() {
        let bytes = os_str_bytes(&rest[i]);
        if bytes.as_ref() == b"--" {
            i += 1;
            break;
        }
        if bytes.len() <= 1 || bytes[0] != b'-' {
            break;
        }

        let mut j = 1;
        while j < bytes.len() {
            let ch = bytes[j];
            match lookup_opt(&optstring, ch) {
                OptKind::Flag => {
                    out.write_all(&[b' ', b'-', ch])?;
                    j += 1;
                }
                OptKind::WithArg => {
                    if j + 1 < bytes.len() {
                        out.write_all(&[b' ', b'-', ch, b' '])?;
                        out.write_all(&bytes[j + 1..])?;
                    } else if i + 1 < rest.len() {
                        i += 1;
                        out.write_all(&[b' ', b'-', ch, b' '])?;
                        out.write_all(&os_str_bytes(&rest[i]))?;
                    } else {
                        if !silent {
                            let _ = writeln!(err, "getopt: option requires an argument -- {}", ch as char);
                        }
                        status_ok = false;
                    }
                    break;
                }
                OptKind::None => {
                    if !silent {
                        let _ = writeln!(err, "getopt: illegal option -- {}", ch as char);
                    }
                    status_ok = false;
                    j += 1;
                }
            }
        }
        i += 1;
    }

    out.write_all(b" --")?;
    for arg in &rest[i..] {
        out.write_all(b" ")?;
        out.write_all(&os_str_bytes(arg))?;
    }
    out.write_all(b"\n")?;
    out.flush()?;

    Ok(status_ok)
}

pub fn run(args: &[OsString]) -> CmdResult {
    if let Err(e) = robust_core::enter_sandbox() {
        eprintln!("getopt: capsicum: {e}");
        return ExitCode::FAILURE;
    }

    let stdout = io::stdout();
    let stderr = io::stderr();
    let mut out = stdout.lock();
    let mut err = stderr.lock();

    match run_getopt(args, &mut out, &mut err) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("getopt: stdout: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval(args: &[&str]) -> (Vec<u8>, bool) {
        let os_args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let mut out = Vec::new();
        let mut err = Vec::new();
        let ok = run_getopt(&os_args, &mut out, &mut err).unwrap();
        (out, ok)
    }

    #[test]
    fn parses_flags_and_optargs() {
        assert_eq!(
            eval(&["ab:c", "-a", "-bfoo", "-c", "rest"]),
            (b" -a -b foo -c -- rest\n".to_vec(), true)
        );
        assert_eq!(
            eval(&["ab:", "-ab", "val", "--", "-x"]),
            (b" -a -b val -- -x\n".to_vec(), true)
        );
    }

    #[test]
    fn reports_invalid_option_and_continues() {
        let (out, ok) = eval(&["a", "-az", "file"]);
        assert!(!ok);
        assert_eq!(out, b" -a -- file\n");
    }
}
