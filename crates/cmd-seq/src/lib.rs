use std::ffi::OsString;
use std::io::{self, BufWriter, Write};
use std::process::ExitCode;

use robust_core::CmdResult;

struct Options {
    format: Option<String>,
    sep: String,
    term: Option<String>,
    equalize: usize,
    first: f64,
    incr: f64,
    last: f64,
    raw_nums: Vec<String>,
}

fn is_numeric(s: &str) -> bool {
    let s = s.strip_prefix(['-', '+']).unwrap_or(s);
    if s.is_empty() {
        return false;
    }
    s.parse::<f64>().is_ok()
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('a') => out.push('\x07'),
                Some('b') => out.push('\x08'),
                Some('f') => out.push('\x0c'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('v') => out.push('\x0b'),
                Some('\\') => out.push('\\'),
                Some(c) => out.push(c),
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn decimal_places(s: &str) -> usize {
    if let Some((_, frac)) = s.split_once('.') {
        frac.bytes().take_while(u8::is_ascii_digit).count()
    } else {
        0
    }
}

fn parse_args(args: &[OsString]) -> Result<Options, Option<String>> {
    let mut format: Option<String> = None;
    let mut sep = "\n".to_string();
    let mut term: Option<String> = None;
    let mut equalize: usize = 0;
    let mut i = 0;

    while i < args.len() {
        let s = args[i].to_str().ok_or(None)?;
        if is_numeric(s) {
            break;
        }
        if s == "--" {
            i += 1;
            break;
        }
        if s == "--equal-width" {
            if format.is_none() {
                equalize += 1;
            }
            i += 1;
            continue;
        }
        if let Some(val) = s.strip_prefix("--format=") {
            format = Some(unescape(val));
            equalize = 0;
            i += 1;
            continue;
        }
        if s == "--format" {
            i += 1;
            if i >= args.len() {
                return Err(None);
            }
            format = Some(unescape(args[i].to_str().ok_or(None)?));
            equalize = 0;
            i += 1;
            continue;
        }
        if let Some(val) = s.strip_prefix("--separator=") {
            sep = unescape(val);
            i += 1;
            continue;
        }
        if s == "--separator" {
            i += 1;
            if i >= args.len() {
                return Err(None);
            }
            sep = unescape(args[i].to_str().ok_or(None)?);
            i += 1;
            continue;
        }
        if let Some(val) = s.strip_prefix("--terminator=") {
            term = Some(unescape(val));
            i += 1;
            continue;
        }
        if s == "--terminator" {
            i += 1;
            if i >= args.len() {
                return Err(None);
            }
            term = Some(unescape(args[i].to_str().ok_or(None)?));
            i += 1;
            continue;
        }

        if s.starts_with('-') && s.len() > 1 {
            let bytes = s.as_bytes();
            let mut j = 1;
            while j < bytes.len() {
                match bytes[j] {
                    b'w' => {
                        if format.is_none() {
                            equalize += 1;
                        }
                        j += 1;
                    }
                    b'f' | b's' | b't' => {
                        let flag = bytes[j];
                        let val = if j + 1 < bytes.len() {
                            &s[j + 1..]
                        } else {
                            i += 1;
                            if i >= args.len() {
                                return Err(None);
                            }
                            args[i].to_str().ok_or(None)?
                        };
                        match flag {
                            b'f' => {
                                format = Some(unescape(val));
                                equalize = 0;
                            }
                            b's' => sep = unescape(val),
                            b't' => term = Some(unescape(val)),
                            _ => unreachable!(),
                        }
                        break;
                    }
                    other => {
                        eprintln!("seq: illegal option -- {}", other as char);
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
    if rest.is_empty() || rest.len() > 3 {
        return Err(None);
    }

    let mut raw_nums = Vec::with_capacity(rest.len());
    let mut vals = Vec::with_capacity(rest.len());
    for a in rest {
        let s = a.to_str().ok_or(None)?;
        let v: f64 = s
            .parse()
            .map_err(|_| Some(format!("invalid floating point argument: {s}")))?;
        if !v.is_finite() {
            return Err(Some(format!("invalid floating point argument: {s}")));
        }
        raw_nums.push(s.to_string());
        vals.push(v);
    }

    let (first, incr, last) = match vals.len() {
        1 => {
            let last = vals[0];
            let first = 1.0;
            let incr = if first <= last { 1.0 } else { -1.0 };
            (first, incr, last)
        }
        2 => {
            let first = vals[0];
            let last = vals[1];
            let incr = if first <= last { 1.0 } else { -1.0 };
            (first, incr, last)
        }
        3 => {
            let first = vals[0];
            let incr = vals[1];
            let last = vals[2];
            if incr == 0.0 {
                let kind = if first < last { "in" } else { "de" };
                return Err(Some(format!("zero {kind}crement")));
            }
            (first, incr, last)
        }
        _ => unreachable!(),
    };

    if incr <= 0.0 && first < last {
        return Err(Some("needs positive increment".to_string()));
    }
    if incr >= 0.0 && first > last {
        return Err(Some("needs negative decrement".to_string()));
    }

    Ok(Options {
        format,
        sep,
        term,
        equalize,
        first,
        incr,
        last,
        raw_nums,
    })
}

fn format_float_spec(spec: &str, val: f64) -> Result<String, String> {
    let mut out = String::new();
    let bytes = spec.as_bytes();
    let mut i = 0;
    let mut conversions = 0usize;

    while i < bytes.len() {
        if bytes[i] != b'%' {
            out.push(bytes[i] as char);
            i += 1;
            continue;
        }
        i += 1;
        if i < bytes.len() && bytes[i] == b'%' {
            out.push('%');
            i += 1;
            continue;
        }
        conversions += 1;
        if conversions > 1 {
            return Err(format!("invalid format string: `{spec}'"));
        }
        let mut zero_pad = false;
        let mut left_align = false;
        let mut plus_sign = false;
        let mut space_sign = false;
        while i < bytes.len() {
            match bytes[i] {
                b'0' => zero_pad = true,
                b'-' => left_align = true,
                b'+' => plus_sign = true,
                b' ' => space_sign = true,
                b'#' => {}
                _ => break,
            }
            i += 1;
        }
        let mut width: usize = 0;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            width = width * 10 + (bytes[i] - b'0') as usize;
            i += 1;
        }
        let mut prec: Option<usize> = None;
        if i < bytes.len() && bytes[i] == b'.' {
            i += 1;
            let mut p: usize = 0;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                p = p * 10 + (bytes[i] - b'0') as usize;
                i += 1;
            }
            prec = Some(p);
        }
        if i >= bytes.len() {
            return Err(format!("invalid format string: `{spec}'"));
        }
        let conv = bytes[i];
        i += 1;
        let formatted = match conv {
            b'f' | b'F' => {
                let p = prec.unwrap_or(6);
                format!("{val:.p$}")
            }
            b'g' | b'G' => {
                if val.fract() == 0.0 && val.abs() < 1e15 {
                    format!("{}", val as i64)
                } else {
                    format!("{val}")
                }
            }
            b'e' => {
                let p = prec.unwrap_or(6);
                format!("{val:.p$e}")
            }
            b'E' => {
                let p = prec.unwrap_or(6);
                format!("{val:.p$E}")
            }
            other => {
                eprintln!("seq: illegal option -- {}", other as char);
                return Err(format!("invalid format string: `{spec}'"))
            }
        };
        let signed = if val >= 0.0 {
            if plus_sign {
                format!("+{formatted}")
            } else if space_sign {
                format!(" {formatted}")
            } else {
                formatted
            }
        } else {
            formatted
        };

        if signed.len() < width {
            let pad_len = width - signed.len();
            if left_align {
                out.push_str(&signed);
                for _ in 0..pad_len {
                    out.push(' ');
                }
            } else if zero_pad {
                if let Some(rest) = signed.strip_prefix(['-', '+', ' ']) {
                    out.push(signed.chars().next().unwrap());
                    for _ in 0..pad_len {
                        out.push('0');
                    }
                    out.push_str(rest);
                } else {
                    for _ in 0..pad_len {
                        out.push('0');
                    }
                    out.push_str(&signed);
                }
            } else {
                for _ in 0..pad_len {
                    out.push(' ');
                }
                out.push_str(&signed);
            }
        } else {
            out.push_str(&signed);
        }
    }

    if conversions != 1 {
        return Err(format!("invalid format string: `{spec}'"));
    }
    Ok(out)
}

fn build_default_format(opts: &Options) -> String {
    let prec = opts
        .raw_nums
        .iter()
        .map(|s| decimal_places(s))
        .max()
        .unwrap_or(0);

    if opts.equalize > 0 {
        let s_first = format!("{:.prec$}", opts.first);
        let s_last = format!("{:.prec$}", opts.last);
        let width = s_first.len().max(s_last.len());
        if opts.equalize > 1 {
            format!("% {width}.{prec}f")
        } else {
            format!("%0{width}.{prec}f")
        }
    } else if prec > 0 {
        format!("%.{prec}f")
    } else {
        "%g".to_string()
    }
}

pub fn run(args: &[OsString]) -> CmdResult {
    if let Err(e) = robust_core::enter_sandbox() {
        eprintln!("seq: capsicum: {e}");
        return ExitCode::FAILURE;
    }

    let opts = match parse_args(args) {
        Ok(o) => o,
        Err(Some(msg)) => {
            eprintln!("seq: {msg}");
            return ExitCode::FAILURE;
        }
        Err(None) => {
            eprintln!("usage: seq [-w] [-f format] [-s string] [-t string] [first [incr]] last");
            return ExitCode::FAILURE;
        }
    };

    let fmt = opts
        .format
        .clone()
        .unwrap_or_else(|| build_default_format(&opts));

    // Validate format string upfront
    if let Err(msg) = format_float_spec(&fmt, opts.first) {
        eprintln!("seq: {msg}");
        return ExitCode::FAILURE;
    }

    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());

    let mut step: u64 = 1;
    let mut cur = opts.first;
    let mut prev = cur;
    let mut printed_any = false;

    while if opts.incr > 0.0 {
        cur <= opts.last
    } else {
        cur >= opts.last
    } {
        if printed_any && out.write_all(opts.sep.as_bytes()).is_err() {
            return ExitCode::FAILURE;
        }
        let s = format_float_spec(&fmt, cur).unwrap();
        if out.write_all(s.as_bytes()).is_err() {
            return ExitCode::FAILURE;
        }
        printed_any = true;
        prev = cur;
        cur = opts.first + opts.incr * (step as f64);
        step += 1;
    }

    // Rounding-error last-value check matching FreeBSD seq.c
    let cur_s = format_float_spec(&fmt, cur).unwrap();
    let last_s = format_float_spec(&fmt, opts.last).unwrap();
    let prev_s = format_float_spec(&fmt, prev).unwrap();
    if cur_s == last_s && cur_s != prev_s {
        if printed_any && out.write_all(opts.sep.as_bytes()).is_err() {
            return ExitCode::FAILURE;
        }
        if out.write_all(last_s.as_bytes()).is_err() {
            return ExitCode::FAILURE;
        }
    }

    if let Some(ref term) = opts.term {
        let _ = out.write_all(opts.sep.as_bytes());
        let _ = out.write_all(term.as_bytes());
    }

    if out.write_all(b"\n").is_err() || out.flush().is_err() {
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_width_and_precision() {
        assert_eq!(format_float_spec("%03.0f", 5.0).unwrap(), "005");
        assert_eq!(format_float_spec("%.2f", 1.5).unwrap(), "1.50");
        assert_eq!(format_float_spec("x=%g!", 3.0).unwrap(), "x=3!");
    }
}
