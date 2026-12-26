use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::process::ExitCode;

use flate2::Compression;
use flate2::read::MultiGzDecoder;
use flate2::write::GzEncoder;
use robust_core::enter_sandbox;

fn print_help() {
    println!("usage: gzip [-123456789cdfhknNqtVv] [file ...]");
    println!();
    println!("  -c, --stdout      write on standard output, keep original files unchanged");
    println!("  -d, --decompress  decompress");
    println!("  -f, --force       force overwrite of output file");
    println!("  -h, --help        give this help");
    println!("  -k, --keep        keep (don't delete) input files");
    println!("  -n, --no-name     do not save or restore the original name and timestamp");
    println!("  -N, --name        save or restore the original name and timestamp");
    println!("  -q, --quiet       suppress all warnings");
    println!("  -t, --test        test compressed file integrity");
    println!("  -v, --verbose     verbose mode");
    println!("  -V, --version     display version number");
    println!("  -1, --fast        compress faster");
    println!("  -9, --best        compress better");
}

fn usage() -> ExitCode {
    eprintln!("usage: gzip [-123456789cdfhknNqtVv] [file ...]");
    ExitCode::FAILURE
}

pub fn compress_stream<R: io::Read, W: Write>(mut r: R, w: W, level: u32) -> io::Result<()> {
    let mut enc = GzEncoder::new(w, Compression::new(level));
    io::copy(&mut r, &mut enc)?;
    enc.finish()?;
    Ok(())
}

pub fn decompress_stream<R: io::Read, W: Write>(r: R, mut w: W) -> io::Result<()> {
    let mut dec = MultiGzDecoder::new(r);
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
    let mut level: u32 = 6;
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
                    "--stdout" | "--to-stdout" => to_stdout = true,
                    "--decompress" | "--uncompress" => decompress = true,
                    "--force" => force = true,
                    "--keep" => keep = true,
                    "--test" => {
                        test_only = true;
                        decompress = true;
                    }
                    "--verbose" => verbose = true,
                    "--quiet" | "--no-name" | "--name" => {}
                    "--fast" => level = 1,
                    "--best" => level = 9,
                    "--help" => {
                        print_help();
                        return ExitCode::SUCCESS;
                    }
                    "--version" => {
                        println!("gzip (ROBUST) {}", env!("CARGO_PKG_VERSION"));
                        return ExitCode::SUCCESS;
                    }
                    other => {
                        eprintln!("gzip: unrecognized option '{other}'");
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
                            println!("gzip (ROBUST) {}", env!("CARGO_PKG_VERSION"));
                            return ExitCode::SUCCESS;
                        }
                        b'q' | b'n' | b'N' => {}
                        b'1'..=b'9' => level = (ch - b'0') as u32,
                        other => {
                            eprintln!("gzip: illegal option -- {}", other as char);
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
                eprintln!("gzip: {e}");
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
                eprintln!("gzip: stdin: {e}");
                had_err = true;
            }
            continue;
        }

        let src = match File::open(path) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("gzip: {}: {e}", path.display());
                had_err = true;
                continue;
            }
        };

        if test_only {
            if let Err(e) = decompress_stream(src, io::sink()) {
                eprintln!("gzip: {}: {e}", path.display());
                had_err = true;
            } else if verbose {
                eprintln!("{}: OK", path.display());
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
                eprintln!("gzip: {}: {e}", path.display());
                had_err = true;
            }
            continue;
        }

        let dst: PathBuf = if decompress {
            let s = path.to_string_lossy();
            if let Some(base) = s
                .strip_suffix(".gz")
                .or_else(|| s.strip_suffix(".tgz").map(|p| p))
            {
                if s.ends_with(".tgz") {
                    PathBuf::from(format!("{base}.tar"))
                } else {
                    PathBuf::from(base)
                }
            } else {
                eprintln!("gzip: {}: unknown suffix -- ignored", path.display());
                had_err = true;
                continue;
            }
        } else {
            let mut p = path.as_os_str().to_os_string();
            p.push(".gz");
            PathBuf::from(p)
        };

        if dst.exists() && !force {
            eprintln!("gzip: {}: already exists (use -f to overwrite)", dst.display());
            had_err = true;
            continue;
        }

        let out_file = match File::create(&dst) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("gzip: {}: {e}", dst.display());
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
            eprintln!("gzip: {}: {e}", path.display());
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

pub fn run_gunzip(args: &[OsString]) -> ExitCode {
    run_common(args, true, false)
}

pub fn run_zcat(args: &[OsString]) -> ExitCode {
    run_common(args, true, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gzip_roundtrip() {
        let data = b"hello robust gzip!".repeat(40);
        let mut gz = Vec::new();
        compress_stream(&data[..], &mut gz, 6).unwrap();
        let mut out = Vec::new();
        decompress_stream(&gz[..], &mut out).unwrap();
        assert_eq!(out, data);
    }
}
