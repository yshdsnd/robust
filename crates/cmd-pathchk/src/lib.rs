use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::Path;
use std::process::ExitCode;

use robust_core::{CmdResult, os_str_bytes};

const POSIX_NAME_MAX: usize = 14;
const POSIX_PATH_MAX: usize = 256;
const DEFAULT_NAME_MAX: usize = 255;
const DEFAULT_PATH_MAX: usize = 1024;

fn parse_args(args: &[OsString]) -> Result<(bool, bool, Vec<OsString>), ()> {
    let mut pflag = false;
    let mut big_pflag = false;
    let mut i = 0;

    while i < args.len() {
        let bytes = os_str_bytes(&args[i]);
        if bytes.as_ref() == b"--" {
            i += 1;
            break;
        }
        if bytes.len() > 1 && bytes[0] == b'-' {
            for &ch in &bytes[1..] {
                match ch {
                    b'p' => pflag = true,
                    b'P' => big_pflag = true,
                    other => {
                        eprintln!("pathchk: illegal option -- {}", other as char);
                        return Err(())
                    }
                }
            }
            i += 1;
        } else {
            break;
        }
    }

    if i >= args.len() {
        return Err(());
    }

    Ok((pflag, big_pflag, args[i..].to_vec()))
}

fn is_portable_component(comp: &[u8]) -> bool {
    comp.iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn check_path(arg: &OsString, pflag: bool, big_pflag: bool) -> bool {
    let bytes = os_str_bytes(arg);
    let display = Path::new(arg).display();

    if big_pflag && bytes.is_empty() {
        eprintln!("pathchk: {display}: empty pathname");
        return false;
    }

    if (big_pflag || pflag)
        && (bytes.starts_with(b"-") || bytes.windows(2).any(|w| w == b"/-"))
    {
        eprintln!("pathchk: {display}: contains a component starting with '-'");
        return false;
    }

    let namemax = if pflag {
        POSIX_NAME_MAX
    } else {
        DEFAULT_NAME_MAX
    };
    let pathmax = if pflag {
        POSIX_PATH_MAX
    } else {
        DEFAULT_PATH_MAX
    };

    let mut pos = 0usize;
    while pos < bytes.len() {
        while pos < bytes.len() && bytes[pos] == b'/' {
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }
        let start = pos;
        while pos < bytes.len() && bytes[pos] != b'/' {
            pos += 1;
        }
        let comp = &bytes[start..pos];
        if comp.len() > namemax {
            eprintln!(
                "pathchk: {display}: {}: component too long (limit {namemax})",
                String::from_utf8_lossy(comp)
            );
            return false;
        }
        if pflag && !is_portable_component(comp) {
            eprintln!(
                "pathchk: {display}: {}: component contains non-portable character",
                String::from_utf8_lossy(comp)
            );
            return false;
        }
        if !pflag {
            let prefix_bytes = &bytes[..pos];
            #[cfg(unix)]
            let prefix_path = {
                use std::os::unix::ffi::OsStrExt;
                Path::new(std::ffi::OsStr::from_bytes(prefix_bytes))
            };
            #[cfg(not(unix))]
            let prefix_owned = String::from_utf8_lossy(prefix_bytes).into_owned();
            #[cfg(not(unix))]
            let prefix_path = Path::new(&prefix_owned);

            if let Err(e) = fs::metadata(prefix_path) {
                if e.kind() != io::ErrorKind::NotFound {
                    eprintln!("pathchk: {display}: {e}");
                    return false;
                }
            }
        }
    }

    if bytes.len() >= pathmax {
        eprintln!("pathchk: {display}: path too long (limit {})", pathmax - 1);
        return false;
    }

    true
}

pub fn run(args: &[OsString]) -> CmdResult {
    let (pflag, big_pflag, paths) = match parse_args(args) {
        Ok(parsed) => parsed,
        Err(()) => {
            eprintln!("usage: pathchk [-Pp] pathname ...");
            return ExitCode::FAILURE;
        }
    };

    let mut ok = true;
    for p in &paths {
        if !check_path(p, pflag, big_pflag) {
            ok = false;
        }
    }

    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_checks() {
        assert!(check_path(&OsString::from("foo/bar_1.txt"), true, false));
        assert!(!check_path(&OsString::from("foo/bar baz"), true, false));
        assert!(!check_path(&OsString::from("foo/-bar"), true, false));
        assert!(!check_path(&OsString::from(""), false, true));
        assert!(!check_path(&OsString::from("abcdefghijklmnop"), true, false));
    }
}
