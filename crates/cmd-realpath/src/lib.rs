use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;

use robust_core::{CmdResult, os_str_bytes};

#[derive(Debug, Default, PartialEq, Eq)]
struct Options {
    qflag: bool,
    relative_to: Option<OsString>,
    help: bool,
    paths: Vec<OsString>,
}

fn print_help() {
    println!("usage: realpath [-q] [path ...]");
    println!();
    println!("ROBUST extensions:");
    println!("  --relative-to=DIR   Print the resolved path relative to DIR");
    println!("  --help              Display this help message");
}

fn make_relative(target: &Path, base: &Path) -> PathBuf {
    let t_comps: Vec<Component<'_>> = target.components().collect();
    let b_comps: Vec<Component<'_>> = base.components().collect();
    let mut common = 0;
    while common < t_comps.len() && common < b_comps.len() && t_comps[common] == b_comps[common] {
        common += 1;
    }
    let mut rel = PathBuf::new();
    for _ in common..b_comps.len() {
        rel.push("..");
    }
    for comp in &t_comps[common..] {
        rel.push(comp.as_os_str());
    }
    if rel.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        rel
    }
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
        if bytes.starts_with(b"--") {
            let s = args[i].to_str().ok_or(())?;
            if s == "--help" {
                opts.help = true;
                return Ok(opts);
            } else if let Some(val) = s.strip_prefix("--relative-to=") {
                opts.relative_to = Some(OsString::from(val));
            } else if s == "--relative-to" {
                i += 1;
                if i >= args.len() {
                    return Err(());
                }
                opts.relative_to = Some(args[i].clone());
            } else {
                return Err(());
            }
            i += 1;
            continue;
        }
        if bytes.len() > 1 && bytes[0] == b'-' {
            for &ch in &bytes[1..] {
                match ch {
                    b'q' => opts.qflag = true,
                    other => {
                        eprintln!("realpath: illegal option -- {}", other as char);
                        return Err(())
                    }
                }
            }
            i += 1;
            continue;
        }
        break;
    }

    opts.paths = args[i..].to_vec();
    Ok(opts)
}

pub fn run(args: &[OsString]) -> CmdResult {
    let mut opts = match parse_args(args) {
        Ok(parsed) => parsed,
        Err(()) => {
            eprintln!("usage: realpath [-q] [path ...]");
            return ExitCode::FAILURE;
        }
    };

    if opts.help {
        print_help();
        return ExitCode::SUCCESS;
    }

    let base = match opts.relative_to {
        Some(ref dir) => match fs::canonicalize(Path::new(dir)) {
            Ok(p) => Some(p),
            Err(e) => {
                if !opts.qflag {
                    eprintln!("realpath: {}: {e}", Path::new(dir).display());
                }
                return ExitCode::FAILURE;
            }
        },
        None => None,
    };

    if opts.paths.is_empty() {
        opts.paths.push(OsString::from("."));
    }

    let stdout = io::stdout();
    let mut out = stdout.lock();
    let mut exit_code = ExitCode::SUCCESS;

    for arg in &opts.paths {
        let path = Path::new(arg);
        match fs::canonicalize(path) {
            Ok(resolved) => {
                let display_path = match base {
                    Some(ref b) => make_relative(&resolved, b),
                    None => resolved,
                };
                if let Err(e) = out
                    .write_all(&os_str_bytes(display_path.as_os_str()))
                    .and_then(|()| out.write_all(b"\n"))
                {
                    eprintln!("realpath: stdout: {e}");
                    return ExitCode::FAILURE;
                }
            }
            Err(e) => {
                if !opts.qflag {
                    eprintln!("realpath: {}: {e}", path.display());
                }
                exit_code = ExitCode::FAILURE;
            }
        }
    }

    if let Err(e) = out.flush() {
        eprintln!("realpath: stdout: {e}");
        return ExitCode::FAILURE;
    }

    exit_code
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_q_and_paths() {
        let o = parse_args(&[]).unwrap();
        assert!(!o.qflag && o.paths.is_empty());

        let o = parse_args(&[OsString::from("-q"), OsString::from("/tmp")]).unwrap();
        assert!(o.qflag && o.paths == vec![OsString::from("/tmp")]);

        let o = parse_args(&[OsString::from("--"), OsString::from("-q")]).unwrap();
        assert!(!o.qflag && o.paths == vec![OsString::from("-q")]);

        assert!(parse_args(&[OsString::from("-z")]).is_err());
        assert_eq!(
            make_relative(Path::new("/a/b/c"), Path::new("/a/d")),
            PathBuf::from("../b/c")
        );
    }
}
