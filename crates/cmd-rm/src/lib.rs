use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;

use robust_core::{CmdResult, os_str_bytes};

#[derive(Debug, Default)]
struct Options {
    dflag: bool,
    fflag: bool,
    iflag: bool,
    big_iflag: bool,
    rflag: bool,
    vflag: bool,
    files: Vec<OsString>,
}

fn parse_args(args: &[OsString]) -> Result<Options, ()> {
    let mut opts = Options::default();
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
                    b'd' => opts.dflag = true,
                    b'f' => {
                        opts.fflag = true;
                        opts.iflag = false;
                    }
                    b'i' => {
                        opts.iflag = true;
                        opts.fflag = false;
                    }
                    b'I' => opts.big_iflag = true,
                    b'P' | b'W' | b'x' => {}
                    b'r' | b'R' => opts.rflag = true,
                    b'v' => opts.vflag = true,
                    other => {
                        eprintln!("rm: illegal option -- {}", other as char);
                        return Err(())
                    }
                }
            }
            i += 1;
        } else {
            break;
        }
    }

    opts.files = args[i..].to_vec();
    Ok(opts)
}

fn confirm(prompt: &str) -> bool {
    eprint!("{prompt}");
    let _ = io::stderr().flush();
    let mut line = String::new();
    if io::stdin().read_line(&mut line).is_ok() {
        matches!(line.bytes().next(), Some(b'y' | b'Y'))
    } else {
        false
    }
}

fn is_dot_or_dotdot(path: &Path) -> bool {
    let bytes = os_str_bytes(path.as_os_str());
    let trimmed = match bytes.iter().rposition(|&b| b != b'/') {
        Some(idx) => &bytes[..=idx],
        None => return false,
    };
    let base = match trimmed.iter().rposition(|&b| b == b'/') {
        Some(idx) => &trimmed[idx + 1..],
        None => trimmed,
    };
    base == b"." || base == b".."
}

fn is_root_slash(path: &Path) -> bool {
    let bytes = os_str_bytes(path.as_os_str());
    !bytes.is_empty() && bytes.iter().all(|&b| b == b'/')
}

fn remove_recursive(path: &Path, opts: &Options) -> Result<(), bool> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if opts.fflag && e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => {
            eprintln!("rm: {}: {e}", path.display());
            return Err(true);
        }
    };

    if meta.is_dir() {
        let mut had_err = false;
        let entries = match fs::read_dir(path) {
            Ok(rd) => rd,
            Err(e) => {
                eprintln!("rm: {}: {e}", path.display());
                return Err(true);
            }
        };
        for entry in entries {
            match entry {
                Ok(ent) => {
                    if remove_recursive(&ent.path(), opts).is_err() {
                        had_err = true;
                    }
                }
                Err(e) => {
                    eprintln!("rm: {}: {e}", path.display());
                    had_err = true;
                }
            }
        }
        if opts.iflag && !confirm(&format!("remove {}? ", path.display())) {
            return if had_err { Err(true) } else { Ok(()) };
        }
        if let Err(e) = fs::remove_dir(path) {
            eprintln!("rm: {}: {e}", path.display());
            return Err(true);
        }
        if opts.vflag {
            println!("{}", path.display());
        }
        if had_err { Err(true) } else { Ok(()) }
    } else {
        if opts.iflag && !confirm(&format!("remove {}? ", path.display())) {
            return Ok(());
        }
        if let Err(e) = fs::remove_file(path) {
            eprintln!("rm: {}: {e}", path.display());
            return Err(true);
        }
        if opts.vflag {
            println!("{}", path.display());
        }
        Ok(())
    }
}

/// Entry point when invoked as `unlink(1)`.
pub fn run_unlink(args: &[OsString]) -> CmdResult {
    let target = match args {
        [f] if f != "--" => f,
        [sep, f] if sep == "--" => f,
        _ => {
            eprintln!("usage: unlink file");
            return ExitCode::FAILURE;
        }
    };
    let path = Path::new(target);
    if let Err(e) = fs::remove_file(path) {
        eprintln!("unlink: {}: {e}", path.display());
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

pub fn run(args: &[OsString]) -> CmdResult {
    let opts = match parse_args(args) {
        Ok(o) => o,
        Err(()) => {
            eprintln!("usage: rm [-f | -i] [-dIPRrvWx] file ...");
            return ExitCode::FAILURE;
        }
    };

    if opts.files.is_empty() {
        if opts.fflag {
            return ExitCode::SUCCESS;
        }
        eprintln!("usage: rm [-f | -i] [-dIPRrvWx] file ...");
        return ExitCode::FAILURE;
    }

    if opts.big_iflag && (opts.rflag || opts.files.len() > 3) {
        if !confirm(&format!("remove {} files? ", opts.files.len())) {
            return ExitCode::FAILURE;
        }
    }

    let mut exit_code = ExitCode::SUCCESS;
    for arg in &opts.files {
        let path = Path::new(arg);
        if is_dot_or_dotdot(path) {
            eprintln!("rm: \".\" and \"..\" may not be removed");
            exit_code = ExitCode::FAILURE;
            continue;
        }
        if is_root_slash(path) {
            eprintln!("rm: \"/\" may not be removed");
            exit_code = ExitCode::FAILURE;
            continue;
        }

        if opts.rflag {
            if remove_recursive(path, &opts).is_err() {
                exit_code = ExitCode::FAILURE;
            }
        } else {
            let meta = match fs::symlink_metadata(path) {
                Ok(m) => m,
                Err(e) if opts.fflag && e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => {
                    eprintln!("rm: {}: {e}", path.display());
                    exit_code = ExitCode::FAILURE;
                    continue;
                }
            };
            if meta.is_dir() && !opts.dflag {
                eprintln!("rm: {}: is a directory", path.display());
                exit_code = ExitCode::FAILURE;
                continue;
            }
            if opts.iflag && !confirm(&format!("remove {}? ", path.display())) {
                continue;
            }
            let res = if meta.is_dir() {
                fs::remove_dir(path)
            } else {
                fs::remove_file(path)
            };
            if let Err(e) = res {
                eprintln!("rm: {}: {e}", path.display());
                exit_code = ExitCode::FAILURE;
            } else if opts.vflag {
                println!("{}", path.display());
            }
        }
    }

    exit_code
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protects_dot_and_root() {
        assert!(is_dot_or_dotdot(Path::new(".")));
        assert!(is_dot_or_dotdot(Path::new("..")));
        assert!(is_dot_or_dotdot(Path::new("/tmp/..")));
        assert!(!is_dot_or_dotdot(Path::new("/tmp/.hidden")));
        assert!(is_root_slash(Path::new("/")));
        assert!(is_root_slash(Path::new("///")));
        assert!(!is_root_slash(Path::new("/tmp")));
    }
}
