use std::ffi::OsString;
use std::io::{self, Write};
use std::process::ExitCode;

use robust_core::{CmdResult, os_str_bytes};

#[derive(Debug, Default, PartialEq, Eq)]
struct Options {
    aflag: bool,
    suffix: Option<Vec<u8>>,
}

fn parse_args(args: &[OsString]) -> Result<(Options, Vec<Vec<u8>>), ()> {
    let mut opts = Options::default();
    let mut positional = Vec::new();
    let mut i = 0;

    while i < args.len() {
        let bytes = os_str_bytes(&args[i]);
        if bytes.as_ref() == b"--" {
            i += 1;
            break;
        }
        if bytes.len() > 1 && bytes[0] == b'-' {
            let mut j = 1;
            while j < bytes.len() {
                match bytes[j] {
                    b'a' => {
                        opts.aflag = true;
                        j += 1;
                    }
                    b's' => {
                        if j + 1 < bytes.len() {
                            opts.suffix = Some(bytes[j + 1..].to_vec());
                        } else {
                            i += 1;
                            if i >= args.len() {
                                return Err(());
                            }
                            opts.suffix = Some(os_str_bytes(&args[i]).into_owned());
                        }
                        break;
                    }
                    other => {
                        eprintln!("basename: illegal option -- {}", other as char);
                        return Err(())
                    }
                }
            }
            i += 1;
        } else {
            break;
        }
    }

    while i < args.len() {
        positional.push(os_str_bytes(&args[i]).into_owned());
        i += 1;
    }

    Ok((opts, positional))
}

/// POSIX `basename(3)` byte-level computation.
pub fn posix_basename(path: &[u8]) -> &[u8] {
    if path.is_empty() {
        return b".";
    }
    let trimmed = match path.iter().rposition(|&b| b != b'/') {
        Some(idx) => &path[..=idx],
        None => return b"/",
    };
    match trimmed.iter().rposition(|&b| b == b'/') {
        Some(idx) => &trimmed[idx + 1..],
        None => trimmed,
    }
}

/// Strip `suffix` if strictly shorter than `name` and aligned on a UTF-8 char
/// boundary when `name` is valid UTF-8 (mirroring FreeBSD `stripsuffix`).
pub fn strip_suffix<'a>(name: &'a [u8], suffix: &[u8]) -> &'a [u8] {
    if suffix.is_empty() || name.len() <= suffix.len() || !name.ends_with(suffix) {
        return name;
    }
    let cut = name.len() - suffix.len();
    if let Ok(s) = std::str::from_utf8(name) {
        if !s.is_char_boundary(cut) {
            return name;
        }
    }
    &name[..cut]
}

pub fn run_to<W: Write>(args: &[OsString], out: &mut W) -> Result<(), Option<io::Error>> {
    let (mut opts, mut positional) = parse_args(args).map_err(|()| None)?;
    if positional.is_empty() {
        return Err(None);
    }

    // FreeBSD basename.c: empty first argument prints a blank line and exits 0.
    if positional[0].is_empty() {
        out.write_all(b"\n").map_err(Some)?;
        return out.flush().map_err(Some);
    }

    if opts.suffix.is_none() && !opts.aflag && positional.len() == 2 {
        opts.suffix = Some(positional.pop().unwrap());
    }

    let suffix = opts.suffix.as_deref().unwrap_or(b"");
    for item in &positional {
        let base = posix_basename(item);
        let stripped = strip_suffix(base, suffix);
        out.write_all(stripped).map_err(Some)?;
        out.write_all(b"\n").map_err(Some)?;
    }

    out.flush().map_err(Some)
}

pub fn run(args: &[OsString]) -> CmdResult {
    if let Err(e) = robust_core::enter_sandbox() {
        eprintln!("basename: capsicum: {e}");
        return ExitCode::FAILURE;
    }

    let stdout = io::stdout();
    let mut out = stdout.lock();
    match run_to(args, &mut out) {
        Ok(()) => ExitCode::SUCCESS,
        Err(None) => {
            eprintln!("usage: basename string [suffix]");
            eprintln!("       basename [-a] [-s suffix] string [...]");
            ExitCode::FAILURE
        }
        Err(Some(e)) => {
            eprintln!("basename: stdout: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval(args: &[&str]) -> Vec<u8> {
        let os_args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let mut out = Vec::new();
        run_to(&os_args, &mut out).unwrap();
        out
    }

    #[test]
    fn basic_and_slashes() {
        assert_eq!(eval(&["/usr/bin/sort"]), b"sort\n");
        assert_eq!(eval(&["/usr/bin/"]), b"bin\n");
        assert_eq!(eval(&["/"]), b"/\n");
        assert_eq!(eval(&["///"]), b"/\n");
        assert_eq!(eval(&[""]), b"\n");
    }

    #[test]
    fn suffix_stripping() {
        assert_eq!(eval(&["/usr/bin/foo.c", ".c"]), b"foo\n");
        assert_eq!(eval(&[".c", ".c"]), b".c\n");
        assert_eq!(eval(&["-s", ".h", "a/b.h", "c/d.h"]), b"b\nd\n");
        assert_eq!(eval(&["-s.h", "a/b.h", "c/d.h"]), b"b\nd\n");
        assert_eq!(eval(&["-a", "/a/b", "/c/d"]), b"b\nd\n");
    }
}
