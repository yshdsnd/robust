use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::path::Path;
use std::process::ExitCode;

use regex::bytes::Regex;
use robust_core::{CmdResult, bre_to_ere, os_str_bytes};

#[derive(Debug)]
enum NumberingType {
    All,
    NonEmpty,
    None,
    Regex(Regex),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NumFormat {
    Ln,
    Rn,
    Rz,
}

struct Options {
    header: NumberingType,
    body: NumberingType,
    footer: NumberingType,
    delim: Vec<u8>,
    format: NumFormat,
    incr: i64,
    nblank: u64,
    restart: bool,
    sep: Vec<u8>,
    startnum: i64,
    width: usize,
    file: Option<OsString>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            header: NumberingType::None,
            body: NumberingType::NonEmpty,
            footer: NumberingType::None,
            delim: b"\\:".to_vec(),
            format: NumFormat::Rn,
            incr: 1,
            nblank: 1,
            restart: true,
            sep: b"\t".to_vec(),
            startnum: 1,
            width: 6,
            file: None,
        }
    }
}

fn parse_numbering(spec: &str, name: &str) -> Result<NumberingType, String> {
    if spec == "a" {
        Ok(NumberingType::All)
    } else if spec == "n" {
        Ok(NumberingType::None)
    } else if spec == "t" {
        Ok(NumberingType::NonEmpty)
    } else if let Some(pat) = spec.strip_prefix('p') {
        let ere = bre_to_ere(pat);
        let re = Regex::new(&ere).map_err(|e| format!("{name} expr: {e} -- {pat}"))?;
        Ok(NumberingType::Regex(re))
    } else {
        Err(format!("illegal {name} line numbering type -- {spec}"))
    }
}

fn parse_args(args: &[OsString]) -> Result<Options, Option<String>> {
    let mut opts = Options::default();
    let mut delim1 = "\\".to_string();
    let mut delim2 = ":".to_string();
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
                let ch = bytes[j];
                if ch == b'p' {
                    opts.restart = false;
                    j += 1;
                    continue;
                }
                if !matches!(ch, b'b' | b'd' | b'f' | b'h' | b'i' | b'l' | b'n' | b's' | b'v' | b'w') {
                    eprintln!("nl: illegal option -- {}", ch as char);
                    return Err(None);
                }
                let val_os: OsString = if j + 1 < bytes.len() {
                    #[cfg(unix)]
                    {
                        use std::os::unix::ffi::OsStringExt;
                        OsString::from_vec(bytes[j + 1..].to_vec())
                    }
                    #[cfg(not(unix))]
                    {
                        OsString::from(String::from_utf8_lossy(&bytes[j + 1..]).into_owned())
                    }
                } else {
                    i += 1;
                    if i >= args.len() {
                        return Err(None);
                    }
                    args[i].clone()
                };
                let val_str = val_os.to_str().ok_or(None)?;
                match ch {
                    b'b' => opts.body = parse_numbering(val_str, "body").map_err(Some)?,
                    b'f' => opts.footer = parse_numbering(val_str, "footer").map_err(Some)?,
                    b'h' => opts.header = parse_numbering(val_str, "header").map_err(Some)?,
                    b'd' => {
                        let mut chars = val_str.chars();
                        if let Some(c1) = chars.next() {
                            delim1 = c1.to_string();
                            if let Some(c2) = chars.next() {
                                delim2 = c2.to_string();
                                if chars.next().is_some() {
                                    return Err(Some(format!("invalid delim argument -- {val_str}")));
                                }
                            }
                        }
                    }
                    b'i' => {
                        opts.incr = val_str
                            .parse::<i64>()
                            .map_err(|_| Some(format!("invalid incr argument -- {val_str}")))?;
                    }
                    b'l' => {
                        opts.nblank = val_str
                            .parse::<u64>()
                            .map_err(|_| Some(format!("invalid num argument -- {val_str}")))?;
                    }
                    b'n' => {
                        opts.format = match val_str {
                            "ln" => NumFormat::Ln,
                            "rn" => NumFormat::Rn,
                            "rz" => NumFormat::Rz,
                            _ => return Err(Some(format!("illegal format -- {val_str}"))),
                        };
                    }
                    b's' => opts.sep = os_str_bytes(&val_os).into_owned(),
                    b'v' => {
                        opts.startnum = val_str
                            .parse::<i64>()
                            .map_err(|_| Some(format!("invalid startnum value -- {val_str}")))?;
                    }
                    b'w' => {
                        let w = val_str
                            .parse::<i64>()
                            .map_err(|_| Some(format!("invalid width value -- {val_str}")))?;
                        if w <= 0 {
                            return Err(Some(format!("width argument must be > 0 -- {w}")));
                        }
                        opts.width = w as usize;
                    }
                    other => {
                        eprintln!("nl: illegal option -- {}", other as char);
                        return Err(None)
                    }
                }
                break;
            }
            i += 1;
        } else {
            break;
        }
    }

    let rest = &args[i..];
    match rest.len() {
        0 => {}
        1 => opts.file = Some(rest[0].clone()),
        _ => return Err(None),
    }

    opts.delim = format!("{delim1}{delim2}").into_bytes();
    Ok(opts)
}

