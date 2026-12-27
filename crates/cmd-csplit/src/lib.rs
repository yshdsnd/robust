use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::ExitCode;

use regex::bytes::Regex;
use robust_core::{CmdResult, bre_to_ere, os_str_bytes};

struct Options {
    prefix: String,
    sufflen: usize,
    silent: bool,
    keep: bool,
    file: OsString,
    patterns: Vec<String>,
}

fn parse_args(args: &[OsString]) -> Result<Options, Option<String>> {
    let mut prefix = "xx".to_string();
    let mut sufflen: usize = 2;
    let mut silent = false;
    let mut keep = false;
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
                    b'k' => {
                        keep = true;
                        j += 1;
                    }
                    b's' => {
                        silent = true;
                        j += 1;
                    }
                    b'f' | b'n' => {
                        let flag = bytes[j];
                        let val_str = if j + 1 < bytes.len() {
                            std::str::from_utf8(&bytes[j + 1..])
                                .map_err(|_| None)?
                                .to_string()
                        } else {
                            i += 1;
                            if i >= args.len() {
                                return Err(None);
                            }
                            args[i].to_str().ok_or(None)?.to_string()
                        };
                        if flag == b'f' {
                            prefix = val_str;
                        } else {
                            let n: i64 = val_str
                                .parse()
                                .map_err(|_| Some(format!("{val_str}: bad suffix length")))?;
                            if n <= 0 {
                                return Err(Some(format!("{val_str}: bad suffix length")));
                            }
                            sufflen = n as usize;
                        }
                        break;
                    }
                    other => {
                        eprintln!("csplit: illegal option -- {}", other as char);
                        return Err(None)
                    }
                }
            }
            i += 1;
        } else {
            break;
        }
    }

    let rest = &args[i..];
    if rest.is_empty() {
        return Err(None);
    }
    let file = rest[0].clone();
    let patterns: Vec<String> = rest[1..]
        .iter()
        .map(|s| s.to_string_lossy().into_owned())
        .collect();

    Ok(Options {
        prefix,
        sufflen,
        silent,
        keep,
        file,
        patterns,
    })
}

fn read_all_lines<R: Read>(reader: R) -> io::Result<Vec<Vec<u8>>> {
    let mut br = BufReader::new(reader);
    let mut lines = Vec::new();
    loop {
        let mut buf = Vec::new();
        let n = br.read_until(b'\n', &mut buf)?;
        if n == 0 {
            break;
        }
        lines.push(buf);
    }
    Ok(lines)
}

fn parse_rexp_pattern(expr: &str) -> Result<(bool, Regex, i64), String> {
    let delim = expr.chars().next().unwrap();
    let save = delim == '/';
    let rest = &expr[1..];
    // Find last unescaped delimiter
    let mut last_delim = None;
    let bytes = rest.as_bytes();
    for idx in (0..bytes.len()).rev() {
        if bytes[idx] == delim as u8 {
            if idx == 0 || bytes[idx - 1] != b'\\' {
                last_delim = Some(idx);
                break;
            }
        }
    }
    let Some(end_idx) = last_delim else {
        return Err(format!("{expr}: missing trailing {delim}"));
    };
    let re_str = &rest[..end_idx];
    let ofs_str = &rest[end_idx + 1..];
    let ofs: i64 = if ofs_str.is_empty() {
        0
    } else {
        ofs_str
            .parse()
            .map_err(|_| format!("{ofs_str}: bad offset"))?
    };
    let ere = bre_to_ere(re_str);
    let re = Regex::new(&ere).map_err(|_| format!("{re_str}: bad regular expression"))?;
    Ok((save, re, ofs))
}

fn write_chunk(
    opts: &Options,
    created: &mut Vec<String>,
    lines: &[Vec<u8>],
) -> Result<(), String> {
    let fname = format!("{}{:0width$}", opts.prefix, created.len(), width = opts.sufflen);
    let mut f = File::create(&fname).map_err(|e| format!("{fname}: {e}"))?;
    created.push(fname.clone());
    let mut total: usize = 0;
    for line in lines {
        f.write_all(line).map_err(|e| format!("{fname}: {e}"))?;
        total += line.len();
    }
    if !opts.silent {
        println!("{total}");
    }
    Ok(())
}

