use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufWriter, Read, Write};
use std::path::Path;
use std::process::ExitCode;

use robust_core::{CmdResult, json_quote, os_str_bytes};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct WcOptions {
    pub lines: bool,
    pub words: bool,
    pub bytes: bool,
    pub chars: bool,
    pub longest_line: bool,
    pub json: bool,
    pub help: bool,
}

fn print_help() {
    println!("usage: wc [-c | -m] [-Llw] [file ...]");
    println!();
    println!("ROBUST extensions:");
    println!("  --json    Output counts in structured JSON format");
    println!("  --help    Display this help message");
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    pub lines: u64,
    pub words: u64,
    pub chars_or_bytes: u64,
    pub longest_line: u64,
    pub had_ilseq: bool,
}

fn parse_args(args: &[OsString]) -> Result<(WcOptions, Vec<OsString>), ()> {
    let mut opts = WcOptions::default();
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
                    opts.help = true;
                    return Ok((opts, Vec::new()));
                }
                b"--json" => opts.json = true,
                _ => return Err(()),
            }
            i += 1;
            continue;
        }
        if bytes.len() > 1 && bytes[0] == b'-' {
            for &ch in &bytes[1..] {
                match ch {
                    b'l' => opts.lines = true,
                    b'w' => opts.words = true,
                    b'c' => {
                        opts.bytes = true;
                        opts.chars = false;
                    }
                    b'm' => {
                        opts.chars = true;
                        opts.bytes = false;
                    }
                    b'L' => opts.longest_line = true,
                    other => {
                        eprintln!("wc: illegal option -- {}", other as char);
                        return Err(())
                    }
                }
            }
            i += 1;
        } else {
            break;
        }
    }

    if !(opts.lines || opts.words || opts.bytes || opts.chars || opts.longest_line) {
        opts.lines = true;
        opts.words = true;
        opts.bytes = true;
    }

    Ok((opts, args[i..].to_vec()))
}

fn is_ascii_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

pub fn count_reader<R: Read>(mut reader: R, opts: WcOptions) -> io::Result<Counts> {
    let mut counts = Counts::default();
    let mut buf = [0u8; 64 * 1024];

    if opts.chars {
        // Multibyte UTF-8 character mode (-m)
        let mut all = Vec::new();
        reader.read_to_end(&mut all)?;
        let mut gotsp = true;
        let mut tmpll: u64 = 0;
        let mut slice = &all[..];

        while !slice.is_empty() {
            match std::str::from_utf8(slice) {
                Ok(valid) => {
                    for ch in valid.chars() {
                        counts.chars_or_bytes += 1;
                        if ch == '\n' {
                            if tmpll > counts.longest_line {
                                counts.longest_line = tmpll;
                            }
                            tmpll = 0;
                            counts.lines += 1;
                        } else {
                            tmpll += 1;
                        }
                        if ch.is_whitespace() {
                            gotsp = true;
                        } else if gotsp {
                            gotsp = false;
                            counts.words += 1;
                        }
                    }
                    break;
                }
                Err(e) => {
                    let valid = &slice[..e.valid_up_to()];
                    if let Ok(s) = std::str::from_utf8(valid) {
                        for ch in s.chars() {
                            counts.chars_or_bytes += 1;
                            if ch == '\n' {
                                if tmpll > counts.longest_line {
                                    counts.longest_line = tmpll;
                                }
                                tmpll = 0;
                                counts.lines += 1;
                            } else {
                                tmpll += 1;
                            }
                            if ch.is_whitespace() {
                                gotsp = true;
                            } else if gotsp {
                                gotsp = false;
                                counts.words += 1;
                            }
                        }
                    }
                    // Consume 1 invalid byte
                    counts.had_ilseq = true;
                    let bad_idx = e.valid_up_to();
                    let b = slice[bad_idx];
                    counts.chars_or_bytes += 1;
                    tmpll += 1;
                    if is_ascii_space(b) {
                        gotsp = true;
                    } else if gotsp {
                        gotsp = false;
                        counts.words += 1;
                    }
                    slice = &slice[bad_idx + 1..];
                }
            }
        }
        return Ok(counts);
    }

    let mut gotsp = true;
    let mut tmpll: u64 = 0;

    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        let chunk = &buf[..n];
        counts.chars_or_bytes += n as u64;

        if opts.words {
            for &b in chunk {
                if b == b'\n' {
                    if tmpll > counts.longest_line {
                        counts.longest_line = tmpll;
                    }
                    tmpll = 0;
                    counts.lines += 1;
                    gotsp = true;
                } else {
                    tmpll += 1;
                    if is_ascii_space(b) {
                        gotsp = true;
                    } else if gotsp {
                        gotsp = false;
                        counts.words += 1;
                    }
                }
            }
        } else if opts.lines || opts.longest_line {
            for &b in chunk {
                if b == b'\n' {
                    if tmpll > counts.longest_line {
                        counts.longest_line = tmpll;
                    }
                    tmpll = 0;
                    counts.lines += 1;
                } else {
                    tmpll += 1;
                }
            }
        }
    }

    Ok(counts)
}

