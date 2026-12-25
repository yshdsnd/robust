use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::path::Path;
use std::process::ExitCode;

use robust_core::{CmdResult, os_str_bytes, stdout_is_tty};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum ColorMode {
    #[default]
    Never,
    Auto,
    Always,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Options {
    lines: Option<u64>,
    bytes: Option<u64>,
    quiet: bool,
    verbose: bool,
    color: ColorMode,
    help: bool,
    files: Vec<OsString>,
}

fn print_help() {
    println!("usage: head [-n lines | -c bytes] [file ...]");
    println!();
    println!("ROBUST extensions:");
    println!("  --color[=WHEN]   Colorize file headers (==> file <==): auto, always, never");
    println!("  --help           Display this help message");
}

#[derive(Debug, PartialEq, Eq)]
enum ParseError {
    Usage,
    IllegalLineCount(String),
    IllegalByteCount(String),
    CombinedCounts,
}

/// FreeBSD `expand_number(3)`-compatible positive integer parser (k/m/g/t/p/e, optional trailing b).
fn expand_positive_number(s: &str) -> Option<u64> {
    let s = s.trim();
    if s.is_empty() || s.starts_with('-') {
        return None;
    }
    let s = s.strip_prefix('+').unwrap_or(s);
    if s.is_empty() {
        return None;
    }
    let bytes = s.as_bytes();
    let num_end = bytes
        .iter()
        .position(|b| !b.is_ascii_digit())
        .unwrap_or(bytes.len());
    if num_end == 0 {
        return None;
    }
    let base: u64 = s[..num_end].parse().ok()?;
    let suffix = s[num_end..].to_ascii_lowercase();
    let mult: u64 = match suffix.as_str() {
        "" | "b" => 1,
        "k" | "kb" => 1u64 << 10,
        "m" | "mb" => 1u64 << 20,
        "g" | "gb" => 1u64 << 30,
        "t" | "tb" => 1u64 << 40,
        "p" | "pb" => 1u64 << 50,
        "e" | "eb" => 1u64 << 60,
        _ => return None,
    };
    let val = base.checked_mul(mult)?;
    if val == 0 { None } else { Some(val) }
}

fn parse_args(args: &[OsString]) -> Result<Options, ParseError> {
    // Handle obsolete `head -<num>` prefix arguments (e.g., `head -5`).
    let mut normalized: Vec<OsString> = Vec::with_capacity(args.len());
    let mut obsolete_phase = true;
    for arg in args {
        if obsolete_phase {
            let b = os_str_bytes(arg);
            if b.len() >= 2 && b[0] == b'-' && b[1].is_ascii_digit() {
                let mut rewritten = String::from("-n");
                rewritten.push_str(&arg.to_string_lossy()[1..]);
                normalized.push(OsString::from(rewritten));
                continue;
            }
            obsolete_phase = false;
        }
        normalized.push(arg.clone());
    }

    let mut opts = Options::default();
    let mut i = 0;
    while i < normalized.len() {
        let bytes = os_str_bytes(&normalized[i]);
        if bytes.as_ref() == b"--" {
            i += 1;
            break;
        }
        if bytes.starts_with(b"--") {
            let s = normalized[i].to_str().ok_or(ParseError::Usage)?;
            if s == "--help" {
                opts.help = true;
                return Ok(opts);
            } else if s == "--color" || s == "--color=auto" {
                opts.color = ColorMode::Auto;
            } else if s == "--color=always" {
                opts.color = ColorMode::Always;
            } else if s == "--color=never" {
                opts.color = ColorMode::Never;
            } else if s == "--quiet" || s == "--silent" {
                opts.quiet = true;
                opts.verbose = false;
            } else if s == "--verbose" {
                opts.quiet = false;
                opts.verbose = true;
            } else if let Some(val) = s.strip_prefix("--lines=") {
                opts.lines = Some(
                    expand_positive_number(val)
                        .ok_or_else(|| ParseError::IllegalLineCount(val.to_string()))?,
                );
            } else if s == "--lines" {
                i += 1;
                if i >= normalized.len() {
                    return Err(ParseError::Usage);
                }
                let val = normalized[i].to_str().ok_or(ParseError::Usage)?;
                opts.lines = Some(
                    expand_positive_number(val)
                        .ok_or_else(|| ParseError::IllegalLineCount(val.to_string()))?,
                );
            } else if let Some(val) = s.strip_prefix("--bytes=") {
                opts.bytes = Some(
                    expand_positive_number(val)
                        .ok_or_else(|| ParseError::IllegalByteCount(val.to_string()))?,
                );
            } else if s == "--bytes" {
                i += 1;
                if i >= normalized.len() {
                    return Err(ParseError::Usage);
                }
                let val = normalized[i].to_str().ok_or(ParseError::Usage)?;
                opts.bytes = Some(
                    expand_positive_number(val)
                        .ok_or_else(|| ParseError::IllegalByteCount(val.to_string()))?,
                );
            } else {
                return Err(ParseError::Usage);
            }
            i += 1;
            continue;
        }

        if bytes.len() > 1 && bytes[0] == b'-' {
            let mut j = 1;
            while j < bytes.len() {
                match bytes[j] {
                    b'q' => {
                        opts.quiet = true;
                        opts.verbose = false;
                        j += 1;
                    }
                    b'v' => {
                        opts.quiet = false;
                        opts.verbose = true;
                        j += 1;
                    }
                    b'n' | b'c' => {
                        let is_lines = bytes[j] == b'n';
                        let val_str = if j + 1 < bytes.len() {
                            std::str::from_utf8(&bytes[j + 1..])
                                .map_err(|_| ParseError::Usage)?
                                .to_string()
                        } else {
                            i += 1;
                            if i >= normalized.len() {
                                return Err(ParseError::Usage);
                            }
                            normalized[i]
                                .to_str()
                                .ok_or(ParseError::Usage)?
                                .to_string()
                        };
                        if is_lines {
                            opts.lines = Some(
                                expand_positive_number(&val_str)
                                    .ok_or(ParseError::IllegalLineCount(val_str))?,
                            );
                        } else {
                            opts.bytes = Some(
                                expand_positive_number(&val_str)
                                    .ok_or(ParseError::IllegalByteCount(val_str))?,
                            );
                        }
                        break;
                    }
                    other => {
                        eprintln!("head: illegal option -- {}", other as char);
                        return Err(ParseError::Usage)
                    }
                }
            }
            i += 1;
        } else {
            break;
        }
    }

    if opts.lines.is_some() && opts.bytes.is_some() {
        return Err(ParseError::CombinedCounts);
    }

    opts.files = normalized[i..].to_vec();
    Ok(opts)
}

pub fn head_lines<R: Read, W: Write>(reader: R, out: &mut W, count: u64) -> io::Result<()> {
    let mut br = BufReader::new(reader);
    let mut line = Vec::new();
    for _ in 0..count {
        line.clear();
        let n = br.read_until(b'\n', &mut line)?;
        if n == 0 {
            break;
        }
        out.write_all(&line)?;
    }
    out.flush()
}

pub fn head_bytes<R: Read, W: Write>(mut reader: R, out: &mut W, mut count: u64) -> io::Result<()> {
    let mut buf = [0u8; 4096];
    while count > 0 {
        let to_read = (count as usize).min(buf.len());
        let n = reader.read(&mut buf[..to_read])?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
        count -= n as u64;
    }
    out.flush()
}

pub fn run(args: &[OsString]) -> CmdResult {
    let opts = match parse_args(args) {
        Ok(o) => o,
        Err(ParseError::Usage) => {
            eprintln!("usage: head [-n lines | -c bytes] [file ...]");
            return ExitCode::FAILURE;
        }
        Err(ParseError::IllegalLineCount(s)) => {
            eprintln!("head: illegal line count -- {s}");
            return ExitCode::FAILURE;
        }
        Err(ParseError::IllegalByteCount(s)) => {
            eprintln!("head: illegal byte count -- {s}");
            return ExitCode::FAILURE;
        }
        Err(ParseError::CombinedCounts) => {
            eprintln!("head: can't combine line and byte counts");
            return ExitCode::FAILURE;
        }
    };

    if opts.help {
        print_help();
        return ExitCode::SUCCESS;
    }

    let line_count = opts.lines.unwrap_or(10);
    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());

    if opts.files.is_empty() {
        if let Err(e) = robust_core::enter_sandbox() {
            eprintln!("head: capsicum: {e}");
            return ExitCode::FAILURE;
        }
        let stdin = io::stdin();
        let res = match opts.bytes {
            Some(bc) => head_bytes(stdin.lock(), &mut out, bc),
            None => head_lines(stdin.lock(), &mut out, line_count),
        };
        if let Err(e) = res {
            eprintln!("head: stdout: {e}");
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }

    let show_header = opts.verbose || (!opts.quiet && opts.files.len() > 1);
    let use_color = match opts.color {
        ColorMode::Always => true,
        ColorMode::Auto => stdout_is_tty(),
        ColorMode::Never => false,
    };
    let mut first = true;
    let mut exit_code = ExitCode::SUCCESS;

    for arg in &opts.files {
        let path = Path::new(arg);
        let file = match File::open(path) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("head: {}: {e}", path.display());
                exit_code = ExitCode::FAILURE;
                continue;
            }
        };

        if show_header {
            let prefix = if first { "" } else { "\n" };
            let res = if use_color {
                write!(out, "{prefix}\x1b[1;36m==> ")
                    .and_then(|()| out.write_all(&os_str_bytes(arg)))
                    .and_then(|()| out.write_all(b" <==\x1b[0m\n"))
            } else {
                write!(out, "{prefix}==> ")
                    .and_then(|()| out.write_all(&os_str_bytes(arg)))
                    .and_then(|()| out.write_all(b" <==\n"))
            };
            if let Err(e) = res {
                eprintln!("head: stdout: {e}");
                return ExitCode::FAILURE;
            }
            first = false;
        }

        let res = match opts.bytes {
            Some(bc) => head_bytes(file, &mut out, bc),
            None => head_lines(file, &mut out, line_count),
        };
        if let Err(e) = res {
            eprintln!("head: stdout: {e}");
            return ExitCode::FAILURE;
        }
    }

    exit_code
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn obsolete_and_expand_number() {
        let args: Vec<OsString> = ["-5", "a.txt"].iter().map(OsString::from).collect();
        let opts = parse_args(&args).unwrap();
        assert_eq!(opts.lines, Some(5));
        assert_eq!(opts.files, vec![OsString::from("a.txt")]);

        assert_eq!(expand_positive_number("2k"), Some(2048));
        assert_eq!(expand_positive_number("1M"), Some(1024 * 1024));
        assert_eq!(expand_positive_number("0"), None);
        assert_eq!(expand_positive_number("-1"), None);
    }

    #[test]
    fn head_lines_and_bytes() {
        let mut out = Vec::new();
        head_lines(&b"a\nb\nc\nd\n"[..], &mut out, 2).unwrap();
        assert_eq!(out, b"a\nb\n");

        out.clear();
        head_bytes(&b"abcdef"[..], &mut out, 3).unwrap();
        assert_eq!(out, b"abc");
    }
}
