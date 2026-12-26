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

fn print_help() {
    println!("usage: bzip2 [-123456789cdfhkqstVvz] [file ...]");
    println!();
    println!("  -h, --help        print this message");
    println!("  -d, --decompress  force decompression");
    println!("  -z, --compress    force compression");
    println!("  -k, --keep        keep (don't delete) input files");
    println!("  -f, --force       overwrite existing output files");
    println!("  -t, --test        test compressed file integrity");
    println!("  -c, --stdout      output to standard out");
    println!("  -q, --quiet       suppress noncritical error messages");
    println!("  -v, --verbose     be verbose");
    println!("  -V, --version     display version number");
    println!("  -s, --small       use less memory");
    println!("  -1 .. -9          set block size to 100k .. 900k (--fast / --best)");
}

fn usage() -> ExitCode {
    eprintln!("usage: bzip2 [-123456789cdfhkqstVvz] [file ...]");
    ExitCode::FAILURE
}

pub fn compress_stream<R: io::Read, W: Write>(mut r: R, w: W, level: u32) -> io::Result<()> {
    let mut enc = BzEncoder::new(w, Compression::new(level));
    io::copy(&mut r, &mut enc)?;
    enc.finish()?;
    Ok(())
}

pub fn decompress_stream<R: io::Read, W: Write>(r: R, mut w: W) -> io::Result<()> {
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
            if b.starts_with(b"--") {
                let s = arg.to_string_lossy();
                match s.as_ref() {
                    "--stdout" => to_stdout = true,
                    "--decompress" => decompress = true,
                    "--compress" => decompress = false,
                    "--force" => force = true,
                    "--keep" => keep = true,
                    "--test" => {
                        test_only = true;
                        decompress = true;
                    }
                    "--verbose" => verbose = true,
                    "--quiet" | "--small" => {}
                    "--fast" => level = 1,
                    "--best" => level = 9,
                    "--help" => {
                        print_help();
                        return ExitCode::SUCCESS;
                    }
                    "--version" => {
                        println!("bzip2 (ROBUST) {}", env!("CARGO_PKG_VERSION"));
                        return ExitCode::SUCCESS;
                    }
                    other => {
                        eprintln!("bzip2: unrecognized option '{other}'");
                        return usage();
                    }
                }
                continue;
            }
            if b.len() > 1 && b[0] == b'-' {
                for &ch in &b[1..] {
                    match ch {
                        b'c' => to_stdout = true,
                        b'd' => decompress = true,
                        b'z' => decompress = false,
                        b'f' => force = true,
                        b'h' => {
                            print_help();
                            return ExitCode::SUCCESS;
                        }
                        b'k' => keep = true,
                        b't' => {
                            test_only = true;
                            decompress = true;
                        }
                        b'v' => verbose = true,
                        b'V' => {
                            println!("bzip2 (ROBUST) {}", env!("CARGO_PKG_VERSION"));
                            return ExitCode::SUCCESS;
                        }
                        b'q' | b's' => {}
                        b'1'..=b'9' => level = (ch - b'0') as u32,
                        other => {
                            eprintln!("bzip2: illegal option -- {}", other as char);
                            return usage();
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
        if path.as_os_str() == "-" {
            let stdin = io::stdin();
            let stdout = io::stdout();
            let res = if test_only {
                decompress_stream(stdin.lock(), io::sink())
            } else if decompress {
                decompress_stream(stdin.lock(), stdout.lock())
            } else {
                compress_stream(stdin.lock(), stdout.lock(), level)
            };
            if let Err(e) = res {
                eprintln!("bzip2: (stdin): {e}");
                had_err = true;
            }
            continue;
        }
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
