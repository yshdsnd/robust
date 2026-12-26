use std::ffi::OsString;
use std::io::{self, BufWriter, Write};
use std::process::ExitCode;

use robust_core::CmdResult;

fn parse_escape(bytes: &[u8], i: &mut usize, percent_b: bool) -> (Vec<u8>, bool) {
    if *i >= bytes.len() {
        return (vec![b'\\'], false);
    }
    let ch = bytes[*i];
    *i += 1;
    match ch {
        b'a' => (vec![0x07], false),
        b'b' => (vec![0x08], false),
        b'c' if percent_b => (Vec::new(), true),
        b'e' => (vec![0x1b], false),
        b'f' => (vec![0x0c], false),
        b'n' => (vec![b'\n'], false),
        b'r' => (vec![b'\r'], false),
        b't' => (vec![b'\t'], false),
        b'v' => (vec![0x0b], false),
        b'\\' => (vec![b'\\'], false),
        b'"' => (vec![b'"'], false),
        b'\'' => (vec![b'\''], false),
        b'0'..=b'7' => {
            let mut val: u32 = 0;
            let mut digits = 0;
            if percent_b && ch == b'0' {
                // In %b, \0NNN allows up to 3 octal digits after leading 0
                while *i < bytes.len() && digits < 3 && (b'0'..=b'7').contains(&bytes[*i]) {
                    val = val * 8 + (bytes[*i] - b'0') as u32;
                    *i += 1;
                    digits += 1;
                }
            } else {
                val = (ch - b'0') as u32;
                digits = 1;
                while *i < bytes.len() && digits < 3 && (b'0'..=b'7').contains(&bytes[*i]) {
                    val = val * 8 + (bytes[*i] - b'0') as u32;
                    *i += 1;
                    digits += 1;
                }
            }
            (vec![(val & 0xff) as u8], false)
        }
        b'x' => {
            let mut val: u32 = 0;
            let mut count = 0;
            while *i < bytes.len() && count < 2 && bytes[*i].is_ascii_hexdigit() {
                let d = match bytes[*i] {
                    b'0'..=b'9' => (bytes[*i] - b'0') as u32,
                    b'a'..=b'f' => (bytes[*i] - b'a' + 10) as u32,
                    b'A'..=b'F' => (bytes[*i] - b'A' + 10) as u32,
                    _ => 0,
                };
                val = val * 16 + d;
                *i += 1;
                count += 1;
            }
            if count == 0 {
                (vec![b'\\', b'x'], false)
            } else {
                (vec![(val & 0xff) as u8], false)
            }
        }
        other => (vec![b'\\', other], false),
    }
}

fn expand_percent_b(s: &[u8]) -> (Vec<u8>, bool) {
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if s[i] == b'\\' {
            i += 1;
            let (esc, stop) = parse_escape(s, &mut i, true);
            out.extend_from_slice(&esc);
            if stop {
                return (out, true);
            }
        } else {
            out.push(s[i]);
            i += 1;
        }
    }
    (out, false)
}

fn parse_signed(arg: Option<&str>, had_err: &mut bool) -> i64 {
    let Some(s) = arg else {
        return 0;
    };
    if s.is_empty() {
        return 0;
    }
    if (s.starts_with('\'') || s.starts_with('"')) && s.len() >= 2 {
        return s[1..].chars().next().map(|c| c as i64).unwrap_or(0);
    }
    let trimmed = s.trim();
    if let Some(hex) = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X")) {
        return i64::from_str_radix(hex, 16).unwrap_or_else(|_| {
            eprintln!("printf: {s}: illegal number");
            *had_err = true;
            0
        });
    }
    if trimmed.starts_with('0') && trimmed.len() > 1 && trimmed[1..].bytes().all(|b| (b'0'..=b'7').contains(&b)) {
        return i64::from_str_radix(&trimmed[1..], 8).unwrap_or(0);
    }
    trimmed.parse::<i64>().unwrap_or_else(|_| {
        eprintln!("printf: {s}: illegal number");
        *had_err = true;
        0
    })
}

