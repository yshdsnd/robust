use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::process::ExitCode;

use bzip2::Compression;
use bzip2::read::MultiBzDecoder;
use bzip2::write::BzEncoder;
use robust_core::enter_sandbox;

fn usage() -> ExitCode {
    eprintln!("usage: bzip2 [-123456789cdfktv] [file ...]");
    ExitCode::FAILURE
}

fn compress_stream<R: io::Read, W: Write>(mut r: R, w: W, level: u32) -> io::Result<()> {
    let mut enc = BzEncoder::new(w, Compression::new(level));
    io::copy(&mut r, &mut enc)?;
    enc.finish()?;
    Ok(())
}

fn decompress_stream<R: io::Read, W: Write>(r: R, mut w: W) -> io::Result<()> {
    let mut dec = MultiBzDecoder::new(r);
    io::copy(&mut dec, &mut w)?;
    Ok(())
}

fn run_common(args: &[OsString], default_decompress: bool, default_stdout: bool) -> ExitCode {
    let mut decompress = default_decompress;
    let mut to_stdout = default_stdout;
    let mut force = false;
    let mut keep = false;
    let mut test_only = false;
    let mut verbose = false;
    let mut level: u32 = 9;
    let mut files: Vec<PathBuf> = Vec::new();

    let mut parsing = true;
    for arg in args {
        if parsing {
            let b = arg.as_bytes();
            if b == b"--" {
                parsing = false;
                continue;
            }
            if b.len() > 1 && b[0] == b'-' {
                for &ch in &b[1..] {
                    match ch {
                        b'c' => to_stdout = true,
                        b'd' => decompress = true,
                        b'f' => force = true,
                        b'k' => keep = true,
                        b't' => {
                            test_only = true;
                            decompress = true;
                        }
                        b'v' => verbose = true,
                        b'q' | b'z' | b's' => {}
                        b'1'..=b'9' => level = (ch - b'0') as u32,
                        other => {
                            eprintln!("bzip2: illegal option -- {}", other as char);
                            return usage()
                        }
                    }
                }
                continue;
            }
            parsing = false;
        }
        files.push(PathBuf::from(arg));
    }

    if files.is_empty() {
        let _ = enter_sandbox();
        let stdin = io::stdin();
        let stdout = io::stdout();
        let res = if test_only {
            decompress_stream(stdin.lock(), io::sink())
        } else if decompress {
            decompress_stream(stdin.lock(), stdout.lock())
        } else {
            compress_stream(stdin.lock(), stdout.lock(), level)
        };
        return match res {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("bzip2: {e}");
                ExitCode::FAILURE
            }
        };
    }

    let mut had_err = false;
    for path in &files {
        let src = match File::open(path) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("bzip2: {}: {e}", path.display());
                had_err = true;
                continue;
            }
        };

        if test_only {
            if let Err(e) = decompress_stream(src, io::sink()) {
                eprintln!("bzip2: {}: {e}", path.display());
                had_err = true;
            } else if verbose {
                eprintln!("{}: ok", path.display());
            }
            continue;
        }

        if to_stdout {
            let stdout = io::stdout();
            let res = if decompress {
                decompress_stream(src, stdout.lock())
            } else {
                compress_stream(src, stdout.lock(), level)
            };
            if let Err(e) = res {
                eprintln!("bzip2: {}: {e}", path.display());
                had_err = true;
            }
            continue;
        }

        let dst: PathBuf = if decompress {
            let s = path.to_string_lossy();
            if let Some(base) = s.strip_suffix(".bz2") {
                PathBuf::from(base)
            } else if let Some(base) = s.strip_suffix(".tbz2").or_else(|| s.strip_suffix(".tbz")) {
                PathBuf::from(format!("{base}.tar"))
            } else {
                eprintln!("bzip2: {}: unknown suffix -- ignored", path.display());
                had_err = true;
                continue;
            }
        } else {
            let mut p = path.as_os_str().to_os_string();
            p.push(".bz2");
            PathBuf::from(p)
        };

        if dst.exists() && !force {
            eprintln!("bzip2: {}: already exists (use -f to overwrite)", dst.display());
            had_err = true;
            continue;
        }

        let out_file = match File::create(&dst) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("bzip2: {}: {e}", dst.display());
                had_err = true;
                continue;
            }
        };

        let res = if decompress {
            decompress_stream(src, out_file)
        } else {
            compress_stream(src, out_file, level)
        };
        if let Err(e) = res {
            eprintln!("bzip2: {}: {e}", path.display());
            let _ = fs::remove_file(&dst);
            had_err = true;
            continue;
        }

        if !keep {
            let _ = fs::remove_file(path);
        }
        if verbose {
            eprintln!("{} -> {}", path.display(), dst.display());
        }
    }

    if had_err {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

pub fn run(args: &[OsString]) -> ExitCode {
    run_common(args, false, false)
}

pub fn run_bunzip2(args: &[OsString]) -> ExitCode {
    run_common(args, true, false)
}

pub fn run_bzcat(args: &[OsString]) -> ExitCode {
    run_common(args, true, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bzip2_roundtrip() {
        let data = b"hello robust bzip2!".repeat(40);
        let mut bz = Vec::new();
        compress_stream(&data[..], &mut bz, 6).unwrap();
        let mut out = Vec::new();
        decompress_stream(&bz[..], &mut out).unwrap();
        assert_eq!(out, data);
    }
}
