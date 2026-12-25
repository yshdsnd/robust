use std::env;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io;
use std::path::Path;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use robust_core::{CmdResult, os_str_bytes};

const CHARSET: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

struct Options {
    dflag: bool,
    qflag: bool,
    tflag: bool,
    uflag: bool,
    prefer_tmpdir: bool,
    prefix: String,
    tmpdir: Option<String>,
    templates: Vec<String>,
}

fn parse_args(args: &[OsString]) -> Result<Options, ()> {
    let mut dflag = false;
    let mut qflag = false;
    let mut tflag = false;
    let mut uflag = false;
    let mut prefer_tmpdir = true;
    let mut prefix = "mktemp".to_string();
    let mut tmpdir: Option<String> = None;
    let mut i = 0;

    while i < args.len() {
        let bytes = os_str_bytes(&args[i]);
        if bytes.as_ref() == b"--" {
            i += 1;
            break;
        }
        if bytes.starts_with(b"--") {
            let s = args[i].to_str().ok_or(())?;
            if s == "--directory" {
                dflag = true;
            } else if s == "--quiet" {
                qflag = true;
            } else if s == "--dry-run" {
                uflag = true;
            } else if s == "--tmpdir" {
                tmpdir = env::var("TMPDIR").ok();
                prefer_tmpdir = false;
            } else if let Some(val) = s.strip_prefix("--tmpdir=") {
                tmpdir = if val.is_empty() {
                    env::var("TMPDIR").ok()
                } else {
                    Some(val.to_string())
                };
                prefer_tmpdir = false;
            } else {
                return Err(());
            }
            i += 1;
            continue;
        }

        if bytes.len() > 1 && bytes[0] == b'-' {
            let mut j = 1;
            while j < bytes.len() {
                match bytes[j] {
                    b'd' => {
                        dflag = true;
                        j += 1;
                    }
                    b'q' => {
                        qflag = true;
                        j += 1;
                    }
                    b'u' => {
                        uflag = true;
                        j += 1;
                    }
                    b'p' | b't' => {
                        let flag = bytes[j];
                        let val = if j + 1 < bytes.len() {
                            std::str::from_utf8(&bytes[j + 1..])
                                .map_err(|_| ())?
                                .to_string()
                        } else {
                            i += 1;
                            if i >= args.len() {
                                return Err(());
                            }
                            args[i].to_str().ok_or(())?.to_string()
                        };
                        if flag == b'p' {
                            tmpdir = if val.is_empty() {
                                env::var("TMPDIR").ok()
                            } else {
                                Some(val)
                            };
                            prefer_tmpdir = false;
                        } else {
                            prefix = val;
                            tflag = true;
                        }
                        break;
                    }
                    other => {
                        eprintln!("mktemp: illegal option -- {}", other as char);
                        return Err(())
                    }
                }
            }
            i += 1;
        } else {
            break;
        }
    }

    let templates: Vec<String> = args[i..]
        .iter()
        .map(|s| s.to_string_lossy().into_owned())
        .collect();

    Ok(Options {
        dflag,
        qflag,
        tflag,
        uflag,
        prefer_tmpdir,
        prefix,
        tmpdir,
        templates,
    })
}

fn next_rand(state: &mut u64) -> u64 {
    *state ^= *state >> 12;
    *state ^= *state << 25;
    *state ^= *state >> 27;
    state.wrapping_mul(0x2545F4914F6CDD1D)
}

fn fill_template(tmpl: &str, state: &mut u64) -> String {
    let bytes = tmpl.as_bytes();
    let x_count = bytes.iter().rev().take_while(|&&b| b == b'X').count();
    if x_count == 0 {
        return tmpl.to_string();
    }
    let prefix = &tmpl[..tmpl.len() - x_count];
    let mut out = String::with_capacity(tmpl.len());
    out.push_str(prefix);
    for _ in 0..x_count {
        let idx = (next_rand(state) as usize) % CHARSET.len();
        out.push(CHARSET[idx] as char);
    }
    out
}

fn create_temp(tmpl: &str, dflag: bool, uflag: bool, state: &mut u64) -> io::Result<String> {
    for _ in 0..1000 {
        let candidate = fill_template(tmpl, state);
        let path = Path::new(&candidate);
        if dflag {
            match fs::create_dir(path) {
                Ok(()) => {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
                    }
                    if uflag {
                        let _ = fs::remove_dir(path);
                    }
                    return Ok(candidate);
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        } else {
            let mut oo = OpenOptions::new();
            oo.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                oo.mode(0o600);
            }
            match oo.open(path) {
                Ok(f) => {
                    drop(f);
                    if uflag {
                        let _ = fs::remove_file(path);
                    }
                    return Ok(candidate);
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not create unique temporary path",
    ))
}

pub fn run(args: &[OsString]) -> CmdResult {
    let mut opts = match parse_args(args) {
        Ok(o) => o,
        Err(()) => {
            eprintln!("usage: mktemp [-d] [-p tmpdir] [-q] [-t prefix] [-u] template ...");
            eprintln!("       mktemp [-d] [-p tmpdir] [-q] [-u] -t prefix");
            return ExitCode::FAILURE;
        }
    };

    if !opts.tflag && opts.templates.is_empty() {
        opts.tflag = true;
        opts.prefix = "tmp".to_string();
        opts.prefer_tmpdir = false;
    }

    let mut targets: Vec<String> = Vec::new();
    if opts.tflag {
        let envtmp = if opts.prefer_tmpdir || opts.tmpdir.is_none() {
            env::var("TMPDIR").ok().filter(|s| !s.is_empty())
        } else {
            None
        };
        let dir = envtmp
            .or_else(|| opts.tmpdir.clone())
            .unwrap_or_else(|| "/tmp".to_string());
        let tmpl = if dir.ends_with('/') {
            format!("{dir}{}.XXXXXXXXXX", opts.prefix)
        } else {
            format!("{dir}/{}.XXXXXXXXXX", opts.prefix)
        };
        targets.push(tmpl);
    }

    for t in &opts.templates {
        if !opts.tflag {
            if let Some(ref dir) = opts.tmpdir {
                targets.push(format!("{dir}/{t}"));
                continue;
            }
        }
        targets.push(t.clone());
    }

    let mut state = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0xdead_beef)
        ^ ((std::process::id() as u64) << 32);

    let mut exit_code = ExitCode::SUCCESS;
    for tmpl in &targets {
        match create_temp(tmpl, opts.dflag, opts.uflag, &mut state) {
            Ok(name) => println!("{name}"),
            Err(e) => {
                exit_code = ExitCode::FAILURE;
                if !opts.qflag {
                    eprintln!("mktemp: failed on {tmpl}: {e}");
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
    fn fills_trailing_xs() {
        let mut s = 12345u64;
        let out = fill_template("/tmp/foo.XXXXXX", &mut s);
        assert!(out.starts_with("/tmp/foo."));
        assert_eq!(out.len(), "/tmp/foo.XXXXXX".len());
    }
}