fn parse_unsigned(arg: Option<&str>, had_err: &mut bool) -> u64 {
    let Some(s) = arg else {
        return 0;
    };
    if s.is_empty() {
        return 0;
    }
    if (s.starts_with('\'') || s.starts_with('"')) && s.len() >= 2 {
        return s[1..].chars().next().map(|c| c as u64).unwrap_or(0);
    }
    let trimmed = s.trim();
    if trimmed.starts_with('-') {
        return parse_signed(Some(s), had_err) as u64;
    }
    if let Some(hex) = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X")) {
        return u64::from_str_radix(hex, 16).unwrap_or_else(|_| {
            eprintln!("printf: {s}: illegal number");
            *had_err = true;
            0
        });
    }
    if trimmed.starts_with('0') && trimmed.len() > 1 && trimmed[1..].bytes().all(|b| (b'0'..=b'7').contains(&b)) {
        return u64::from_str_radix(&trimmed[1..], 8).unwrap_or(0);
    }
    trimmed.parse::<u64>().unwrap_or_else(|_| {
        eprintln!("printf: {s}: illegal number");
        *had_err = true;
        0
    })
}

fn parse_float(arg: Option<&str>, had_err: &mut bool) -> f64 {
    let Some(s) = arg else {
        return 0.0;
    };
    if s.is_empty() {
        return 0.0;
    }
    if (s.starts_with('\'') || s.starts_with('"')) && s.len() >= 2 {
        return s[1..].chars().next().map(|c| c as u32 as f64).unwrap_or(0.0);
    }
    s.trim().parse::<f64>().unwrap_or_else(|_| {
        eprintln!("printf: {s}: illegal number");
        *had_err = true;
        0.0
    })
}

fn pad_and_write<W: Write>(
    out: &mut W,
    prefix: &str,
    body: &str,
    width: usize,
    left: bool,
    zero: bool,
) -> io::Result<()> {
    let total_len = prefix.len() + body.len();
    if total_len >= width {
        out.write_all(prefix.as_bytes())?;
        out.write_all(body.as_bytes())?;
        return Ok(());
    }
    let pad = width - total_len;
    if left {
        out.write_all(prefix.as_bytes())?;
        out.write_all(body.as_bytes())?;
        for _ in 0..pad {
            out.write_all(b" ")?;
        }
    } else if zero {
        out.write_all(prefix.as_bytes())?;
        for _ in 0..pad {
            out.write_all(b"0")?;
        }
        out.write_all(body.as_bytes())?;
    } else {
        for _ in 0..pad {
            out.write_all(b" ")?;
        }
        out.write_all(prefix.as_bytes())?;
        out.write_all(body.as_bytes())?;
    }
    Ok(())
}

