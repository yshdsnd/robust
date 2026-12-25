use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::path::Path;
use std::process::ExitCode;

use robust_core::{CmdResult, os_str_bytes};

struct Options {
    grapheme: bool,
    help: bool,
    files: Vec<OsString>,
}

fn print_help() {
    println!("usage: rev [file ...]");
    println!();
    println!("ROBUST extensions:");
    println!("  --grapheme   Reverse by grapheme clusters (preserves combining marks & ZWJ emoji)");
    println!("  --help       Display this help message");
}

fn parse_args(args: &[OsString]) -> Result<Options, ()> {
    let mut grapheme = false;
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
                    return Ok(Options {
                        grapheme: false,
                        help: true,
                        files: Vec::new(),
                    });
                }
                b"--grapheme" => grapheme = true,
                _ => return Err(()),
            }
            i += 1;
            continue;
        }
        if bytes.len() > 1 && bytes[0] == b'-' {
            eprintln!("rev: illegal option -- {}", bytes[1] as char);
            return Err(());
        }
        break;
    }
    Ok(Options {
        grapheme,
        help: false,
        files: args[i..].to_vec(),
    })
}

fn is_combining_or_extend(c: char) -> bool {
    let u = c as u32;
    matches!(
        u,
        0x0300..=0x036F
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x20D0..=0x20FF
            | 0x3099..=0x309A
            | 0xFE00..=0xFE0F
            | 0xFE20..=0xFE2F
            | 0x1F3FB..=0x1F3FF
            | 0xE0100..=0xE01EF
    )
}

fn reverse_graphemes(s: &str) -> String {
    let mut clusters: Vec<String> = Vec::new();
    let mut join_next = false;

    for ch in s.chars() {
        if ch == '\u{200D}' {
            // ZWJ joins previous and next character into one cluster
            if let Some(last) = clusters.last_mut() {
                last.push(ch);
                join_next = true;
            } else {
                clusters.push(ch.to_string());
            }
        } else if join_next {
            if let Some(last) = clusters.last_mut() {
                last.push(ch);
            } else {
                clusters.push(ch.to_string());
            }
            join_next = false;
        } else if is_combining_or_extend(ch) {
            if let Some(last) = clusters.last_mut() {
                last.push(ch);
            } else {
                clusters.push(ch.to_string());
            }
        } else {
            clusters.push(ch.to_string());
        }
    }

    let mut out = String::with_capacity(s.len());
    for cluster in clusters.into_iter().rev() {
        out.push_str(&cluster);
    }
    out
}

pub fn rev_stream<R: Read, W: Write>(reader: R, out: &mut W) -> io::Result<()> {
    rev_stream_ext(reader, out, false)
}

pub fn rev_stream_ext<R: Read, W: Write>(
    reader: R,
    out: &mut W,
    grapheme: bool,
) -> io::Result<()> {
    let mut br = BufReader::new(reader);
    let mut line = Vec::new();
    let mut rev_buf = String::new();

    loop {
        line.clear();
        let n = br.read_until(b'\n', &mut line)?;
        if n == 0 {
            break;
        }
        if line.last() == Some(&b'\n') {
            line.pop();
        }
        match std::str::from_utf8(&line) {
            Ok(s) => {
                if grapheme {
                    let reversed = reverse_graphemes(s);
                    out.write_all(reversed.as_bytes())?;
                } else {
                    rev_buf.clear();
                    rev_buf.extend(s.chars().rev());
                    out.write_all(rev_buf.as_bytes())?;
                }
            }
            Err(_) => {
                line.reverse();
                out.write_all(&line)?;
            }
        }
        out.write_all(b"\n")?;
    }

    out.flush()
}

pub fn run(args: &[OsString]) -> CmdResult {
    let opts = match parse_args(args) {
        Ok(o) => o,
        Err(()) => {
            eprintln!("usage: rev [file ...]");
            return ExitCode::FAILURE;
        }
    };

    if opts.help {
        print_help();
        return ExitCode::SUCCESS;
    }

    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());

    if opts.files.is_empty() {
        let stdin = io::stdin();
        if let Err(e) = rev_stream_ext(stdin.lock(), &mut out, opts.grapheme) {
            eprintln!("rev: stdin: {e}");
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }

    let mut exit_code = ExitCode::SUCCESS;
    for arg in &opts.files {
        let path = Path::new(arg);
        match File::open(path) {
            Ok(file) => {
                if let Err(e) = rev_stream_ext(file, &mut out, opts.grapheme) {
                    eprintln!("rev: {}: {e}", path.display());
                    exit_code = ExitCode::FAILURE;
                }
            }
            Err(e) => {
                eprintln!("rev: {}: {e}", path.display());
                exit_code = ExitCode::FAILURE;
            }
        }
    }

    exit_code
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reverses_ascii_and_utf8_lines() {
        let mut out = Vec::new();
        rev_stream(&b"hello\n\xe3\x81\x82\xe3\x81\x84\xe3\x81\x86\nno_nl"[..], &mut out).unwrap();
        assert_eq!(out, "olleh\nういあ\nln_on\n".as_bytes());
    }
}
