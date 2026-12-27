use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::path::Path;
use std::process::ExitCode;

use robust_core::{CmdResult, char_display_width, os_str_bytes};

const DEFAULT_WIDTH: usize = 80;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FoldOptions {
    pub bflag: bool,
    pub sflag: bool,
    pub width: usize,
    pub unicode: bool,
    pub help: bool,
}

impl Default for FoldOptions {
    fn default() -> Self {
        Self {
            bflag: false,
            sflag: false,
            width: DEFAULT_WIDTH,
            unicode: false,
            help: false,
        }
    }
}

fn print_help() {
    println!("usage: fold [-bs] [-w width] [file ...]");
    println!();
    println!("ROBUST extensions:");
    println!("  --unicode   Compute display width using East Asian Width (fullwidth = 2)");
    println!("  --help      Display this help message");
}

#[derive(Debug, PartialEq, Eq)]
enum ParseError {
    Usage,
    IllegalWidth,
}

fn parse_args(args: &[OsString]) -> Result<(FoldOptions, Vec<OsString>), ParseError> {
    let mut bflag = false;
    let mut sflag = false;
    let mut unicode = false;
    let mut width: Option<usize> = None;
    let mut prev_digit = false;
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
                    return Ok((
                        FoldOptions {
                            help: true,
                            ..FoldOptions::default()
                        },
                        Vec::new(),
                    ));
                }
                b"--unicode" => unicode = true,
                _ => return Err(ParseError::Usage),
            }
            i += 1;
            continue;
        }
        if bytes.len() > 1 && bytes[0] == b'-' {
            let mut j = 1;
            while j < bytes.len() {
                let ch = bytes[j];
                match ch {
                    b'b' => {
                        bflag = true;
                        prev_digit = false;
                        j += 1;
                    }
                    b's' => {
                        sflag = true;
                        prev_digit = false;
                        j += 1;
                    }
                    b'w' => {
                        let val_str = if j + 1 < bytes.len() {
                            std::str::from_utf8(&bytes[j + 1..])
                                .map_err(|_| ParseError::IllegalWidth)?
                                .to_string()
                        } else {
                            i += 1;
                            if i >= args.len() {
                                eprintln!("fold: option requires an argument -- w");
                                return Err(ParseError::Usage);
                            }
                            args[i]
                                .to_str()
                                .ok_or(ParseError::IllegalWidth)?
                                .to_string()
                        };
                        let parsed: i64 = val_str.parse().map_err(|_| ParseError::IllegalWidth)?;
                        if parsed <= 0 {
                            return Err(ParseError::IllegalWidth);
                        }
                        width = Some(parsed as usize);
                        break;
                    }
                    b'0'..=b'9' => {
                        let d = (ch - b'0') as usize;
                        if prev_digit {
                            width = Some(width.unwrap_or(0).saturating_mul(10).saturating_add(d));
                        } else if width.is_none() {
                            width = Some(d);
                        }
                        prev_digit = true;
                        j += 1;
                    }
                    other => {
                        eprintln!("fold: illegal option -- {}", other as char);
                        return Err(ParseError::Usage)
                    }
                }
            }
            prev_digit = false;
            i += 1;
        } else {
            break;
        }
    }

    let final_width = match width {
        Some(0) => return Err(ParseError::IllegalWidth),
        Some(w) => w,
        None => DEFAULT_WIDTH,
    };

    Ok((
        FoldOptions {
            bflag,
            sflag,
            width: final_width,
            unicode,
            help: false,
        },
        args[i..].to_vec(),
    ))
}

fn newpos(col: usize, ch: char, bflag: bool, unicode: bool) -> usize {
    if bflag {
        return col + ch.len_utf8();
    }
    match ch {
        '\x08' => col.saturating_sub(1),
        '\r' => 0,
        '\t' => (col + 8) & !7,
        _ => {
            if unicode {
                col + char_display_width(ch)
            } else if ch.is_control() {
                col
            } else {
                col + 1
            }
        }
    }
}

fn is_blank(ch: char) -> bool {
    ch == ' ' || ch == '\t'
}

