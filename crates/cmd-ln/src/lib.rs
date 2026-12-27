use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use robust_core::{CmdResult, os_str_bytes};

#[derive(Debug, Default)]
struct Options {
    sflag: bool,
    fflag: bool,
    big_fflag: bool,
    hflag: bool,
    iflag: bool,
    vflag: bool,
    wflag: bool,
    args: Vec<OsString>,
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
                    b'F' => opts.big_fflag = true,
                    b'L' | b'P' => {}
                    b'f' => {
                        opts.fflag = true;
                        opts.iflag = false;
                        opts.wflag = false;
                    }
                    b'h' | b'n' => opts.hflag = true,
                    b'i' => {
                        opts.iflag = true;
                        opts.fflag = false;
                    }
                    b's' => opts.sflag = true,
                    b'v' => opts.vflag = true,
                    b'w' => opts.wflag = true,
                    other => {
                        eprintln!("ln: illegal option -- {}", other as char);
                        return Err(())
                    }
                }
            }
            i += 1;
        } else {
            break;
        }
    }

    if !opts.sflag {
        opts.big_fflag = false;
    }
    if opts.big_fflag && !opts.iflag {
        opts.fflag = true;
        opts.wflag = false;
    }

    opts.args = args[i..].to_vec();
    if opts.args.is_empty() {
        return Err(());
    }
    Ok(opts)
}

#[cfg(unix)]
fn create_symlink(src: &Path, dst: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(src, dst)
}

#[cfg(not(unix))]
fn create_symlink(_src: &Path, _dst: &Path) -> io::Result<()> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "symlinks unsupported"))
}

fn confirm_replace(dst: &Path) -> bool {
    eprint!("replace {}? ", dst.display());
    let _ = io::stderr().flush();
    let mut line = String::new();
    if io::stdin().read_line(&mut line).is_ok() {
        matches!(line.bytes().next(), Some(b'y' | b'Y'))
    } else {
        false
    }
}

fn linkit(src: &Path, dst_in: &Path, is_dir: bool, opts: &Options) -> Result<(), String> {
    let mut dst = dst_in.to_path_buf();

    let target_is_dir = if is_dir {
        true
    } else if !opts.hflag {
        fs::metadata(&dst).map(|m| m.is_dir()).unwrap_or(false)
    } else {
        fs::symlink_metadata(&dst).map(|m| m.is_dir()).unwrap_or(false)
    };

    let dst_s = dst_in.to_string_lossy();
    let is_dot_or_slash = dst_s.ends_with('/') || dst_s == "." || dst_s == ".." || dst_s.ends_with("/.") || dst_s.ends_with("/..");
    if target_is_dir && (is_dot_or_slash || !(opts.big_fflag && opts.sflag)) {
        let Some(fname) = src.file_name() else {
            return Err(format!("{}: invalid source path", src.display()));
        };
        dst.push(fname);
    }

    if !opts.sflag && fs::symlink_metadata(src).is_err() {
        return Err(format!("{}: No such file or directory", src.display()));
    }

    if opts.wflag && opts.sflag {
        let check_path = if src.is_absolute() {
            src.to_path_buf()
        } else {
            dst.parent()
                .map(|p| p.join(src))
                .unwrap_or_else(|| src.to_path_buf())
        };
        if fs::metadata(&check_path).is_err() {
            eprintln!("ln: warning: {}: No such file or directory", src.display());
        }
    }

    if let Ok(meta) = fs::symlink_metadata(&dst) {
        if opts.iflag && !confirm_replace(&dst) {
            return Ok(());
        }
        if opts.fflag || opts.iflag {
            let rm_res = if meta.is_dir() && opts.big_fflag {
                fs::remove_dir(&dst)
            } else {
                fs::remove_file(&dst)
            };
            if let Err(e) = rm_res {
                return Err(format!("{}: {e}", dst.display()));
            }
        } else {
            return Err(format!("{}: File exists", dst.display()));
        }
    }

    let res = if opts.sflag {
        create_symlink(src, &dst)
    } else {
        fs::hard_link(src, &dst)
    };
    if let Err(e) = res {
        return Err(format!("{}: {e}", dst.display()));
    }

    if opts.vflag {
        let linkch = if opts.sflag { "->" } else { "=>" };
        println!("{} {linkch} {}", dst.display(), src.display());
    }
    Ok(())
}

