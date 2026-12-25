use std::ffi::OsString;
use std::io::{self, Write};
use std::process::ExitCode;

use robust_core::{CmdResult, os_str_bytes};

fn parse_args(args: &[OsString]) -> Result<Vec<Vec<u8>>, ()> {
    let mut positional = Vec::new();
    let mut i = 0;

    while i < args.len() {
        let bytes = os_str_bytes(&args[i]);
        if bytes.as_ref() == b"--" {
            i += 1;
            break;
        }
        if bytes.len() > 1 && bytes[0] == b'-' {
            eprintln!("dirname: illegal option -- {}", bytes[1] as char);
            return Err(());
        }
        break;
    }

    while i < args.len() {
        positional.push(os_str_bytes(&args[i]).into_owned());
        i += 1;
    }

    if positional.is_empty() {
        return Err(());
    }

    Ok(positional)
}

/// POSIX `dirname(3)` byte-level computation.
pub fn posix_dirname(path: &[u8]) -> &[u8] {
    if path.is_empty() {
        return b".";
    }
    let trimmed = match path.iter().rposition(|&b| b != b'/') {
        Some(idx) => &path[..=idx],
        None => return b"/",
    };
    let Some(slash_idx) = trimmed.iter().rposition(|&b| b == b'/') else {
        return b".";
    };
    let prefix = &trimmed[..slash_idx];
    match prefix.iter().rposition(|&b| b != b'/') {
        Some(idx) => &prefix[..=idx],
        None => b"/",
    }
}

pub fn run_to<W: Write>(args: &[OsString], out: &mut W) -> Result<(), Option<io::Error>> {
    let positional = parse_args(args).map_err(|()| None)?;
    for item in &positional {
        out.write_all(posix_dirname(item)).map_err(Some)?;
        out.write_all(b"\n").map_err(Some)?;
    }
    out.flush().map_err(Some)
}

pub fn run(args: &[OsString]) -> CmdResult {
    if let Err(e) = robust_core::enter_sandbox() {
        eprintln!("dirname: capsicum: {e}");
        return ExitCode::FAILURE;
    }

    let stdout = io::stdout();
    let mut out = stdout.lock();
    match run_to(args, &mut out) {
        Ok(()) => ExitCode::SUCCESS,
        Err(None) => {
            eprintln!("usage: dirname string [...]");
            ExitCode::FAILURE
        }
        Err(Some(e)) => {
            eprintln!("dirname: stdout: {e}");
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
    fn posix_dirname_cases() {
        assert_eq!(eval(&["/usr/bin/sort"]), b"/usr/bin\n");
        assert_eq!(eval(&["/usr/bin/"]), b"/usr\n");
        assert_eq!(eval(&["/usr///bin///"]), b"/usr\n");
        assert_eq!(eval(&["/usr"]), b"/\n");
        assert_eq!(eval(&["/"]), b"/\n");
        assert_eq!(eval(&["///"]), b"/\n");
        assert_eq!(eval(&["foo"]), b".\n");
        assert_eq!(eval(&[""]), b".\n");
        assert_eq!(eval(&["a/b", "c/d/e"]), b"a\nc/d\n");
    }
}
