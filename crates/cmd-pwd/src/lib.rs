use std::env;
use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;

use robust_core::{CmdResult, os_str_bytes};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Logical,
    Physical,
}

fn parse_args(args: &[OsString]) -> Result<Mode, ()> {
    let mut mode = Mode::Logical;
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
                    b'L' => mode = Mode::Logical,
                    b'P' => mode = Mode::Physical,
                    other => {
                        eprintln!("pwd: illegal option -- {}", other as char);
                        return Err(())
                    }
                }
            }
            i += 1;
        } else {
            break;
        }
    }

    if i < args.len() {
        return Err(());
    }

    Ok(mode)
}

fn has_dot_component(bytes: &[u8]) -> bool {
    if !bytes.starts_with(b"/") {
        return true;
    }
    for comp in bytes[1..].split(|&b| b == b'/') {
        if comp == b"." || comp == b".." {
            return true;
        }
    }
    false
}

#[cfg(unix)]
fn same_dir(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (fs::metadata(a), fs::metadata(b)) {
        (Ok(ma), Ok(mb)) => ma.dev() == mb.dev() && ma.ino() == mb.ino(),
        _ => false,
    }
}

#[cfg(not(unix))]
fn same_dir(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => false,
    }
}

fn getcwd_logical() -> Option<OsString> {
    let pwd = env::var_os("PWD")?;
    let bytes = os_str_bytes(&pwd);
    if has_dot_component(&bytes) {
        return None;
    }
    if !same_dir(Path::new(&pwd), Path::new(".")) {
        return None;
    }
    Some(pwd)
}

pub fn run(args: &[OsString]) -> CmdResult {
    let mode = match parse_args(args) {
        Ok(m) => m,
        Err(()) => {
            eprintln!("usage: pwd [-L | -P]");
            return ExitCode::FAILURE;
        }
    };

    let dir = if mode == Mode::Logical {
        getcwd_logical().or_else(|| env::current_dir().ok().map(OsString::from))
    } else {
        env::current_dir().ok().map(OsString::from)
    };

    let Some(dir) = dir else {
        eprintln!("pwd: .: {}", io::Error::last_os_error());
        return ExitCode::FAILURE;
    };

    let stdout = io::stdout();
    let mut out = stdout.lock();
    if let Err(e) = out
        .write_all(&os_str_bytes(&dir))
        .and_then(|()| out.write_all(b"\n"))
        .and_then(|()| out.flush())
    {
        eprintln!("pwd: stdout: {e}");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_mode_flags() {
        assert_eq!(parse_args(&[]), Ok(Mode::Logical));
        assert_eq!(parse_args(&[OsString::from("-L")]), Ok(Mode::Logical));
        assert_eq!(parse_args(&[OsString::from("-P")]), Ok(Mode::Physical));
        assert_eq!(
            parse_args(&[OsString::from("-P"), OsString::from("-L")]),
            Ok(Mode::Logical)
        );
        assert_eq!(
            parse_args(&[OsString::from("-L"), OsString::from("-P")]),
            Ok(Mode::Physical)
        );
        assert_eq!(parse_args(&[OsString::from("-LP")]), Ok(Mode::Physical));
        assert_eq!(parse_args(&[OsString::from("--")]), Ok(Mode::Logical));
        assert!(parse_args(&[OsString::from("extra")]).is_err());
        assert!(parse_args(&[OsString::from("-x")]).is_err());
    }

    #[test]
    fn dot_component_detection() {
        assert!(!has_dot_component(b"/"));
        assert!(!has_dot_component(b"/tmp/foo/bar"));
        assert!(!has_dot_component(b"/tmp/.hidden/..dots"));
        assert!(has_dot_component(b"relative/path"));
        assert!(has_dot_component(b"/tmp/./bar"));
        assert!(has_dot_component(b"/tmp/../bar"));
        assert!(has_dot_component(b"/tmp/."));
        assert!(has_dot_component(b"/tmp/.."));
    }
}