fn show_count<W: Write>(
    out: &mut W,
    opts: WcOptions,
    c: Counts,
    filename: Option<&[u8]>,
) -> io::Result<()> {
    if opts.lines {
        write!(out, " {:7}", c.lines)?;
    }
    if opts.words {
        write!(out, " {:7}", c.words)?;
    }
    if opts.bytes || opts.chars {
        write!(out, " {:7}", c.chars_or_bytes)?;
    }
    if opts.longest_line {
        write!(out, " {:7}", c.longest_line)?;
    }
    if let Some(name) = filename {
        out.write_all(b" ")?;
        out.write_all(name)?;
    }
    out.write_all(b"\n")
}

fn write_count_json_obj<W: Write>(
    out: &mut W,
    opts: WcOptions,
    c: Counts,
    name: Option<&str>,
) -> io::Result<()> {
    write!(out, "{{")?;
    let mut first = true;
    let mut sep = |out: &mut W| -> io::Result<()> {
        if !first {
            write!(out, ",")?;
        }
        first = false;
        Ok(())
    };
    if let Some(n) = name {
        sep(out)?;
        write!(out, "\"name\":{}", json_quote(n))?;
    }
    if opts.lines {
        sep(out)?;
        write!(out, "\"lines\":{}", c.lines)?;
    }
    if opts.words {
        sep(out)?;
        write!(out, "\"words\":{}", c.words)?;
    }
    if opts.bytes {
        sep(out)?;
        write!(out, "\"bytes\":{}", c.chars_or_bytes)?;
    }
    if opts.chars {
        sep(out)?;
        write!(out, "\"chars\":{}", c.chars_or_bytes)?;
    }
    if opts.longest_line {
        sep(out)?;
        write!(out, "\"longest_line\":{}", c.longest_line)?;
    }
    write!(out, "}}")
}