pub fn format_printf<W: Write>(fmt: &str, args: &[String], out: &mut W) -> io::Result<bool> {
    let bytes = fmt.as_bytes();
    let mut arg_idx = 0usize;
    let mut had_err = false;

    loop {
        let start_arg_idx = arg_idx;
        let mut i = 0;
        let mut stop_all = false;

        while i < bytes.len() {
            if bytes[i] == b'\\' {
                i += 1;
                let (esc, _) = parse_escape(bytes, &mut i, false);
                out.write_all(&esc)?;
                continue;
            }
            if bytes[i] != b'%' {
                out.write_all(&[bytes[i]])?;
                i += 1;
                continue;
            }
            i += 1;
            if i >= bytes.len() {
                break;
            }
            if bytes[i] == b'%' {
                out.write_all(b"%")?;
                i += 1;
                continue;
            }

            // Parse flags
            let mut left = false;
            let mut plus = false;
            let mut space = false;
            let mut alt = false;
            let mut zero = false;
            while i < bytes.len() {
                match bytes[i] {
                    b'-' => left = true,
                    b'+' => plus = true,
                    b' ' => space = true,
                    b'#' => alt = true,
                    b'0' => zero = true,
                    _ => break,
                }
                i += 1;
            }

            // Parse width
            let mut width: usize = 0;
            if i < bytes.len() && bytes[i] == b'*' {
                i += 1;
                let w = parse_signed(args.get(arg_idx).map(String::as_str), &mut had_err);
                arg_idx += 1;
                if w < 0 {
                    left = true;
                    width = (-w) as usize;
                } else {
                    width = w as usize;
                }
            } else {
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    width = width * 10 + (bytes[i] - b'0') as usize;
                    i += 1;
                }
            }

            // Parse precision
            let mut prec: Option<usize> = None;
            if i < bytes.len() && bytes[i] == b'.' {
                i += 1;
                if i < bytes.len() && bytes[i] == b'*' {
                    i += 1;
                    let p = parse_signed(args.get(arg_idx).map(String::as_str), &mut had_err);
                    arg_idx += 1;
                    if p >= 0 {
                        prec = Some(p as usize);
                    }
                } else {
                    let mut p = 0usize;
                    while i < bytes.len() && bytes[i].is_ascii_digit() {
                        p = p * 10 + (bytes[i] - b'0') as usize;
                        i += 1;
                    }
                    prec = Some(p);
                }
            }

            if i >= bytes.len() {
                break;
            }
            let spec = bytes[i];
            i += 1;

            let next_arg = args.get(arg_idx).map(String::as_str);
            arg_idx += 1;

            match spec {
                b's' => {
                    let s = next_arg.unwrap_or("");
                    let slice = match prec {
                        Some(p) if p < s.len() => &s.as_bytes()[..p],
                        _ => s.as_bytes(),
                    };
                    let body = String::from_utf8_lossy(slice);
                    pad_and_write(out, "", &body, width, left, false)?;
                }
                b'b' => {
                    let s = next_arg.unwrap_or("");
                    let (expanded, stop) = expand_percent_b(s.as_bytes());
                    let slice = match prec {
                        Some(p) if p < expanded.len() => &expanded[..p],
                        _ => &expanded[..],
                    };
                    if slice.len() < width {
                        let pad = width - slice.len();
                        if left {
                            out.write_all(slice)?;
                            for _ in 0..pad {
                                out.write_all(b" ")?;
                            }
                        } else {
                            for _ in 0..pad {
                                out.write_all(b" ")?;
                            }
                            out.write_all(slice)?;
                        }
                    } else {
                        out.write_all(slice)?;
                    }
                    if stop {
                        stop_all = true;
                        break;
                    }
                }
                b'c' => {
                    let b = next_arg.and_then(|s| s.as_bytes().first().copied()).unwrap_or(0);
                    if width > 1 {
                        let pad = width - 1;
                        if left {
                            out.write_all(&[b])?;
                            for _ in 0..pad {
                                out.write_all(b" ")?;
                            }
                        } else {
                            for _ in 0..pad {
                                out.write_all(b" ")?;
                            }
                            out.write_all(&[b])?;
                        }
                    } else {
                        out.write_all(&[b])?;
                    }
                }
                b'd' | b'i' => {
                    let v = parse_signed(next_arg, &mut had_err);
                    let prefix = if v < 0 {
                        "-"
                    } else if plus {
                        "+"
                    } else if space {
                        " "
                    } else {
                        ""
                    };
                    let abs = v.unsigned_abs();
                    let mut body = if prec == Some(0) && abs == 0 {
                        String::new()
                    } else {
                        abs.to_string()
                    };
                    if let Some(p) = prec {
                        if body.len() < p {
                            body = format!("{}{body}", "0".repeat(p - body.len()));
                        }
                    }
                    pad_and_write(out, prefix, &body, width, left, zero && prec.is_none())?;
                }
                b'u' | b'o' | b'x' | b'X' => {
                    let v = parse_unsigned(next_arg, &mut had_err);
                    let mut body = if prec == Some(0) && v == 0 {
                        String::new()
                    } else {
                        match spec {
                            b'u' => format!("{v}"),
                            b'o' => format!("{v:o}"),
                            b'x' => format!("{v:x}"),
                            b'X' => format!("{v:X}"),
                            _ => unreachable!(),
                        }
                    };
                    if let Some(p) = prec {
                        if body.len() < p {
                            body = format!("{}{body}", "0".repeat(p - body.len()));
                        }
                    }
                    let prefix = if alt && v != 0 {
                        match spec {
                            b'o' if !body.starts_with('0') => "0",
                            b'x' => "0x",
                            b'X' => "0X",
                            _ => "",
                        }
                    } else if alt && spec == b'o' && body.is_empty() {
                        "0"
                    } else {
                        ""
                    };
                    pad_and_write(out, prefix, &body, width, left, zero && prec.is_none())?;
                }
                b'f' | b'F' | b'e' | b'E' | b'g' | b'G' => {
                    let v = parse_float(next_arg, &mut had_err);
                    let p = prec.unwrap_or(6);
                    let prefix = if v.is_sign_negative() {
                        "-"
                    } else if plus {
                        "+"
                    } else if space {
                        " "
                    } else {
                        ""
                    };
                    let av = v.abs();
                    let body = match spec {
                        b'f' | b'F' => format!("{av:.p$}"),
                        b'e' => format!("{av:.p$e}"),
                        b'E' => format!("{av:.p$E}"),
                        b'g' | b'G' => {
                            let s = format!("{av:.p$}");
                            if s.contains('.') && !alt {
                                s.trim_end_matches('0').trim_end_matches('.').to_string()
                            } else {
                                s
                            }
                        }
                        _ => unreachable!(),
                    };
                    pad_and_write(out, prefix, &body, width, left, zero)?;
                }
                other => {
                    eprintln!("printf: %{}: invalid directive", other as char);
                    had_err = true;
                }
            }
        }

        if stop_all || arg_idx >= args.len() || arg_idx == start_arg_idx {
            break;
        }
    }

    out.flush()?;
    Ok(had_err)
}

