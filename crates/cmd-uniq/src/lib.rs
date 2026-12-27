use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::path::Path;
use std::process::ExitCode;

use robust_core::{CmdResult, json_quote, os_str_bytes};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum AllRepeated {
    #[default]
    None,
    NoSep,
    Prepend,
    Separate,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct UniqOptions {
    pub count: bool,
    pub repeated: bool,
    pub unique: bool,
    pub ignore_case: bool,
    pub all_repeated: AllRepeated,
    pub skip_fields: usize,
    pub skip_chars: usize,
    pub json: bool,
    pub help: bool,
}

fn print_help() {
    println!("usage: uniq [-cdiu] [-D[septype]] [-f fields] [-s chars] [input [output]]");
    println!();
    println!("ROBUST extensions:");
    println!("  --json    Output lines and occurrence counts as a JSON array");
    println!("  --help    Display this help message");
}

#[derive(Debug)]
enum ParseError {
    Usage,
    BadFields(String),
    BadChars(String),
}

fn parse_sep_type(val: &str) -> Result<AllRepeated, ParseError> {
    if val.eq_ignore_ascii_case("none") {
        Ok(AllRepeated::NoSep)
    } else if val.eq_ignore_ascii_case("prepend") {
        Ok(AllRepeated::Prepend)
    } else if val.eq_ignore_ascii_case("separate") {
        Ok(AllRepeated::Separate)
    } else {
        Err(ParseError::Usage)
    }
}

fn parse_nonneg_i32(val: &str) -> Option<usize> {
    match val.parse::<i32>() {
        Ok(v) if v >= 0 => Some(v as usize),
        _ => None,
    }
}

fn parse_args(args: &[OsString]) -> Result<(UniqOptions, Option<OsString>, Option<OsString>), ParseError> {
    // Handle obsolete -N (skip fields) and +N (skip chars) prefix options.
    let mut normalized: Vec<OsString> = Vec::with_capacity(args.len());
    let mut obs = true;
    for arg in args {
        if obs {
            let b = os_str_bytes(arg);
            if b.as_ref() == b"--" || (b.first() != Some(&b'-') && b.first() != Some(&b'+')) {
                obs = false;
            } else if b.len() >= 2 && b[1].is_ascii_digit() {
                let flag = if b[0] == b'+' { "-s" } else { "-f" };
                let mut s = String::from(flag);
                s.push_str(&arg.to_string_lossy()[1..]);
                normalized.push(OsString::from(s));
                continue;
            }
        }
        normalized.push(arg.clone());
    }

    let mut opts = UniqOptions::default();
    let mut i = 0;

    while i < normalized.len() {
        let bytes = os_str_bytes(&normalized[i]);
        if bytes.as_ref() == b"--" {
            i += 1;
            break;
        }
        if bytes.starts_with(b"--") {
            let s = normalized[i].to_str().ok_or(ParseError::Usage)?;
            if s == "--help" {
                opts.help = true;
                return Ok((opts, None, None));
            } else if s == "--json" {
                opts.json = true;
            } else if s == "--count" {
                opts.count = true;
            } else if s == "--repeated" {
                opts.repeated = true;
            } else if s == "--unique" {
                opts.unique = true;
            } else if s == "--ignore-case" {
                opts.ignore_case = true;
            } else if s == "--all-repeated" {
                opts.all_repeated = AllRepeated::NoSep;
            } else if let Some(val) = s.strip_prefix("--all-repeated=") {
                opts.all_repeated = parse_sep_type(val)?;
            } else if let Some(val) = s.strip_prefix("--skip-fields=") {
                opts.skip_fields = parse_nonneg_i32(val)
                    .ok_or_else(|| ParseError::BadFields(val.to_string()))?;
            } else if s == "--skip-fields" {
                i += 1;
                if i >= normalized.len() {
                    return Err(ParseError::Usage);
                }
                let val = normalized[i].to_str().ok_or(ParseError::Usage)?;
                opts.skip_fields = parse_nonneg_i32(val)
                    .ok_or_else(|| ParseError::BadFields(val.to_string()))?;
            } else if let Some(val) = s.strip_prefix("--skip-chars=") {
                opts.skip_chars = parse_nonneg_i32(val)
                    .ok_or_else(|| ParseError::BadChars(val.to_string()))?;
            } else if s == "--skip-chars" {
                i += 1;
                if i >= normalized.len() {
                    return Err(ParseError::Usage);
                }
                let val = normalized[i].to_str().ok_or(ParseError::Usage)?;
                opts.skip_chars = parse_nonneg_i32(val)
                    .ok_or_else(|| ParseError::BadChars(val.to_string()))?;
            } else {
                return Err(ParseError::Usage);
            }
            i += 1;
            continue;
        }

        if bytes.len() > 1 && bytes[0] == b'-' {
            let mut j = 1;
            while j < bytes.len() {
                match bytes[j] {
                    b'c' => {
                        opts.count = true;
                        j += 1;
                    }
                    b'd' => {
                        opts.repeated = true;
                        j += 1;
                    }
                    b'u' => {
                        opts.unique = true;
                        j += 1;
                    }
                    b'i' => {
                        opts.ignore_case = true;
                        j += 1;
                    }
                    b'D' => {
                        if j + 1 < bytes.len() {
                            let val = std::str::from_utf8(&bytes[j + 1..])
                                .map_err(|_| ParseError::Usage)?;
                            opts.all_repeated = parse_sep_type(val)?;
                        } else {
                            opts.all_repeated = AllRepeated::NoSep;
                        }
                        break;
                    }
                    b'f' | b's' => {
                        let is_fields = bytes[j] == b'f';
                        let val_str = if j + 1 < bytes.len() {
                            std::str::from_utf8(&bytes[j + 1..])
                                .map_err(|_| ParseError::Usage)?
                                .to_string()
                        } else {
                            i += 1;
                            if i >= normalized.len() {
                                return Err(ParseError::Usage);
                            }
                            normalized[i]
                                .to_str()
                                .ok_or(ParseError::Usage)?
                                .to_string()
                        };
                        if is_fields {
                            opts.skip_fields = parse_nonneg_i32(&val_str)
                                .ok_or(ParseError::BadFields(val_str))?;
                        } else {
                            opts.skip_chars = parse_nonneg_i32(&val_str)
                                .ok_or(ParseError::BadChars(val_str))?;
                        }
                        break;
                    }
                    other => {
                        eprintln!("uniq: illegal option -- {}", other as char);
                        return Err(ParseError::Usage)
                    }
                }
            }
            i += 1;
        } else {
            break;
        }
    }

    if opts.all_repeated != AllRepeated::None {
        opts.repeated = false;
    }

    let rest = &normalized[i..];
    match rest.len() {
        0 => Ok((opts, None, None)),
        1 => Ok((opts, Some(rest[0].clone()), None)),
        2 => Ok((opts, Some(rest[0].clone()), Some(rest[1].clone()))),
        _ => Err(ParseError::Usage),
    }
}

fn is_blank(ch: char) -> bool {
    ch == ' ' || ch == '\t'
}

fn key_for_line(line: &[u8], opts: UniqOptions) -> Vec<u8> {
    let trimmed = line.strip_suffix(b"\n").unwrap_or(line);
    if let Ok(s) = std::str::from_utf8(trimmed) {
        let mut iter = s.char_indices().peekable();
        for _ in 0..opts.skip_fields {
            while let Some(&(_, ch)) = iter.peek() {
                if is_blank(ch) {
                    iter.next();
                } else {
                    break;
                }
            }
            while let Some(&(_, ch)) = iter.peek() {
                if !is_blank(ch) {
                    iter.next();
                } else {
                    break;
                }
            }
        }
        for _ in 0..opts.skip_chars {
            if iter.next().is_none() {
                break;
            }
        }
        let start = iter.peek().map(|&(idx, _)| idx).unwrap_or(s.len());
        let tail = &s[start..];
        if opts.ignore_case {
            tail.to_lowercase().into_bytes()
        } else {
            tail.as_bytes().to_vec()
        }
    } else {
        trimmed.to_vec()
    }
}

fn show_line<W: Write>(out: &mut W, line: &[u8], repeats: u64, count: bool) -> io::Result<()> {
    if count {
        write!(out, "{:4} ", repeats + 1)?;
    }
    out.write_all(line)?;
    out.flush()
}

pub fn uniq_stream<R: Read, W: Write>(
    reader: R,
    out: &mut W,
    opts: UniqOptions,
) -> io::Result<()> {
    let mut br = BufReader::new(reader);
    let mut prevline = Vec::new();
    if br.read_until(b'\n', &mut prevline)? == 0 {
        return Ok(());
    }

    let simple_mode = !opts.count
        && opts.all_repeated == AllRepeated::None
        && !opts.repeated
        && !opts.unique;

    if simple_mode {
        show_line(out, &prevline, 0, false)?;
    }

    let mut prev_key = key_for_line(&prevline, opts);
    let mut repeats: u64 = 0;
    let mut thisline = Vec::new();

    loop {
        thisline.clear();
        if br.read_until(b'\n', &mut thisline)? == 0 {
            break;
        }
        let this_key = key_for_line(&thisline, opts);
        if this_key != prev_key {
            if opts.all_repeated == AllRepeated::Separate && repeats > 0 {
                out.write_all(b"\n")?;
            }
            if simple_mode {
                show_line(out, &thisline, 0, false)?;
            } else if opts.all_repeated == AllRepeated::None
                && (!opts.repeated || (opts.count && repeats > 0))
                && (!opts.unique || repeats == 0)
            {
                show_line(out, &prevline, repeats, opts.count)?;
            }
            std::mem::swap(&mut prevline, &mut thisline);
            prev_key = this_key;
            repeats = 0;
        } else {
            if opts.all_repeated != AllRepeated::None {
                if repeats == 0 {
                    if opts.all_repeated == AllRepeated::Prepend {
                        out.write_all(b"\n")?;
                    }
                    show_line(out, &prevline, repeats, opts.count)?;
                }
            } else if opts.repeated && !opts.count && repeats == 0 {
                show_line(out, &prevline, repeats, false)?;
            }
            repeats += 1;
            if opts.all_repeated != AllRepeated::None {
                show_line(out, &thisline, repeats, opts.count)?;
            }
        }
    }

    if !simple_mode
        && opts.all_repeated == AllRepeated::None
        && (!opts.repeated || (opts.count && repeats > 0))
        && (!opts.unique || repeats == 0)
    {
        show_line(out, &prevline, repeats, opts.count)?;
    }

    out.flush()
}

fn uniq_json_stream<R: Read, W: Write>(
    reader: R,
    out: &mut W,
    opts: UniqOptions,
) -> io::Result<()> {
    let mut br = BufReader::new(reader);
    let mut groups: Vec<(u64, String)> = Vec::new();
    let mut prevline = Vec::new();
    if br.read_until(b'\n', &mut prevline)? > 0 {
        let mut prev_key = key_for_line(&prevline, opts);
        let mut count: u64 = 1;
        let mut thisline = Vec::new();
        loop {
            thisline.clear();
            if br.read_until(b'\n', &mut thisline)? == 0 {
                break;
            }
            let this_key = key_for_line(&thisline, opts);
            if this_key == prev_key {
                count += 1;
            } else {
                let include = (!opts.repeated || count > 1) && (!opts.unique || count == 1);
                if include {
                    let trimmed = prevline.strip_suffix(b"\n").unwrap_or(&prevline);
                    groups.push((count, String::from_utf8_lossy(trimmed).into_owned()));
                }
                std::mem::swap(&mut prevline, &mut thisline);
                prev_key = this_key;
                count = 1;
            }
        }
        let include = (!opts.repeated || count > 1) && (!opts.unique || count == 1);
        if include {
            let trimmed = prevline.strip_suffix(b"\n").unwrap_or(&prevline);
            groups.push((count, String::from_utf8_lossy(trimmed).into_owned()));
        }
    }

    write!(out, "[")?;
    for (idx, (cnt, line)) in groups.iter().enumerate() {
        if idx > 0 {
            write!(out, ",")?;
        }
        write!(out, "{{\"count\":{cnt},\"line\":{}}}", json_quote(line))?;
    }
    writeln!(out, "]")?;
    out.flush()
}

pub fn run(args: &[OsString]) -> CmdResult {
    let (opts, input, output) = match parse_args(args) {
        Ok(parsed) => parsed,
        Err(ParseError::Usage) => {
            eprintln!("usage: uniq [-cdiu] [-D[septype]] [-f fields] [-s chars] [input [output]]");
            return ExitCode::FAILURE;
        }
        Err(ParseError::BadFields(s)) => {
            eprintln!("uniq: field skip value is invalid: {s}");
            return ExitCode::FAILURE;
        }
        Err(ParseError::BadChars(s)) => {
            eprintln!("uniq: character skip value is invalid: {s}");
            return ExitCode::FAILURE;
        }
    };

    if opts.help {
        print_help();
        return ExitCode::SUCCESS;
    }

    let reader: Box<dyn Read> = match input {
        Some(ref p) if p != "-" => match File::open(Path::new(p)) {
            Ok(f) => Box::new(f),
            Err(e) => {
                eprintln!("uniq: {}: {e}", Path::new(p).display());
                return ExitCode::FAILURE;
            }
        },
        _ => Box::new(io::stdin()),
    };

    let mut writer: Box<dyn Write> = match output {
        Some(ref p) => match File::create(Path::new(p)) {
            Ok(f) => Box::new(BufWriter::new(f)),
            Err(e) => {
                eprintln!("uniq: {}: {e}", Path::new(p).display());
                return ExitCode::FAILURE;
            }
        },
        None => Box::new(BufWriter::new(io::stdout())),
    };

    if let Err(e) = robust_core::enter_sandbox() {
        eprintln!("uniq: capsicum: {e}");
        return ExitCode::FAILURE;
    }

    let res = if opts.json {
        uniq_json_stream(reader, &mut writer, opts)
    } else {
        uniq_stream(reader, &mut writer, opts)
    };
    if let Err(e) = res {
        let out_name = output
            .as_ref()
            .map(|p| Path::new(p).display().to_string())
            .unwrap_or_else(|| "stdout".to_string());
        eprintln!("uniq: {out_name}: {e}");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval(opts: UniqOptions, input: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        uniq_stream(input, &mut out, opts).unwrap();
        out
    }

    #[test]
    fn basic_count_repeated_unique() {
        let inp = b"a\na\nb\nc\nc\nc\n";
        assert_eq!(eval(UniqOptions::default(), inp), b"a\nb\nc\n");
        assert_eq!(
            eval(UniqOptions { count: true, ..Default::default() }, inp),
            b"   2 a\n   1 b\n   3 c\n"
        );
        assert_eq!(
            eval(UniqOptions { repeated: true, ..Default::default() }, inp),
            b"a\nc\n"
        );
        assert_eq!(
            eval(UniqOptions { unique: true, ..Default::default() }, inp),
            b"b\n"
        );
    }

    #[test]
    fn skip_fields_chars_and_case() {
        let inp = b"1 Foo\n2 foo\n3 bar\n";
        let opts = UniqOptions {
            skip_fields: 1,
            ignore_case: true,
            ..Default::default()
        };
        assert_eq!(eval(opts, inp), b"1 Foo\n3 bar\n");
    }
}
