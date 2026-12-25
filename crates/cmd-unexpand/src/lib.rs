use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::path::Path;
use std::process::ExitCode;

use robust_core::{CmdResult, char_display_width, os_str_bytes};

const MAX_STOPS: usize = 100;

fn print_help() {
    println!("usage: unexpand [-a | -t tablist] [file ...]");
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

fn parse_args(args: &[OsString]) -> Result<(bool, Vec<usize>, bool, bool, Vec<OsString>), ParseError> {
    let mut all = false;
    let mut unicode = false;
    let mut stops = vec![8usize];
    let mut i = 0;

    while i < args.len() {
        let bytes = os_str_bytes(&args[i]);
        if bytes.as_ref() == b"--" {
            i += 1;
            break;
        }
        if bytes.starts_with(b"--") {
            match bytes.as_ref() {
                b"--help" => return Ok((false, stops, false, true, Vec::new())),
                b"--unicode" => unicode = true,
                _ => return Err(ParseError::Usage),
            }
            i += 1;
            continue;
        }
        if bytes.len() > 1 && bytes[0] == b'-' {
            let mut j = 1;
            while j < bytes.len() {
                match bytes[j] {
                    b'a' => {
                        all = true;
                        j += 1;
                    }
                    b't' => {
                        let spec = if j + 1 < bytes.len() {
                            std::str::from_utf8(&bytes[j + 1..]).map_err(|_| ParseError::BadSpec)?
                        } else {
                            i += 1;
                            if i >= args.len() {
                                return Err(ParseError::Usage);
                            }
                            args[i].to_str().ok_or(ParseError::BadSpec)?
                        };
                        stops = parse_stops(spec)?;
                        all = true;
                        break;
                    }
                    other => {
                        eprintln!("unexpand: illegal option -- {}", other as char);
                        return Err(ParseError::Usage)
                    }
                }
            }
            i += 1;
        } else {
            break;
        }
    }

    Ok((all, stops, unicode, false, args[i..].to_vec()))
}

pub fn tabify_stream<R: Read, W: Write>(
    reader: R,
    out: &mut W,
    all: bool,
    stops: &[usize],
) -> io::Result<()> {
    tabify_stream_ext(reader, out, all, stops, false)
}

pub fn tabify_stream_ext<R: Read, W: Write>(
    reader: R,
    out: &mut W,
    all: bool,
    stops: &[usize],
    unicode: bool,
) -> io::Result<()> {
    let mut br = BufReader::new(reader);
    let mut line = String::new();
    let mut enc = [0u8; 4];
    let limit = if stops.len() == 1 {
        usize::MAX
    } else {
        stops[stops.len() - 1] - 1
    };

    loop {
        line.clear();
        let n = br.read_line(&mut line)?;
        if n == 0 {
            break;
        }
        let mut chars = line.chars();
        let mut doneline = false;
        let mut ocol: usize = 0;
        let mut dcol: usize = 0;

        while let Some(ch) = chars.next() {
            if ch == ' ' && !doneline {
                dcol += 1;
                if dcol >= limit {
                    doneline = true;
                }
                continue;
            } else if ch == '\t' {
                if stops.len() == 1 {
                    dcol = (1 + dcol / stops[0]) * stops[0];
                    continue;
                } else {
                    let mut idx = 0;
                    while idx < stops.len() && stops[idx] - 1 < dcol {
                        idx += 1;
                    }
                    if idx + 1 < stops.len() && stops[idx] - 1 < limit {
                        dcol = stops[idx];
                        continue;
                    }
                    doneline = true;
                }
            }

            // Output maximal number of tabs.
            if stops.len() == 1 {
                let tab = stops[0];
                while (ocol + tab) / tab <= dcol / tab {
                    if dcol - ocol < 2 {
                        break;
                    }
                    out.write_all(b"\t")?;
                    ocol = (1 + ocol / tab) * tab;
                }
            } else {
                let mut idx = 0;
                while idx < stops.len() && stops[idx] - 1 < ocol {
                    idx += 1;
                }
                while ocol < dcol && idx < stops.len() && ocol < limit {
                    out.write_all(b"\t")?;
                    ocol = stops[idx];
                    idx += 1;
                }
            }

            // Then spaces.
            while ocol < dcol && ocol < limit {
                out.write_all(b" ")?;
                ocol += 1;
            }

            if ch == '\x08' {
                out.write_all(b"\x08")?;
                if ocol > 0 {
                    ocol -= 1;
                    dcol -= 1;
                }
            } else if ch == '\n' {
                out.write_all(b"\n")?;
                break;
            } else if ch != ' ' || dcol > limit {
                out.write_all(ch.encode_utf8(&mut enc).as_bytes())?;
                if unicode {
                    let w = char_display_width(ch);
                    ocol += w;
                    dcol += w;
                } else if !ch.is_control() {
                    ocol += 1;
                    dcol += 1;
                }
            }

            if !all || dcol >= limit {
                for rest in chars.by_ref() {
                    out.write_all(rest.encode_utf8(&mut enc).as_bytes())?;
                }
                break;
            }
        }
    }

    out.flush()
}

pub fn run(args: &[OsString]) -> CmdResult {
    let (all, stops, unicode, help, files) = match parse_args(args) {
        Ok(parsed) => parsed,
        Err(ParseError::Usage) => {
            eprintln!("usage: unexpand [-a | -t tablist] [file ...]");
            return ExitCode::FAILURE;
        }
        Err(ParseError::BadSpec) => {
            eprintln!("unexpand: bad tab stop spec");
            return ExitCode::FAILURE;
        }
        Err(ParseError::TooManyStops) => {
            eprintln!("unexpand: too many tab stops");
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
            eprintln!("unexpand: capsicum: {e}");
            return ExitCode::FAILURE;
        }
        let stdin = io::stdin();
        if let Err(e) = tabify_stream_ext(stdin.lock(), &mut out, all, &stops, unicode) {
            eprintln!("unexpand: stdin: {e}");
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }

    let mut exit_code = ExitCode::SUCCESS;
    for arg in &files {
        let path = Path::new(arg);
        match File::open(path) {
            Ok(file) => {
                if let Err(e) = tabify_stream_ext(file, &mut out, all, &stops, unicode) {
                    eprintln!("unexpand: {}: {e}", path.display());
                    exit_code = ExitCode::FAILURE;
                }
            }
            Err(e) => {
                eprintln!("unexpand: {}: {e}", path.display());
                exit_code = ExitCode::FAILURE;
            }
        }
    }

    exit_code
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval(all: bool, stops: &[usize], input: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        tabify_stream(input, &mut out, all, stops).unwrap();
        out
    }

    #[test]
    fn unexpands_leading_and_all() {
        assert_eq!(eval(false, &[8], b"        a       b\n"), b"\ta       b\n");
        assert_eq!(eval(true, &[8], b"        a       b\n"), b"\ta\tb\n");
        assert_eq!(eval(true, &[4], b"    a   b\n"), b"\ta\tb\n");
    }
}
