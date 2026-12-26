use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::process::ExitCode;

use robust_core::enter_sandbox;
use ruzstd::decoding::StreamingDecoder;
use ruzstd::encoding::{CompressionLevel, compress};

fn print_help() {
    println!("Usage: zstd [OPTIONS] [FILE]...");
    println!();
    println!("  -z, --compress    compression (default)");
    println!("  -d, --decompress  decompression");
    println!("  -t, --test        test compressed file integrity");
    println!("  -o FILE           result stored into FILE");
    println!("  -f, --force       overwrite output without prompting");
    println!("  -c, --stdout      force write to standard output");
    println!("  -k, --keep        preserve source file(s) (default)");
    println!("      --rm          remove source file(s) after successful de/compression");
    println!("  -T, --threads=NUM spawn NUM threads (accepted for compatibility)");
    println!("  -q, --quiet       suppress warnings");
    println!("  -v, --verbose     be verbose");
    println!("  -h, --help        display help and exit");
    println!("  -V, --version     display version number and exit");
}

fn usage() -> ExitCode {
    eprintln!("usage: zstd [-cdfhkqtVvz] [-o file] [--rm] [file ...]");
    ExitCode::FAILURE
}

pub fn compress_stream<R: io::Read, W: Write>(r: R, w: W) -> Result<(), String> {
    compress(r, w, CompressionLevel::Fastest);
    Ok(())
}

pub fn decompress_stream<R: io::Read, W: Write>(r: R, mut w: W) -> Result<(), String> {
    let mut dec = StreamingDecoder::new(r).map_err(|e| e.to_string())?;
    io::copy(&mut dec, &mut w).map_err(|e| e.to_string())?;
    Ok(())
}

fn run_common(args: &[OsString], default_decompress: bool, default_stdout: bool) -> ExitCode {
    let mut decompress = default_decompress;
    let mut to_stdout = default_stdout;
    let mut force = false;
    let mut keep = true; // zstd keeps source file by default unless --rm
    let mut test_only = false;
    let mut verbose = false;
    let mut out_override: Option<PathBuf> = None;
    let mut files: Vec<PathBuf> = Vec::new();

    let mut i = 0;
    let mut parsing = true;
    while i < args.len() {
        if parsing {
            let b = args[i].as_bytes();
            if b == b"--" {
                parsing = false;
                i += 1;
                continue;
            }
            if b.starts_with(b"--") {
                let s = args[i].to_string_lossy();
                match s.as_ref() {
                    "--rm" => keep = false,
                    "--keep" => keep = true,
                    "--compress" => decompress = false,
                    "--decompress" | "--uncompress" => decompress = true,
                    "--test" => {
                        test_only = true;
                        decompress = true;
                    }
                    "--force" => force = true,
                    "--stdout" => to_stdout = true,
                    "--verbose" => verbose = true,
                    "--quiet" | "--fast" => {}
                    "--help" => {
                        print_help();
                        return ExitCode::SUCCESS;
                    }
                    "--version" => {
                        println!("zstd (ROBUST) {}", env!("CARGO_PKG_VERSION"));
                        return ExitCode::SUCCESS;
                    }
                    "--threads" => {
                        i += 1;
                        if i >= args.len() {
                            return usage();
                        }
                    }
                    other if other.starts_with("--threads=") || other.starts_with("--fast=") => {}
                    other => {
                        eprintln!("zstd: unrecognized option '{other}'");
                        return usage();
                    }
                }
                i += 1;
                continue;
            }
            if b.len() > 1 && b[0] == b'-' {
                let mut j = 1;
                while j < b.len() {
                    match b[j] {
                        b'c' => to_stdout = true,
                        b'd' => decompress = true,
                        b'z' => decompress = false,
                        b'f' => force = true,
                        b'k' => keep = true,
                        b't' => {
                            test_only = true;
                            decompress = true;
                        }
                        b'v' => verbose = true,
                        b'h' | b'H' => {
                            print_help();
                            return ExitCode::SUCCESS;
                        }
                        b'V' => {
                            println!("zstd (ROBUST) {}", env!("CARGO_PKG_VERSION"));
                            return ExitCode::SUCCESS;
                        }
                        b'T' => {
                            if j + 1 < b.len() {
                                break;
                            }
                            i += 1;
                            if i >= args.len() {
                                return usage();
                            }
                            break;
                        }
                        b'q' | b'0'..=b'9' => {}
                        b'o' => {
                            let val = if j + 1 < b.len() {
                                String::from_utf8_lossy(&b[j + 1..]).into_owned()
                            } else if i + 1 < args.len() {
                                i += 1;
                                args[i].to_string_lossy().into_owned()
                            } else {
                                return usage();
                            };
                            out_override = Some(PathBuf::from(val));
                            break;
                        }
                        other => {
                            eprintln!("zstd: illegal option -- {}", other as char);
                            return usage();
                        }
                    }
                    j += 1;
                }
                i += 1;
                continue;
            }
            parsing = false;
        }
        files.push(PathBuf::from(&args[i]));
        i += 1;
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
            compress_stream(stdin.lock(), stdout.lock())
        };
        return match res {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("zstd: {e}");
                ExitCode::FAILURE
            }
        };
    }

    let mut had_err = false;
    for path in &files {
        let src = match File::open(path) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("zstd: {}: {e}", path.display());
                had_err = true;
                continue;
            }
        };

        if test_only {
            if let Err(e) = decompress_stream(src, io::sink()) {
                eprintln!("zstd: {}: {e}", path.display());
                had_err = true;
            } else if verbose {
                eprintln!("{}: ok", path.display());
            }
            continue;
        }

        if to_stdout && out_override.is_none() {
            let stdout = io::stdout();
            let res = if decompress {
                decompress_stream(src, stdout.lock())
            } else {
                compress_stream(src, stdout.lock())
            };
            if let Err(e) = res {
                eprintln!("zstd: {}: {e}", path.display());
                had_err = true;
            }
            continue;
        }

        let dst: PathBuf = if let Some(ref o) = out_override {
            o.clone()
        } else if decompress {
            let s = path.to_string_lossy();
            if let Some(base) = s.strip_suffix(".zst").or_else(|| s.strip_suffix(".zstd")) {
                PathBuf::from(base)
            } else if let Some(base) = s.strip_suffix(".tzst") {
                PathBuf::from(format!("{base}.tar"))
            } else {
                eprintln!("zstd: {}: unknown suffix -- ignored", path.display());
                had_err = true;
                continue;
            }
        } else {
            let mut p = path.as_os_str().to_os_string();
            p.push(".zst");
            PathBuf::from(p)
        };

        if dst.exists() && !force {
            eprintln!("zstd: {}: already exists (use -f to overwrite)", dst.display());
            had_err = true;
            continue;
        }

        let out_file = match File::create(&dst) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("zstd: {}: {e}", dst.display());
                had_err = true;
                continue;
            }
        };

        let res = if decompress {
            decompress_stream(src, out_file)
        } else {
            compress_stream(src, out_file)
        };
        if let Err(e) = res {
            eprintln!("zstd: {}: {e}", path.display());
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

pub fn run_unzstd(args: &[OsString]) -> ExitCode {
    run_common(args, true, false)
}

pub fn run_zstdcat(args: &[OsString]) -> ExitCode {
    run_common(args, true, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zstd_roundtrip() {
        let data = b"hello robust zstd!".repeat(40);
        let mut zst = Vec::new();
        compress_stream(&data[..], &mut zst).unwrap();
        let mut out = Vec::new();
        decompress_stream(&zst[..], &mut out).unwrap();
        assert_eq!(out, data);
    }
}
