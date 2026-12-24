use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::path::Path;
use std::process::ExitCode;

use robust_core::{CmdResult, os_str_bytes};

fn parse_args(args: &[OsString]) -> Result<Vec<OsString>, ()> {
    let mut i = 0;
    while i < args.len() {
        let bytes = os_str_bytes(&args[i]);
        if bytes.as_ref() == b"--" {
            i += 1;
            break;
        }
        if bytes.len() > 1 && bytes[0] == b'-' {
            return Err(());
        }
        break;
    }
    Ok(args[i..].to_vec())
}

pub fn rev_stream<R: Read, W: Write>(reader: R, out: &mut W) -> io::Result<()> {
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
                rev_buf.clear();
                rev_buf.extend(s.chars().rev());
                out.write_all(rev_buf.as_bytes())?;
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
    let files = match parse_args(args) {
        Ok(f) => f,
        Err(()) => {
            eprintln!("usage: rev [file ...]");
            return ExitCode::FAILURE;
        }
    };

    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());

    if files.is_empty() {
        let stdin = io::stdin();
        if let Err(e) = rev_stream(stdin.lock(), &mut out) {
            eprintln!("rev: stdin: {e}");
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }

    let mut exit_code = ExitCode::SUCCESS;
    for arg in &files {
        let path = Path::new(arg);
        match File::open(path) {
            Ok(file) => {
                if let Err(e) = rev_stream(file, &mut out) {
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