fn check_section(line: &[u8], delim: &[u8]) -> Option<usize> {
    if delim.is_empty() {
        return None;
    }
    let trimmed = line.strip_suffix(b"\n")?;
    if trimmed.len() == delim.len() * 3
        && trimmed.chunks_exact(delim.len()).all(|c| c == delim)
    {
        return Some(2); // HEADER
    }
    if trimmed.len() == delim.len() * 2
        && trimmed.chunks_exact(delim.len()).all(|c| c == delim)
    {
        return Some(1); // BODY
    }
    if trimmed == delim {
        return Some(0); // FOOTER
    }
    None
}

fn filter<R: Read, W: Write>(reader: R, out: &mut W, opts: &Options) -> io::Result<()> {
    let mut br = BufReader::new(reader);
    let mut buf = Vec::new();
    let mut line_num = opts.startnum;
    let mut section: usize = 1; // BODY
    let mut adjblank: u64 = 0;

    loop {
        buf.clear();
        let n = br.read_until(b'\n', &mut buf)?;
        if n == 0 {
            break;
        }

        if let Some(new_sec) = check_section(&buf, &opts.delim) {
            section = new_sec;
            adjblank = 0;
            if opts.restart {
                line_num = opts.startnum;
            }
            continue;
        }

        let prop = match section {
            0 => &opts.footer,
            1 => &opts.body,
            _ => &opts.header,
        };

        let donumber = match prop {
            NumberingType::All => {
                if buf.first() == Some(&b'\n') {
                    adjblank += 1;
                    if adjblank < opts.nblank {
                        false
                    } else {
                        adjblank = 0;
                        true
                    }
                } else {
                    adjblank = 0;
                    true
                }
            }
            NumberingType::NonEmpty => buf.first() != Some(&b'\n'),
            NumberingType::None => false,
            NumberingType::Regex(re) => {
                let target = buf.strip_suffix(b"\n").unwrap_or(&buf);
                re.is_match(target)
            }
        };

        if donumber {
            let formatted = match opts.format {
                NumFormat::Ln => format!("{:<width$}", line_num, width = opts.width),
                NumFormat::Rn => format!("{:>width$}", line_num, width = opts.width),
                NumFormat::Rz => format!("{:0>width$}", line_num, width = opts.width),
            };
            let start = formatted.len().saturating_sub(opts.width);
            out.write_all(&formatted.as_bytes()[start..])?;
            line_num = line_num.wrapping_add(opts.incr);
        } else {
            for _ in 0..opts.width {
                out.write_all(b" ")?;
            }
        }
        out.write_all(&opts.sep)?;
        out.write_all(&buf)?;
    }

    out.flush()
}

pub fn run(args: &[OsString]) -> CmdResult {
    let opts = match parse_args(args) {
        Ok(o) => o,
        Err(Some(msg)) => {
            eprintln!("nl: {msg}");
            return ExitCode::FAILURE;
        }
        Err(None) => {
            eprintln!("usage: nl [-p] [-b type] [-d delim] [-f type] [-h type] [-i incr] [-l num]");
            eprintln!("          [-n format] [-s sep] [-v startnum] [-w width] [file]");
            return ExitCode::FAILURE;
        }
    };

    let reader: Box<dyn Read> = match opts.file {
        Some(ref p) if p != "-" => match File::open(Path::new(p)) {
            Ok(f) => Box::new(f),
            Err(e) => {
                eprintln!("nl: {}: {e}", Path::new(p).display());
                return ExitCode::FAILURE;
            }
        },
        _ => Box::new(io::stdin()),
    };

    if let Err(e) = robust_core::enter_sandbox() {
        eprintln!("nl: capsicum: {e}");
        return ExitCode::FAILURE;
    }

    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());
    if let Err(e) = filter(reader, &mut out, &opts) {
        eprintln!("nl: {e}");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_nonempty_and_all() {
        let mut out = Vec::new();
        filter(&b"a\n\nb\n"[..], &mut out, &Options::default()).unwrap();
        assert_eq!(out, b"     1\ta\n      \t\n     2\tb\n");
    }
}