fn run_csplit(opts: &Options, lines: &[Vec<u8>]) -> Result<(), String> {
    let mut created: Vec<String> = Vec::new();
    let maxfiles: usize = 10usize
        .checked_pow(opts.sufflen as u32)
        .ok_or_else(|| format!("{}: suffix too long", opts.sufflen))?;

    let result = (|| -> Result<(), String> {
        let mut cur: usize = 0; // 0-based index of next unread line (current lineno = cur)
        let mut pi = 0usize;

        while pi < opts.patterns.len() && created.len() < maxfiles - 1 {
            let expr = &opts.patterns[pi];
            pi += 1;

            let reps: usize = if pi < opts.patterns.len() && opts.patterns[pi].starts_with('{') {
                let rep_arg = &opts.patterns[pi];
                pi += 1;
                let inner = rep_arg
                    .strip_prefix('{')
                    .and_then(|s| s.strip_suffix('}'))
                    .ok_or_else(|| format!("{}: bad repetition count", &rep_arg[1..]))?;
                inner
                    .parse::<usize>()
                    .map_err(|_| format!("{}: bad repetition count", &rep_arg[1..]))?
            } else {
                0
            };

            if expr.starts_with('/') || expr.starts_with('%') {
                let (save, re, ofs) = parse_rexp_pattern(expr)?;
                for _ in 0..=reps {
                    if created.len() >= maxfiles - 1 {
                        break;
                    }
                    // FreeBSD csplit skips the first line (`!first`) when searching for a match.
                    let search_start = cur + 1;
                    let match_idx = (search_start..lines.len()).find(|&idx| {
                        let target = lines[idx].strip_suffix(b"\n").unwrap_or(&lines[idx]);
                        re.is_match(target)
                    });
                    let Some(m_idx) = match_idx else {
                        if opts.keep && cur < lines.len() {
                            let _ = write_chunk(opts, &mut created, &lines[cur..]);
                        }
                        return Err(format!("{expr}: no match"));
                    };
                    let split_at = (m_idx as i64 + ofs).clamp(cur as i64, lines.len() as i64) as usize;
                    if save {
                        write_chunk(opts, &mut created, &lines[cur..split_at])?;
                    }
                    cur = split_at;
                }
            } else if expr.as_bytes().first().is_some_and(u8::is_ascii_digit) {
                let tgt: usize = expr
                    .parse()
                    .map_err(|_| format!("{expr}: bad line number"))?;
                if tgt == 0 {
                    return Err(format!("{expr}: bad line number"));
                }
                if tgt <= cur {
                    return Err(format!("{expr}: can't go backwards"));
                }
                let mut lastline = tgt;
                for _ in 0..=reps {
                    if created.len() >= maxfiles - 1 {
                        break;
                    }
                    let split_at = lastline - 1;
                    if split_at > lines.len() {
                        return Err(format!("{lastline}: out of range"));
                    }
                    write_chunk(opts, &mut created, &lines[cur..split_at])?;
                    cur = split_at;
                    lastline += tgt;
                }
            } else {
                return Err(format!("{expr}: unrecognised pattern"));
            }
        }

        if cur < lines.len() {
            write_chunk(opts, &mut created, &lines[cur..])?;
        }
        Ok(())
    })();

    if result.is_err() && !opts.keep {
        for f in &created {
            let _ = fs::remove_file(f);
        }
    }
    result
}

pub fn run(args: &[OsString]) -> CmdResult {
    let opts = match parse_args(args) {
        Ok(o) => o,
        Err(Some(msg)) => {
            eprintln!("csplit: {msg}");
            return ExitCode::FAILURE;
        }
        Err(None) => {
            eprintln!("usage: csplit [-ks] [-f prefix] [-n number] file args ...");
            return ExitCode::FAILURE;
        }
    };

    let reader: Box<dyn Read> = if opts.file == "-" {
        Box::new(io::stdin())
    } else {
        let p = Path::new(&opts.file);
        match File::open(p) {
            Ok(f) => Box::new(f),
            Err(e) => {
                eprintln!("csplit: {}: {e}", p.display());
                return ExitCode::FAILURE;
            }
        }
    };

    let lines = match read_all_lines(reader) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("csplit: {e}");
            return ExitCode::FAILURE;
        }
    };

    match run_csplit(&opts, &lines) {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("csplit: {msg}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rexp_with_offset() {
        let (save, re, ofs) = parse_rexp_pattern("/^foo/+2").unwrap();
        assert!(save);
        assert!(re.is_match(b"foobar"));
        assert_eq!(ofs, 2);

        let (save2, _, ofs2) = parse_rexp_pattern("%bar%-1").unwrap();
        assert!(!save2);
        assert_eq!(ofs2, -1);
    }
}
