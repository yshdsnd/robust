use std::ffi::OsString;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::process::ExitCode;

use robust_core::{CmdResult, char_display_width as unicode_width};

const TAB: u64 = 8;

fn print_help() {
    println!("usage: colrm [start [stop]]");
    println!();
    println!("ROBUST extensions:");
    println!("  --unicode   Compute column width using East Asian Width (fullwidth = 2)");
    println!("  --help      Display this help message");
}

#[derive(Debug, PartialEq, Eq)]
enum ParseError {
    Usage,
    IllegalColumn(String),
    IllegalRange,
}

fn parse_col(s: &str) -> Result<u64, ParseError> {
    match s.parse::<i64>() {
        Ok(v) if v > 0 => Ok(v as u64),
        _ => Err(ParseError::IllegalColumn(s.to_string())),
    }
}

fn parse_args(args: &[OsString]) -> Result<(u64, u64, bool, bool), ParseError> {
    let mut unicode = false;
    let mut i = 0;
    while i < args.len() {
        let s = args[i].to_str().ok_or(ParseError::Usage)?;
        if s == "--" {
            i += 1;
            break;
        }
        if s == "--help" {
            return Ok((0, 0, false, true));
        }
        if s == "--unicode" {
            unicode = true;
            i += 1;
            continue;
        }
        if s.starts_with('-') && s.len() > 1 {
            eprintln!("colrm: illegal option -- {}", s.chars().nth(1).unwrap_or('?'));
            return Err(ParseError::Usage);
        }
        break;
    }

    let rest = &args[i..];
    let (start, stop) = match rest.len() {
        0 => (0, 0),
        1 => {
            let s = rest[0].to_str().ok_or(ParseError::Usage)?;
            (parse_col(s)?, 0)
        }
        2 => {
            let s1 = rest[0].to_str().ok_or(ParseError::Usage)?;
            let s2 = rest[1].to_str().ok_or(ParseError::Usage)?;
            // FreeBSD colrm.c validates stop first, then start.
            let stop = parse_col(s2)?;
            let start = parse_col(s1)?;
            (start, stop)
        }
        _ => return Err(ParseError::Usage),
    };

    if stop != 0 && start > stop {
        return Err(ParseError::IllegalRange);
    }

    Ok((start, stop, unicode, false))
}

fn char_display_width(ch: char, unicode: bool) -> u64 {
    if unicode {
        unicode_width(ch) as u64
    } else if ch.is_control() {
        0
    } else {
        1
    }
}

pub fn colrm_stream<R: Read, W: Write>(
    reader: R,
    out: &mut W,
    start: u64,
    stop: u64,
) -> io::Result<()> {
    colrm_stream_ext(reader, out, start, stop, false)
}

pub fn colrm_stream_ext<R: Read, W: Write>(
    reader: R,
    out: &mut W,
    start: u64,
    stop: u64,
    unicode: bool,
) -> io::Result<()> {
    let mut br = BufReader::new(reader);
    let mut line = String::new();
    let mut column: u64 = 0;
    let mut enc = [0u8; 4];

    loop {
        line.clear();
        let n = br.read_line(&mut line)?;
        if n == 0 {
            break;
        }
        for ch in line.chars() {
            match ch {
                '\x08' => {
                    column = column.saturating_sub(1);
                }
                '\n' => {
                    column = 0;
                }
                '\t' => {
                    column = (column + TAB) & !(TAB - 1);
                }
                _ => {
                    column += char_display_width(ch, unicode);
                }
            }
            if start == 0 || column < start || (stop != 0 && column > stop) {
                out.write_all(ch.encode_utf8(&mut enc).as_bytes())?;
            }
        }
    }

    out.flush()
}

pub fn run(args: &[OsString]) -> CmdResult {
    if let Err(e) = robust_core::enter_sandbox() {
        eprintln!("colrm: capsicum: {e}");
        return ExitCode::FAILURE;
    }

    let (start, stop, unicode, help) = match parse_args(args) {
        Ok(range) => range,
        Err(ParseError::Usage) => {
            eprintln!("usage: colrm [start [stop]]");
            return ExitCode::FAILURE;
        }
        Err(ParseError::IllegalColumn(s)) => {
            eprintln!("colrm: illegal column -- {s}");
            return ExitCode::FAILURE;
        }
        Err(ParseError::IllegalRange) => {
            eprintln!("colrm: illegal start and stop columns");
            return ExitCode::FAILURE;
        }
    };

    if help {
        print_help();
        return ExitCode::SUCCESS;
    }

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());

    if let Err(e) = colrm_stream_ext(stdin.lock(), &mut out, start, stop, unicode) {
        eprintln!("colrm: {e}");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval(start: u64, stop: u64, input: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        colrm_stream(input, &mut out, start, stop).unwrap();
        out
    }

    #[test]
    fn removes_columns_correctly() {
        assert_eq!(eval(0, 0, b"123456\n"), b"123456\n");
        assert_eq!(eval(3, 0, b"123456\n"), b"12\n");
        assert_eq!(eval(2, 4, b"123456\n"), b"156\n");
        assert_eq!(eval(1, 1, b"abc\ndef\n"), b"bc\nef\n");
    }

    #[test]
    fn handles_tabs_and_backspaces() {
        // Tab advances column to 8; removing 2..7 leaves tab (column 8 > 7).
        assert_eq!(eval(2, 7, b"\tabc\n"), b"\tabc\n");
        // Removing 2..8 drops the tab (column 8 is in 2..=8).
        assert_eq!(eval(2, 8, b"\tabc\n"), b"abc\n");
    }

    #[test]
    fn rejects_invalid_args() {
        assert!(parse_args(&[OsString::from("0")]).is_err());
        assert!(parse_args(&[OsString::from("5"), OsString::from("2")]).is_err());
        assert!(parse_args(&[OsString::from("1"), OsString::from("2"), OsString::from("3")]).is_err());
    }
}
