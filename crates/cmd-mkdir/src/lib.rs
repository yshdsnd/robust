use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use robust_core::{CmdResult, os_str_bytes};

const EX_USAGE: u8 = 64;

struct Options {
    pflag: bool,
    vflag: bool,
    mode: Option<u32>,
    dirs: Vec<OsString>,
}

fn parse_mode(spec: &str, base: u32) -> Result<u32, ()> {
    if spec.is_empty() {
        return Err(());
    }
    if spec.bytes().all(|b| matches!(b, b'0'..=b'7')) {
        return u32::from_str_radix(spec, 8).map_err(|_| ());
    }
    let mut mode = base;
    for clause in spec.split(',') {
        if clause.is_empty() {
            return Err(());
        }
        let bytes = clause.as_bytes();
        let mut i = 0;
        let mut who: u32 = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'u' => who |= 0o4700,
                b'g' => who |= 0o2070,
                b'o' => who |= 0o1007,
                b'a' => who |= 0o7777,
                _ => break,
            }
            i += 1;
        }
        if who == 0 {
            who = 0o7777;
        }
        if i >= bytes.len() {
            return Err(());
        }
        while i < bytes.len() {
            let op = bytes[i];
            if !matches!(op, b'+' | b'-' | b'=') {
                return Err(());
            }
            i += 1;
            let mut perm: u32 = 0;
            while i < bytes.len() && !matches!(bytes[i], b'+' | b'-' | b'=') {
                match bytes[i] {
                    b'r' => perm |= 0o444,
                    b'w' => perm |= 0o222,
                    b'x' | b'X' => perm |= 0o111,
                    b's' => perm |= 0o6000,
                    b't' => perm |= 0o1000,
                    other => {
                        eprintln!("mkdir: illegal option -- {}", other as char);
                        return Err(())
                    }
                }
                i += 1;
            }
            let masked = perm & who;
            match op {
                b'+' => mode |= masked,
                b'-' => mode &= !masked,
                b'=' => mode = (mode & !who) | masked,
                _ => unreachable!(),
            }
        }
    }
    Ok(mode)
}

fn parse_args(args: &[OsString]) -> Result<Options, Option<String>> {
    let mut pflag = false;
    let mut vflag = false;
    let mut mode_str: Option<String> = None;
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
                    b'p' => {
                        pflag = true;
                        j += 1;
                    }
                    b'v' => {
                        vflag = true;
                        j += 1;
                    }
                    b'm' => {
                        let val = if j + 1 < bytes.len() {
                            std::str::from_utf8(&bytes[j + 1..])
                                .map_err(|_| None)?
                                .to_string()
                        } else {
                            i += 1;
                            if i >= args.len() {
                                return Err(None);
                            }
                            args[i].to_str().ok_or(None)?.to_string()
                        };
                        mode_str = Some(val);
                        break;
                    }
                    other => {
                        eprintln!("mkdir: illegal option -- {}", other as char);
                        return Err(None)
                    }
                }
            }
            i += 1;
        } else {
            break;
        }
    }

    if i >= args.len() {
        return Err(None);
    }

    let mode = match mode_str {
        Some(ref s) => {
            let m = parse_mode(s, 0o777).map_err(|()| Some(format!("invalid file mode: {s}")))?;
            Some(m)
        }
        None => None,
    };

    Ok(Options {
        pflag,
        vflag,
        mode,
        dirs: args[i..].to_vec(),
    })
}

#[cfg(unix)]
fn apply_mode(path: &Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn apply_mode(_path: &Path, _mode: u32) -> io::Result<()> {
    Ok(())
}

fn create_parents(path: &Path, mode: Option<u32>, vflag: bool) -> io::Result<()> {
    let mut cur = PathBuf::new();
    let mut created_last = false;
    for comp in path.components() {
        cur.push(comp);
        if cur.as_os_str().is_empty() || cur == Path::new("/") {
            continue;
        }
        match fs::create_dir(&cur) {
            Ok(()) => {
                created_last = true;
                if vflag {
                    println!("{}", cur.display());
                }
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                created_last = false;
                let meta = fs::metadata(&cur)?;
                if !meta.is_dir() {
                    return Err(io::Error::new(io::ErrorKind::AlreadyExists, "File exists"));
                }
            }
            Err(e) => return Err(e),
        }
    }
    if created_last {
        if let Some(m) = mode {
            apply_mode(path, m)?;
        }
    }
    Ok(())
}

pub fn run(args: &[OsString]) -> CmdResult {
    let opts = match parse_args(args) {
        Ok(o) => o,
        Err(Some(msg)) => {
            eprintln!("mkdir: {msg}");
            return ExitCode::FAILURE;
        }
        Err(None) => {
            eprintln!("usage: mkdir [-pv] [-m mode] directory_name ...");
            return ExitCode::from(EX_USAGE);
        }
    };

    let mut exit_code = ExitCode::SUCCESS;
    for arg in &opts.dirs {
        let path = Path::new(arg);
        let res = if opts.pflag {
            create_parents(path, opts.mode, opts.vflag)
        } else {
            fs::create_dir(path).and_then(|()| {
                if opts.vflag {
                    println!("{}", path.display());
                }
                if let Some(m) = opts.mode {
                    apply_mode(path, m)?;
                }
                Ok(())
            })
        };
        if let Err(e) = res {
            eprintln!("mkdir: {}: {e}", path.display());
            exit_code = ExitCode::FAILURE;
        }
    }

    exit_code
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_octal_and_symbolic_modes() {
        assert_eq!(parse_mode("0755", 0o777), Ok(0o755));
        assert_eq!(parse_mode("700", 0o777), Ok(0o700));
        assert_eq!(parse_mode("u=rwx,go=rx", 0o777), Ok(0o755));
        assert_eq!(parse_mode("a-w", 0o777), Ok(0o555));
        assert!(parse_mode("invalid", 0o777).is_err());
    }
}