pub fn run(args: &[OsString]) -> CmdResult {
    let (opts, files) = match parse_args(args) {
        Ok(parsed) => parsed,
        Err(()) => {
            eprintln!("usage: wc [-c | -m] [-Llw] [file ...]");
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
            eprintln!("wc: capsicum: {e}");
            return ExitCode::FAILURE;
        }
        let stdin = io::stdin();
        match count_reader(stdin.lock(), opts) {
            Ok(c) => {
                if c.had_ilseq {
                    eprintln!("wc: stdin: Illegal byte sequence");
                }
                let res = if opts.json {
                    write_count_json_obj(&mut out, opts, c, None)
                        .and_then(|()| writeln!(out))
                        .and_then(|()| out.flush())
                } else {
                    show_count(&mut out, opts, c, None).and_then(|()| out.flush())
                };
                if let Err(e) = res {
                    eprintln!("wc: stdout: {e}");
                    return ExitCode::FAILURE;
                }
                return ExitCode::SUCCESS;
            }
            Err(e) => {
                eprintln!("wc: stdin: {e}");
                return ExitCode::FAILURE;
            }
        }
    }

    let mut total = Counts::default();
    let mut exit_code = ExitCode::SUCCESS;
    let mut json_entries: Vec<(String, Counts)> = Vec::new();

    for arg in &files {
        let path = Path::new(arg);
        let file = match File::open(path) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("wc: {}: open: {e}", path.display());
                exit_code = ExitCode::FAILURE;
                continue;
            }
        };

        // Fast path: only -c on a regular file with non-zero size -> just stat!
        let count_res = if opts.bytes && !opts.lines && !opts.words && !opts.longest_line {
            match file.metadata() {
                Ok(meta) if meta.is_file() && meta.len() > 0 => Ok(Counts {
                    chars_or_bytes: meta.len(),
                    ..Counts::default()
                }),
                _ => count_reader(file, opts),
            }
        } else {
            count_reader(file, opts)
        };

        match count_res {
            Ok(c) => {
                if c.had_ilseq {
                    eprintln!("wc: {}: Illegal byte sequence", path.display());
                }
                total.lines += c.lines;
                total.words += c.words;
                total.chars_or_bytes += c.chars_or_bytes;
                if c.longest_line > total.longest_line {
                    total.longest_line = c.longest_line;
                }
                if opts.json {
                    json_entries.push((arg.to_string_lossy().into_owned(), c));
                } else if let Err(e) = show_count(&mut out, opts, c, Some(&os_str_bytes(arg))) {
                    eprintln!("wc: stdout: {e}");
                    return ExitCode::FAILURE;
                }
            }
            Err(e) => {
                eprintln!("wc: {}: read: {e}", path.display());
                exit_code = ExitCode::FAILURE;
            }
        }
    }

    if opts.json {
        let res = (|| -> io::Result<()> {
            write!(out, "{{\"files\":[")?;
            for (idx, (name, c)) in json_entries.iter().enumerate() {
                if idx > 0 {
                    write!(out, ",")?;
                }
                write_count_json_obj(&mut out, opts, *c, Some(name))?;
            }
            write!(out, "]")?;
            if files.len() > 1 {
                write!(out, ",\"total\":")?;
                write_count_json_obj(&mut out, opts, total, None)?;
            }
            writeln!(out, "}}")?;
            out.flush()
        })();
        if let Err(e) = res {
            eprintln!("wc: stdout: {e}");
            return ExitCode::FAILURE;
        }
        return exit_code;
    }

    if files.len() > 1 {
        if let Err(e) = show_count(&mut out, opts, total, Some(b"total")) {
            eprintln!("wc: stdout: {e}");
            return ExitCode::FAILURE;
        }
    }

    if let Err(e) = out.flush() {
        eprintln!("wc: stdout: {e}");
        return ExitCode::FAILURE;
    }

    exit_code
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_lines_words_bytes_longest() {
        let opts = WcOptions {
            lines: true,
            words: true,
            bytes: true,
            chars: false,
            longest_line: true,
            ..WcOptions::default()
        };
        let c = count_reader(&b"hello world\nfoo\n"[..], opts).unwrap();
        assert_eq!(c.lines, 2);
        assert_eq!(c.words, 3);
        assert_eq!(c.chars_or_bytes, 16);
        assert_eq!(c.longest_line, 11);
    }

    #[test]
    fn counts_utf8_chars() {
        let opts = WcOptions {
            chars: true,
            lines: true,
            words: true,
            ..WcOptions::default()
        };
        let c = count_reader("あいう\n".as_bytes(), opts).unwrap();
        assert_eq!(c.lines, 1);
        assert_eq!(c.words, 1);
        assert_eq!(c.chars_or_bytes, 4);
    }
}