pub fn fold_stream<R: Read, W: Write>(
    reader: R,
    out: &mut W,
    opts: FoldOptions,
) -> io::Result<()> {
    let mut br = BufReader::new(reader);
    let mut line = String::new();
    let mut buf: Vec<char> = Vec::new();
    let mut col: usize = 0;
    let mut enc = [0u8; 4];

    let write_chars = |out: &mut W, chars: &[char], enc: &mut [u8; 4]| -> io::Result<()> {
        for &c in chars {
            out.write_all(c.encode_utf8(enc).as_bytes())?;
        }
        Ok(())
    };

    loop {
        line.clear();
        let n = br.read_line(&mut line)?;
        if n == 0 {
            break;
        }
        for ch in line.chars() {
            if ch == '\n' {
                write_chars(out, &buf, &mut enc)?;
                out.write_all(b"\n")?;
                buf.clear();
                col = 0;
                continue;
            }

            col = newpos(col, ch, opts.bflag, opts.unicode);
            if col > opts.width {
                let space_pos = if opts.sflag {
                    buf.iter().rposition(|&c| is_blank(c))
                } else {
                    None
                };

                if let Some(sp) = space_pos {
                    let split = sp + 1;
                    write_chars(out, &buf[..split], &mut enc)?;
                    out.write_all(b"\n")?;
                    buf.drain(..split);
                    col = 0;
                    for &c in &buf {
                        col = newpos(col, c, opts.bflag, opts.unicode);
                    }
                } else {
                    write_chars(out, &buf, &mut enc)?;
                    out.write_all(b"\n")?;
                    buf.clear();
                    col = 0;
                }
                col = newpos(col, ch, opts.bflag, opts.unicode);
            }
            buf.push(ch);
        }
    }

    if !buf.is_empty() {
        write_chars(out, &buf, &mut enc)?;
    }

    out.flush()
}

pub fn run(args: &[OsString]) -> CmdResult {
    let (opts, files) = match parse_args(args) {
        Ok(parsed) => parsed,
        Err(ParseError::Usage) => {
            eprintln!("usage: fold [-bs] [-w width] [file ...]");
            return ExitCode::FAILURE;
        }
        Err(ParseError::IllegalWidth) => {
            eprintln!("fold: illegal width value");
            return ExitCode::FAILURE;
        }
    };

    if opts.help {
        print_help();
        return ExitCode::SUCCESS;
    }

    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());

    if files.is_empty() {
        if let Err(e) = robust_core::enter_sandbox() {
            eprintln!("fold: capsicum: {e}");
            return ExitCode::FAILURE;
        }
        let stdin = io::stdin();
        if let Err(e) = fold_stream(stdin.lock(), &mut out, opts) {
            eprintln!("fold: stdin: {e}");
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }

    let mut exit_code = ExitCode::SUCCESS;
    for arg in &files {
        let path = Path::new(arg);
        match File::open(path) {
            Ok(file) => {
                if let Err(e) = fold_stream(file, &mut out, opts) {
                    eprintln!("fold: {}: {e}", path.display());
                    exit_code = ExitCode::FAILURE;
                }
            }
            Err(e) => {
                eprintln!("fold: {}: {e}", path.display());
                exit_code = ExitCode::FAILURE;
            }
        }
    }

    exit_code
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval(opts: FoldOptions, input: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        fold_stream(input, &mut out, opts).unwrap();
        out
    }

    #[test]
    fn basic_and_space_fold() {
        let opts = FoldOptions {
            width: 5,
            ..FoldOptions::default()
        };
        assert_eq!(eval(opts, b"1234567890\n"), b"12345\n67890\n");

        let sopts = FoldOptions {
            sflag: true,
            width: 8,
            ..FoldOptions::default()
        };
        assert_eq!(eval(sopts, b"hello world foo\n"), b"hello \nworld \nfoo\n");
    }

    #[test]
    fn obsolete_width_option() {
        let args: Vec<OsString> = ["-30"].iter().map(OsString::from).collect();
        let (opts, _) = parse_args(&args).unwrap();
        assert_eq!(opts.width, 30);
    }
}
