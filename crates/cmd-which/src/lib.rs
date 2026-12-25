use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use robust_core::{CmdResult, json_quote, os_str_bytes};

#[derive(Debug, Default, PartialEq, Eq)]
struct Options {
    all: bool,
    silent: bool,
    json: bool,
    resolve: bool,
    help: bool,
    programs: Vec<OsString>,
}

fn print_help() {
    println!("usage: which [-as] program ...");
    println!();
    println!("ROBUST extensions:");
    println!("  --json      Output matches as a JSON array");
    println!("  --resolve   Show canonicalized target path for symlinks");
    println!("  --help      Display this help message");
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
            match bytes.as_ref() {
                b"--help" => {
                    opts.help = true;
                    return Ok(opts);
                }
                b"--json" => opts.json = true,
                b"--resolve" => opts.resolve = true,
                _ => return Err(()),
            }
            i += 1;
            continue;
        }
        if bytes.len() > 1 && bytes[0] == b'-' {
            for &ch in &bytes[1..] {
                match ch {
                    b'a' => opts.all = true,
                    b's' => opts.silent = true,
                    other => {
                        eprintln!("which: illegal option -- {}", other as char);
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
    opts.programs = args[i..].to_vec();
    Ok(opts)
}

#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;

    let Ok(cpath) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    let access_ok = unsafe { libc::access(cpath.as_ptr(), libc::X_OK) == 0 };
    if !access_ok {
        return false;
    }
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    let is_root = unsafe { libc::getuid() == 0 };
    if is_root && (meta.permissions().mode() & 0o111) == 0 {
        return false;
    }
    true
}

#[cfg(not(unix))]
fn is_executable_file(path: &Path) -> bool {
    fs::metadata(path).map(|m| m.is_file()).unwrap_or(false)
}

fn join_dir_prog(dir: &[u8], prog: &OsStr) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::{OsStrExt, OsStringExt};
        let d = if dir.is_empty() { b"." as &[u8] } else { dir };
        let mut buf = Vec::with_capacity(d.len() + 1 + prog.as_bytes().len());
        buf.extend_from_slice(d);
        buf.push(b'/');
        buf.extend_from_slice(prog.as_bytes());
        PathBuf::from(OsString::from_vec(buf))
    }
    #[cfg(not(unix))]
    {
        let d = if dir.is_empty() {
            Path::new(".")
        } else {
            Path::new(std::str::from_utf8(dir).unwrap_or("."))
        };
        d.join(prog)
    }
}

pub fn run(args: &[OsString]) -> CmdResult {
    let opts = match parse_args(args) {
        Ok(o) => o,
        Err(()) => {
            eprintln!("usage: which [-as] program ...");
            return ExitCode::FAILURE;
        }
    };

    if opts.help {
        print_help();
        return ExitCode::SUCCESS;
    }

    let Some(path_env) = env::var_os("PATH") else {
        return ExitCode::FAILURE;
    };
    let path_bytes = os_str_bytes(&path_env);

    let stdout = io::stdout();
    let mut out = stdout.lock();
    let mut exit_code = ExitCode::SUCCESS;
    let mut json_entries: Vec<(String, String, Option<String>)> = Vec::new();

    for prog in &opts.programs {
        let prog_bytes = os_str_bytes(prog);
        let prog_str = prog.to_string_lossy().into_owned();
        if prog_bytes.contains(&b'/') {
            let candidate = Path::new(prog);
            if is_executable_file(candidate) {
                let resolved = if opts.resolve {
                    fs::canonicalize(candidate)
                        .ok()
                        .map(|p| p.display().to_string())
                } else {
                    None
                };
                if opts.json {
                    json_entries.push((prog_str, candidate.display().to_string(), resolved));
                } else if !opts.silent {
                    let _ = out.write_all(&prog_bytes);
                    if let Some(ref r) = resolved {
                        if r != &candidate.display().to_string() {
                            let _ = write!(out, " -> {r}");
                        }
                    }
                    let _ = out.write_all(b"\n");
                }
            } else {
                exit_code = ExitCode::FAILURE;
            }
            continue;
        }

        let mut found = false;
        for dir in path_bytes.split(|&b| b == b':') {
            let candidate = join_dir_prog(dir, prog);
            if is_executable_file(&candidate) {
                found = true;
                let resolved = if opts.resolve {
                    fs::canonicalize(&candidate)
                        .ok()
                        .map(|p| p.display().to_string())
                } else {
                    None
                };
                if opts.json {
                    json_entries.push((
                        prog_str.clone(),
                        candidate.display().to_string(),
                        resolved,
                    ));
                } else if !opts.silent {
                    let _ = out.write_all(&os_str_bytes(candidate.as_os_str()));
                    if let Some(ref r) = resolved {
                        if r != &candidate.display().to_string() {
                            let _ = write!(out, " -> {r}");
                        }
                    }
                    let _ = out.write_all(b"\n");
                }
                if !opts.all {
                    break;
                }
            }
        }
        if !found {
            exit_code = ExitCode::FAILURE;
        }
    }

    if opts.json && !opts.silent {
        let _ = write!(out, "[");
        for (idx, (prog, path, resolved)) in json_entries.iter().enumerate() {
            if idx > 0 {
                let _ = write!(out, ",");
            }
            let _ = write!(
                out,
                "{{\"program\":{},\"path\":{}",
                json_quote(prog),
                json_quote(path)
            );
            if let Some(r) = resolved {
                let _ = write!(out, ",\"resolved\":{}", json_quote(r));
            }
            let _ = write!(out, "}}");
        }
        let _ = writeln!(out, "]");
    }

    let _ = out.flush();
    exit_code
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_as_flags() {
        let o = parse_args(&[OsString::from("-as"), OsString::from("sh")]).unwrap();
        assert!(o.all && o.silent);
        assert_eq!(o.programs, vec![OsString::from("sh")]);
        assert!(parse_args(&[]).is_err());
        assert!(parse_args(&[OsString::from("-z"), OsString::from("sh")]).is_err());
    }
}
