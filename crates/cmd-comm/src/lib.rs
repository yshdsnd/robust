use std::cmp::Ordering;
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::path::Path;
use std::process::ExitCode;

use robust_core::{CmdResult, os_str_bytes};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommOptions {
    pub col1: bool,
    pub col2: bool,
    pub col3: bool,
    pub ignore_case: bool,
}

impl Default for CommOptions {
    fn default() -> Self {
        Self {
            col1: true,
            col2: true,
            col3: true,
            ignore_case: false,
        }
    }
}

fn parse_args(args: &[OsString]) -> Result<(CommOptions, OsString, OsString), ()> {
    let mut opts = CommOptions::default();
    let mut i = 0;

    while i < args.len() {
        let bytes = os_str_bytes(&args[i]);
        if bytes.as_ref() == b"--" {
            i += 1;
            break;
        }
        if bytes.len() > 1 && bytes[0] == b'-' {
            for &ch in &bytes[1..] {
                match ch {
                    b'1' => opts.col1 = false,
                    b'2' => opts.col2 = false,
                    b'3' => opts.col3 = false,
                    b'i' => opts.ignore_case = true,
                    other => {
                        eprintln!("comm: illegal option -- {}", other as char);
                        return Err(())
                    }
                }
            }
            i += 1;
        } else {
            break;
        }
    }

    if args.len() - i != 2 {
        return Err(());
    }

    Ok((opts, args[i].clone(), args[i + 1].clone()))
}

fn compare_lines(a: &[u8], b: &[u8], ignore_case: bool) -> Ordering {
    if !ignore_case {
        return a.cmp(b);
    }
    match (std::str::from_utf8(a), std::str::from_utf8(b)) {
        (Ok(sa), Ok(sb)) => {
            let mut ia = sa.chars().flat_map(char::to_lowercase);
            let mut ib = sb.chars().flat_map(char::to_lowercase);
            loop {
                match (ia.next(), ib.next()) {
                    (Some(ca), Some(cb)) if ca == cb => continue,
                    (Some(ca), Some(cb)) => return ca.cmp(&cb),
                    (None, Some(_)) => return Ordering::Less,
                    (Some(_), None) => return Ordering::Greater,
                    (None, None) => return Ordering::Equal,
                }
            }
        }
        _ => a.cmp(b),
    }
}

fn read_line_trimmed<R: BufRead>(r: &mut R, buf: &mut Vec<u8>) -> io::Result<bool> {
    buf.clear();
    let n = r.read_until(b'\n', buf)?;
    if n == 0 {
        return Ok(false);
    }
    if buf.last() == Some(&b'\n') {
        buf.pop();
    }
    Ok(true)
}

pub fn comm_readers<R1: Read, R2: Read, W: Write>(
    r1: R1,
    r2: R2,
    out: &mut W,
    opts: CommOptions,
) -> io::Result<()> {
    let mut br1 = BufReader::new(r1);
    let mut br2 = BufReader::new(r2);

    let mut tabs = ["", "\t", "\t\t"].iter();
    let p1 = if opts.col1 { tabs.next().copied() } else { None };
    let p2 = if opts.col2 { tabs.next().copied() } else { None };
    let p3 = if opts.col3 { tabs.next().copied() } else { None };

    let mut line1 = Vec::new();
    let mut line2 = Vec::new();
    let mut has1 = read_line_trimmed(&mut br1, &mut line1)?;
    let mut has2 = read_line_trimmed(&mut br2, &mut line2)?;

    while has1 && has2 {
        match compare_lines(&line1, &line2, opts.ignore_case) {
            Ordering::Equal => {
                if let Some(p) = p3 {
                    out.write_all(p.as_bytes())?;
                    out.write_all(&line1)?;
                    out.write_all(b"\n")?;
                }
                has1 = read_line_trimmed(&mut br1, &mut line1)?;
                has2 = read_line_trimmed(&mut br2, &mut line2)?;
            }
            Ordering::Less => {
                if let Some(p) = p1 {
                    out.write_all(p.as_bytes())?;
                    out.write_all(&line1)?;
                    out.write_all(b"\n")?;
                }
                has1 = read_line_trimmed(&mut br1, &mut line1)?;
            }
            Ordering::Greater => {
                if let Some(p) = p2 {
                    out.write_all(p.as_bytes())?;
                    out.write_all(&line2)?;
                    out.write_all(b"\n")?;
                }
                has2 = read_line_trimmed(&mut br2, &mut line2)?;
            }
        }
    }

    while has1 {
        if let Some(p) = p1 {
            out.write_all(p.as_bytes())?;
            out.write_all(&line1)?;
            out.write_all(b"\n")?;
        }
        has1 = read_line_trimmed(&mut br1, &mut line1)?;
    }

    while has2 {
        if let Some(p) = p2 {
            out.write_all(p.as_bytes())?;
            out.write_all(&line2)?;
            out.write_all(b"\n")?;
        }
        has2 = read_line_trimmed(&mut br2, &mut line2)?;
    }

    out.flush()
}

pub fn run(args: &[OsString]) -> CmdResult {
    let (opts, f1, f2) = match parse_args(args) {
        Ok(parsed) => parsed,
        Err(()) => {
            eprintln!("usage: comm [-123i] file1 file2");
            return ExitCode::FAILURE;
        }
    };

    let open = |arg: &OsString| -> Result<Box<dyn Read>, String> {
        if arg == "-" {
            Ok(Box::new(io::stdin()))
        } else {
            let p = Path::new(arg);
            File::open(p)
                .map(|f| Box::new(f) as Box<dyn Read>)
                .map_err(|e| format!("{}: {e}", p.display()))
        }
    };

    let r1 = match open(&f1) {
        Ok(r) => r,
        Err(msg) => {
            eprintln!("comm: {msg}");
            return ExitCode::FAILURE;
        }
    };
    let r2 = match open(&f2) {
        Ok(r) => r,
        Err(msg) => {
            eprintln!("comm: {msg}");
            return ExitCode::FAILURE;
        }
    };

    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());
    if let Err(e) = comm_readers(r1, r2, &mut out, opts) {
        eprintln!("comm: {e}");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_columns_and_suppression() {
        let a = b"a\nb\nc\n";
        let b = b"b\nc\nd\n";
        let mut out = Vec::new();
        comm_readers(&a[..], &b[..], &mut out, CommOptions::default()).unwrap();
        assert_eq!(out, b"a\n\t\tb\n\t\tc\n\td\n");

        out.clear();
        let opts = CommOptions {
            col1: false,
            col2: false,
            col3: true,
            ignore_case: false,
        };
        comm_readers(&a[..], &b[..], &mut out, opts).unwrap();
        assert_eq!(out, b"b\nc\n");
    }
}
