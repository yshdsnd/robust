use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::Path;
use std::process::ExitCode;

use robust_core::{CmdResult, os_str_bytes};

#[derive(Debug, PartialEq, Eq)]
enum ParseError {
    Usage,
    NoDelimiters,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Delim {
    Empty,
    Char(char),
}

fn parse_delimiters(s: &str) -> Result<Vec<Delim>, ParseError> {
    let mut delims = Vec::new();
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('n') => delims.push(Delim::Char('\n')),
                Some('t') => delims.push(Delim::Char('\t')),
                Some('0') => delims.push(Delim::Empty),
                Some(other) => delims.push(Delim::Char(other)),
                None => delims.push(Delim::Empty),
            }
        } else {
            delims.push(Delim::Char(ch));
        }
    }
    if delims.is_empty() {
        return Err(ParseError::NoDelimiters);
    }
    Ok(delims)
}

fn parse_args(args: &[OsString]) -> Result<(bool, Vec<Delim>, Vec<OsString>), ParseError> {
    let mut seq = false;
    let mut delims: Option<Vec<Delim>> = None;
    let mut i = 0;

    while i < args.len() {
        let bytes = os_str_bytes(&args[i]);
        if bytes.as_ref() == b"--" {
            i += 1;
            break;
        }
        if bytes.len() > 1 && bytes[0] == b'-' {
            let mut j = 1;
            while j < bytes.len() {
                match bytes[j] {
                    b's' => {
                        seq = true;
                        j += 1;
                    }
                    b'd' => {
                        let val = if j + 1 < bytes.len() {
                            std::str::from_utf8(&bytes[j + 1..]).map_err(|_| ParseError::Usage)?
                        } else {
                            i += 1;
                            if i >= args.len() {
                                return Err(ParseError::Usage);
                            }
                            args[i].to_str().ok_or(ParseError::Usage)?
                        };
                        delims = Some(parse_delimiters(val)?);
                        break;
                    }
                    other => {
                        eprintln!("paste: illegal option -- {}", other as char);
                        return Err(ParseError::Usage)
                    }
                }
            }
            i += 1;
        } else {
            break;
        }
    }

    if i >= args.len() {
        return Err(ParseError::Usage);
    }

    Ok((
        seq,
        delims.unwrap_or_else(|| vec![Delim::Char('\t')]),
        args[i..].to_vec(),
    ))
}

fn write_delim<W: Write>(out: &mut W, d: Delim) -> io::Result<()> {
    if let Delim::Char(ch) = d {
        let mut enc = [0u8; 4];
        out.write_all(ch.encode_utf8(&mut enc).as_bytes())?;
    }
    Ok(())
}

enum Source {
    Stdin,
    File(BufReader<File>),
    Done,
}

fn read_line_bytes(src: &mut Source, stdin: &mut BufReader<io::StdinLock<'_>>, buf: &mut Vec<u8>) -> io::Result<bool> {
    buf.clear();
    let n = match src {
        Source::Stdin => stdin.read_until(b'\n', buf)?,
        Source::File(br) => br.read_until(b'\n', buf)?,
        Source::Done => return Ok(false),
    };
    if n == 0 {
        *src = Source::Done;
        return Ok(false);
    }
    if buf.last() == Some(&b'\n') {
        buf.pop();
    }
    Ok(true)
}