/// Entry point when invoked as `link(1)` (hard link of 2 paths, no options).
pub fn run_link(args: &[OsString]) -> CmdResult {
    let mut i = 0;
    if args.first().is_some_and(|a| a == "--") {
        i = 1;
    } else if args
        .first()
        .is_some_and(|a| os_str_bytes(a).starts_with(b"-") && a.len() > 1)
    {
        eprintln!("usage: link source_file target_file");
        return ExitCode::FAILURE;
    }
    let rest = &args[i..];
    if rest.len() != 2 {
        eprintln!("usage: link source_file target_file");
        return ExitCode::FAILURE;
    }
    let src = Path::new(&rest[0]);
    let dst = Path::new(&rest[1]);
    if fs::metadata(src).is_ok_and(|m| m.is_dir()) {
        eprintln!("link: {}: Is a directory", src.display());
        return ExitCode::FAILURE;
    }
    if fs::symlink_metadata(dst).is_ok() {
        eprintln!("link: {}: File exists", dst.display());
        return ExitCode::FAILURE;
    }
    if let Err(e) = fs::hard_link(src, dst) {
        eprintln!("link: {}: {e}", dst.display());
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

pub fn run(args: &[OsString]) -> CmdResult {
    let opts = match parse_args(args) {
        Ok(o) => o,
        Err(()) => {
            eprintln!("usage: ln [-s [-F] | -L | -P] [-f | -i] [-hnv] source_file [target_file]");
            eprintln!("       ln [-s [-F] | -L | -P] [-f | -i] [-hnv] source_file ... target_dir");
            return ExitCode::FAILURE;
        }
    };

    let mut exit_code = ExitCode::SUCCESS;
    match opts.args.len() {
        1 => {
            if let Err(msg) = linkit(Path::new(&opts.args[0]), Path::new("."), true, &opts) {
                eprintln!("ln: {msg}");
                exit_code = ExitCode::FAILURE;
            }
        }
        2 => {
            if let Err(msg) = linkit(
                Path::new(&opts.args[0]),
                Path::new(&opts.args[1]),
                false,
                &opts,
            ) {
                eprintln!("ln: {msg}");
                exit_code = ExitCode::FAILURE;
            }
        }
        _ => {
            let target_dir = PathBuf::from(opts.args.last().unwrap());
            if opts.hflag {
                if let Ok(m) = fs::symlink_metadata(&target_dir) {
                    if m.file_type().is_symlink() {
                        eprintln!("ln: {}: Not a directory", target_dir.display());
                        return ExitCode::FAILURE;
                    }
                }
            }
            match fs::metadata(&target_dir) {
                Ok(m) if m.is_dir() => {}
                Ok(_) => {
                    eprintln!("ln: {}: Not a directory", target_dir.display());
                    return ExitCode::FAILURE;
                }
                Err(e) => {
                    eprintln!("ln: {}: {e}", target_dir.display());
                    return ExitCode::FAILURE;
                }
            }
            for src in &opts.args[..opts.args.len() - 1] {
                if let Err(msg) = linkit(Path::new(src), &target_dir, true, &opts) {
                    eprintln!("ln: {msg}");
                    exit_code = ExitCode::FAILURE;
                }
            }
        }
    }

    exit_code
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ln_flags() {
        let args: Vec<OsString> = ["-sfn", "src", "dst"].iter().map(OsString::from).collect();
        let o = parse_args(&args).unwrap();
        assert!(o.sflag && o.fflag && o.hflag);
        assert_eq!(o.args.len(), 2);
    }
}
