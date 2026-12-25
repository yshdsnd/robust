use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::path::Path;
use std::process::ExitCode;

use robust_core::{CmdResult, char_display_width, os_str_bytes};

const MAX_STOPS: usize = 100;

fn print_help() {
    println!("usage: expand [-t tablist] [file ...]");
    println!();
    println!("ROBUST extensions:");
    println!("  --unicode   Compute column width using East Asian Width (fullwidth = 2)");
    println!("  --help      Display this help message");
}

#[derive(Debug, PartialEq, Eq)]
enum ParseError {
    Usage,
    BadSpec,
    TooManyStops,
}

fn parse_stops(spec: &str) -> Result<Vec<usize>, ParseError> {
    let mut stops = Vec::new();
    let bytes = spec.as_bytes();
    let mut i = 0;

    loop {
        let mut val: usize = 0;
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            val = val
                .checked_mul(10)
                .and_then(|v| v.checked_add((bytes[i] - b'0') as usize))
                .ok_or(ParseError::BadSpec)?;
            i += 1;
        }
        if i == start || val == 0 {
            return Err(ParseError::BadSpec);
        }
        if let Some(&prev) = stops.last() {
            if val <= prev {
                return Err(ParseError::BadSpec);
            }
        }
        if stops.len() >= MAX_STOPS {
            return Err(ParseError::TooManyStops);
        }
        stops.push(val);
        if i >= bytes.len() {
            break;
        }
        if bytes[i] != b',' && bytes[i] != b' ' && bytes[i] != b'\t' {
            return Err(ParseError::BadSpec);
        }
        i += 1;
    }

    Ok(stops)
}

fn parse_args(args: &[OsString]) -> Result<(Vec<usize>, bool, bool, Vec<OsString>), ParseError> {
    let mut stops: Vec<usize> = Vec::new();
    let mut unicode = false;
    let mut i = 0;

    // Handle obsolete syntax: expand -4,8 ...
    while i < args.len() {
        let bytes = os_str_bytes(&args[i]);
        if bytes.len() >= 2 && bytes[0] == b'-' && bytes[1].is_ascii_digit() {
            let s = std::str::from_utf8(&bytes[1..]).map_err(|_| ParseError::BadSpec)?;
            stops = parse_stops(s)?;
            i += 1;
        } else {
            break;
        }
    }

    while i < args.len() {
        let bytes = os_str_bytes(&args[i]);
        if bytes.as_ref() == b"--" {
            i += 1;
            break;
        }
        if bytes.starts_with(b"--") {
            match bytes.as_ref() {
                b"--help" => return Ok((Vec::new(), false, true, Vec::new())),
                b"--unicode" => unicode = true,
                _ => return Err(ParseError::Usage),
            }
            i += 1;
            continue;
        }
        if bytes.len() > 1 && bytes[0] == b'-' {
            if bytes[1] == b't' {
                let spec = if bytes.len() > 2 {
                    std::str::from_utf8(&bytes[2..]).map_err(|_| ParseError::BadSpec)?
                } else {
                    i += 1;
                    if i >= args.len() {
                        return Err(ParseError::Usage);
                    }
                    args[i].to_str().ok_or(ParseError::BadSpec)?
                };
                stops = parse_stops(spec)?;
                i += 1;
            } else {
                eprintln!("expand: illegal option -- {}", bytes[1] as char);
                return Err(ParseError::Usage);
            }
        } else {
            break;
        }
    }

    Ok((stops, unicode, false, args[i..].to_vec()))
}

pub fn expand_stream<R: Read, W: Write>(
    reader: R,
    out: &mut W,
    stops: &[usize],
) -> io::Result<()> {
    expand_stream_ext(reader, out, stops, false)
}

pub fn expand_stream_ext<R: Read, W: Write>(
    reader: R,
    out: &mut W,
    stops: &[usize],
    unicode: bool,
) -> io::Result<()> {
    let mut br = BufReader::new(reader);
    let mut line = String::new();
    let mut col: usize = 0;
    let mut enc = [0u8; 4];

    loop {
        line.clear();
        let n = br.read_line(&mut line)?;
        if n == 0 {
            break;
        }
        for ch in line.chars() {
            match ch {
                '\t' => {
                    if stops.is_empty() {
                        loop {
                            out.write_all(b" ")?;
                            col += 1;
                            if (col & 7) == 0 {
                                break;
                            }
                        }
                    } else if stops.len() == 1 {
                        let tab = stops[0];
                        loop {
                            out.write_all(b" ")?;
                            col += 1;
                            if (col - 1) % tab == tab - 1 {
                                break;
                            }
                        }
                    } else if let Some(&next_stop) = stops.iter().find(|&&s| s > col) {
                        while col < next_stop {
                            out.write_all(b" ")?;
                            col += 1;
                        }
                    } else {
                        out.write_all(b" ")?;
                        col += 1;
                    }
                }
                '\x08' => {
                    col = col.saturating_sub(1);
                    out.write_all(b"\x08")?;
                }
                '\n' => {
                    out.write_all(b"\n")?;
                    col = 0;
                }
                _ => {
                    out.write_all(ch.encode_utf8(&mut enc).as_bytes())?;
                    if unicode {
                        col += char_display_width(ch);
                    } else if !ch.is_control() {
                        col += 1;
                    }
                }
            }
        }
    }

    out.flush()
}

pub fn run(args: &[OsString]) -> CmdResult {
    let (stops, unicode, help, files) = match parse_args(args) {
        Ok(parsed) => parsed,
        Err(ParseError::Usage) => {
            eprintln!("usage: expand [-t tablist] [file ...]");
            return ExitCode::FAILURE;
        }
        Err(ParseError::BadSpec) => {
            eprintln!("expand: bad tab stop spec");
            return ExitCode::FAILURE;
        }
        Err(ParseError::TooManyStops) => {
            eprintln!("expand: too many tab stops");
            return ExitCode::FAILURE;
        }
    };

    if help {
        print_help();
        return ExitCode::SUCCESS;
    }

    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());

    if files.is_empty() {
        if let Err(e) = robust_core::enter_sandbox() {
            eprintln!("expand: capsicum: {e}");
            return ExitCode::FAILURE;
        }
        let stdin = io::stdin();
        if let Err(e) = expand_stream_ext(stdin.lock(), &mut out, &stops, unicode) {
            eprintln!("expand: stdin: {e}");
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }

    let mut exit_code = ExitCode::SUCCESS;
    for arg in &files {
        let path = Path::new(arg);
        match File::open(path) {
            Ok(file) => {
                if let Err(e) = expand_stream_ext(file, &mut out, &stops, unicode) {
                    eprintln!("expand: {}: {e}", path.display());
                    exit_code = ExitCode::FAILURE;
                }
            }
            Err(e) => {
                eprintln!("expand: {}: {e}", path.display());
                exit_code = ExitCode::FAILURE;
            }
        }
    }

    exit_code
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval(stops: &[usize], input: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        expand_stream(input, &mut out, stops).unwrap();
        out
    }

    #[test]
    fn expands_default_single_and_multi_stops() {
        assert_eq!(eval(&[], b"a\tb\n"), b"a       b\n");
        assert_eq!(eval(&[4], b"a\tb\n"), b"a   b\n");
        assert_eq!(eval(&[3, 8], b"a\tb\tc\td\n"), b"a  b    c d\n");
    }
}