pub fn run(args: &[OsString]) -> CmdResult {
    let mut start = 0;
    if let Some(first) = args.first() {
        let s = first.to_string_lossy();
        if s == "--" {
            start = 1;
        } else if s.starts_with('-') && s.len() > 1 {
            eprintln!(
                "printf: illegal option -- {}",
                s.chars().nth(1).unwrap_or('?')
            );
            eprintln!("usage: printf format [arguments ...]");
            return ExitCode::FAILURE;
        }
    }

    if start >= args.len() {
        eprintln!("usage: printf format [arguments ...]");
        return ExitCode::FAILURE;
    }

    let fmt = args[start].to_string_lossy().into_owned();
    let rest: Vec<String> = args[start + 1..]
        .iter()
        .map(|s| s.to_string_lossy().into_owned())
        .collect();

    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());
    match format_printf(&fmt, &rest, &mut out) {
        Ok(false) => ExitCode::SUCCESS,
        Ok(true) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("printf: stdout: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval(fmt: &str, args: &[&str]) -> String {
        let a: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let mut out = Vec::new();
        format_printf(fmt, &a, &mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn formats_strings_ints_escapes_and_reuse() {
        assert_eq!(eval("%s=%04d\n", &["x", "7"]), "x=0007\n");
        assert_eq!(eval("%s,", &["a", "b", "c"]), "a,b,c,");
        assert_eq!(eval("%x %#X", &["255", "255"]), "ff 0XFF");
        assert_eq!(eval("%b", &["a\\nb\\cignored"]), "a\nb");
        assert_eq!(eval("%d", &["'A"]), "65");
    }
}