fn run_parallel<W: Write>(files: &[OsString], delims: &[Delim], out: &mut W) -> Result<(), String> {
    let mut sources: Vec<Source> = Vec::with_capacity(files.len());
    for arg in files {
        if arg == "-" {
            sources.push(Source::Stdin);
        } else {
            let path = Path::new(arg);
            let f = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
            sources.push(Source::File(BufReader::new(f)));
        }
    }

    let stdin_handle = io::stdin();
    let mut stdin = BufReader::new(stdin_handle.lock());
    let mut line = Vec::new();
    let mut open_cnt = sources.len();
    let delimcnt = delims.len();

    while open_cnt > 0 {
        let mut output = false;
        for (idx, src) in sources.iter_mut().enumerate() {
            if matches!(src, Source::Done) {
                if output && idx > 0 {
                    write_delim(out, delims[(idx - 1) % delimcnt])
                        .map_err(|e| format!("stdout: {e}"))?;
                }
                continue;
            }
            let got = read_line_bytes(src, &mut stdin, &mut line)
                .map_err(|e| format!("read: {e}"))?;
            if !got {
                open_cnt -= 1;
                if open_cnt == 0 {
                    break;
                }
                if output && idx > 0 {
                    write_delim(out, delims[(idx - 1) % delimcnt])
                        .map_err(|e| format!("stdout: {e}"))?;
                }
                continue;
            }
            if !output {
                output = true;
                for c in 0..idx {
                    write_delim(out, delims[c % delimcnt])
                        .map_err(|e| format!("stdout: {e}"))?;
                }
            } else {
                write_delim(out, delims[(idx - 1) % delimcnt])
                    .map_err(|e| format!("stdout: {e}"))?;
            }
            out.write_all(&line).map_err(|e| format!("stdout: {e}"))?;
        }
        if output {
            out.write_all(b"\n").map_err(|e| format!("stdout: {e}"))?;
        }
    }

    out.flush().map_err(|e| format!("stdout: {e}"))
}

fn run_sequential<W: Write>(files: &[OsString], delims: &[Delim], out: &mut W) -> ExitCode {
    let stdin_handle = io::stdin();
    let mut stdin = BufReader::new(stdin_handle.lock());
    let mut line = Vec::new();
    let mut exit_code = ExitCode::SUCCESS;
    let delimcnt = delims.len();

    for arg in files {
        let mut src = if arg == "-" {
            Source::Stdin
        } else {
            let path = Path::new(arg);
            match File::open(path) {
                Ok(f) => Source::File(BufReader::new(f)),
                Err(e) => {
                    eprintln!("paste: {}: {e}", path.display());
                    exit_code = ExitCode::FAILURE;
                    continue;
                }
            }
        };

        let mut cnt = 0usize;
        let mut first = true;
        loop {
            match read_line_bytes(&mut src, &mut stdin, &mut line) {
                Ok(true) => {
                    if !first {
                        let _ = write_delim(out, delims[cnt % delimcnt]);
                        cnt += 1;
                    }
                    first = false;
                    if let Err(e) = out.write_all(&line) {
                        eprintln!("paste: stdout: {e}");
                        return ExitCode::FAILURE;
                    }
                }
                Ok(false) => break,
                Err(e) => {
                    eprintln!("paste: {}: {e}", Path::new(arg).display());
                    exit_code = ExitCode::FAILURE;
                    break;
                }
            }
        }
        if !first && out.write_all(b"\n").is_err() {
            return ExitCode::FAILURE;
        }
    }

    if let Err(e) = out.flush() {
        eprintln!("paste: stdout: {e}");
        return ExitCode::FAILURE;
    }

    exit_code
}

pub fn run(args: &[OsString]) -> CmdResult {
    let (seq, delims, files) = match parse_args(args) {
        Ok(parsed) => parsed,
        Err(ParseError::Usage) => {
            eprintln!("usage: paste [-s] [-d delimiters] file ...");
            return ExitCode::FAILURE;
        }
        Err(ParseError::NoDelimiters) => {
            eprintln!("paste: no delimiters specified");
            return ExitCode::FAILURE;
        }
    };

    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());

    if seq {
        run_sequential(&files, &delims, &mut out)
    } else {
        match run_parallel(&files, &delims, &mut out) {
            Ok(()) => ExitCode::SUCCESS,
            Err(msg) => {
                eprintln!("paste: {msg}");
                ExitCode::FAILURE
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delimiter_escapes() {
        assert_eq!(
            parse_delimiters(r",:\0\t\n\\").unwrap(),
            vec![
                Delim::Char(','),
                Delim::Char(':'),
                Delim::Empty,
                Delim::Char('\t'),
                Delim::Char('\n'),
                Delim::Char('\\'),
            ]
        );
        assert_eq!(parse_delimiters(""), Err(ParseError::NoDelimiters));
    }
}
