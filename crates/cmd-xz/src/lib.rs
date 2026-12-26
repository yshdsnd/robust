use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, BufReader, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::process::ExitCode;

use robust_core::enter_sandbox;

fn print_help() {
    println!("Usage: xz [OPTION]... [FILE]...");
    println!("Compress or decompress FILEs in the .xz format.");
    println!();
    println!("  -z, --compress      force compression");
    println!("  -d, --decompress    force decompression");
    println!("  -t, --test          test compressed file integrity");
    println!("  -k, --keep          keep (don't delete) input files");
    println!("  -f, --force         force overwrite of output file");
    println!("  -c, --stdout        write to standard output and don't delete input files");
    println!("  -0 ... -9           compression preset; default is 6");
    println!("  -e, --extreme       try to improve compression ratio");
    println!("  -T, --threads=NUM   use at most NUM threads (accepted for compatibility)");
    println!("  -q, --quiet         suppress warnings");
    println!("  -v, --verbose       be verbose");
    println!("  -h, --help          display this short help and exit");
    println!("  -H, --long-help     display the help and exit");
    println!("  -V, --version       display the version number and exit");
    println!();
    println!("With no FILE, or when FILE is -, read standard input.");
}

fn usage() -> ExitCode {
    eprintln!("Try 'xz --help' for more information.");
    ExitCode::FAILURE
}

pub fn compress_stream<R: io::Read, W: Write>(r: R, mut w: W) -> Result<(), String> {
    let mut br = BufReader::new(r);
    lzma_rs::xz_compress(&mut br, &mut w).map_err(|e| e.to_string())
}

pub fn decompress_stream<R: io::Read, W: Write>(r: R, mut w: W) -> Result<(), String> {
    let mut br = BufReader::new(r);
    lzma_rs::xz_decompress(&mut br, &mut w).map_err(|e| e.to_string())
}

fn run_common(args: &[OsString], default_decompress: bool, default_stdout: bool) -> ExitCode {
    let mut decompress = default_decompress;
    let mut to_stdout = default_stdout;
    let mut force = false;
    let mut keep = false;
    let mut test_only = false;
    let mut verbose = false;
    let mut quiet = false;
    let mut files: Vec<PathBuf> = Vec::new();

    let mut i = 0;
    let mut parsing = true;
    while i < args.len() {
        let arg = &args[i];
        if parsing {
            let b = arg.as_bytes();
            if b == b"--" {
                parsing = false;
                i += 1;
                continue;
            }
            if b.starts_with(b"--") {
                let s = arg.to_string_lossy();
                match s.as_ref() {
                    "--compress" => decompress = false,
                    "--decompress" | "--uncompress" => decompress = true,
                    "--test" => {
                        test_only = true;
                        decompress = true;
                    }
                    "--keep" => keep = true,
                    "--force" => force = true,
                    "--stdout" | "--to-stdout" => to_stdout = true,
                    "--extreme" => {}
                    "--quiet" => quiet = true,
                    "--verbose" => verbose = true,
                    "--help" | "--long-help" => {
                        print_help();
                        return ExitCode::SUCCESS;
                    }
                    "--version" => {
                        println!("xz (ROBUST) {}", env!("CARGO_PKG_VERSION"));
                        return ExitCode::SUCCESS;
                    }
                    "--threads" => {
                        i += 1;
                        if i >= args.len() {
                            eprintln!("xz: option '--threads' requires an argument");
                            return usage();
                        }
                    }
                    other if other.starts_with("--threads=") => {}
                    other => {
                        eprintln!("xz: unrecognized option '{other}'");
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
                        b'q' => quiet = true,
                        b'h' | b'H' => {
                            print_help();
                            return ExitCode::SUCCESS;
                        }
                        b'V' => {
                            println!("xz (ROBUST) {}", env!("CARGO_PKG_VERSION"));
                            return ExitCode::SUCCESS;
                        }
                        b'T' => {
                            if j + 1 < b.len() {
                                break;
                            }
                            i += 1;
                            if i >= args.len() {
                                eprintln!("xz: option requires an argument -- T");
                                return usage();
                            }
                            break;
                        }
                        b'e' | b'0'..=b'9' => {}
                        other => {
                            eprintln!("xz: illegal option -- {}", other as char);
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
        files.push(PathBuf::from(arg));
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
                if !quiet {
                    eprintln!("xz: {e}");
                }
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
                compress_stream(stdin.lock(), stdout.lock())
            };
            if let Err(e) = res {
                if !quiet {
                    eprintln!("xz: (stdin): {e}");
                }
                had_err = true;
            }
            continue;
        }
        let src = match File::open(path) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("xz: {}: {e}", path.display());
                had_err = true;
                continue;
            }
        };

        if test_only {
            if let Err(e) = decompress_stream(src, io::sink()) {
                eprintln!("xz: {}: {e}", path.display());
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
                compress_stream(src, stdout.lock())
            };
            if let Err(e) = res {
                eprintln!("xz: {}: {e}", path.display());
                had_err = true;
            }
            continue;
        }

        let dst: PathBuf = if decompress {
            let s = path.to_string_lossy();
            if let Some(base) = s.strip_suffix(".xz") {
                PathBuf::from(base)
            } else if let Some(base) = s.strip_suffix(".txz") {
                PathBuf::from(format!("{base}.tar"))
            } else {
                eprintln!("xz: {}: unknown suffix -- ignored", path.display());
                had_err = true;
                continue;
            }
        } else {
            let mut p = path.as_os_str().to_os_string();
            p.push(".xz");
            PathBuf::from(p)
        };

        if dst.exists() && !force {
            eprintln!("xz: {}: already exists (use -f to overwrite)", dst.display());
            had_err = true;
            continue;
        }

        let out_file = match File::create(&dst) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("xz: {}: {e}", dst.display());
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
            eprintln!("xz: {}: {e}", path.display());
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

pub fn run_unxz(args: &[OsString]) -> ExitCode {
    run_common(args, true, false)
}

pub fn run_xzcat(args: &[OsString]) -> ExitCode {
    run_common(args, true, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xz_roundtrip() {
        let data = b"hello robust xz!".repeat(40);
        let mut xz = Vec::new();
        compress_stream(&data[..], &mut xz).unwrap();
        let mut out = Vec::new();
        decompress_stream(&xz[..], &mut out).unwrap();
        assert_eq!(out, data);
    }
}
