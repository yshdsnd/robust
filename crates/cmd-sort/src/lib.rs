use std::cmp::Ordering;
use std::collections::hash_map::DefaultHasher;
use std::ffi::OsString;
use std::fs::{self, File};
use std::hash::{Hash, Hasher};
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::process::ExitCode;

use robust_core::enter_sandbox;

#[derive(Debug, Clone, Copy, Default)]
struct SortFlags {
    ignore_leading_blanks: bool, // -b
    dict_order: bool,            // -d
    ignore_case: bool,           // -f
    general_numeric: bool,       // -g
    human_numeric: bool,         // -h
    ignore_nonprint: bool,       // -i
    month_sort: bool,            // -M
    numeric: bool,               // -n
    random: bool,                // -R
    reverse: bool,               // -r
    version: bool,               // -V
}

impl SortFlags {
    fn has_any_order(&self) -> bool {
        self.ignore_leading_blanks
            || self.dict_order
            || self.ignore_case
            || self.general_numeric
            || self.human_numeric
            || self.ignore_nonprint
            || self.month_sort
            || self.numeric
            || self.random
            || self.reverse
            || self.version
    }
}

#[derive(Debug, Clone)]
struct KeySpec {
    start_field: usize,          // 1-based
    start_char: Option<usize>,   // 1-based
    end_field: Option<usize>,    // 1-based
    end_char: Option<usize>,     // 1-based
    flags: SortFlags,
}

fn print_help() {
    println!("usage: sort [-bCcdfghiMmnoRrsuVz] [-k keydef] [-o output] [-t sep] [file ...]");
}

fn usage() -> ExitCode {
    eprintln!("usage: sort [-bCcdfghiMmnoRrsuVz] [-k keydef] [-o output] [-t sep] [file ...]");
    ExitCode::from(2)
}

fn parse_key_pos(s: &str, flags: &mut SortFlags) -> Result<(usize, Option<usize>), String> {
    let mut num_end = 0;
    let bytes = s.as_bytes();
    while num_end < bytes.len() && (bytes[num_end].is_ascii_digit() || bytes[num_end] == b'.') {
        num_end += 1;
    }
    let pos_str = &s[..num_end];
    let mod_str = &s[num_end..];
    for ch in mod_str.bytes() {
        match ch {
            b'b' => flags.ignore_leading_blanks = true,
            b'd' => flags.dict_order = true,
            b'f' => flags.ignore_case = true,
            b'g' => flags.general_numeric = true,
            b'h' => flags.human_numeric = true,
            b'i' => flags.ignore_nonprint = true,
            b'M' => flags.month_sort = true,
            b'n' => flags.numeric = true,
            b'R' => flags.random = true,
            b'r' => flags.reverse = true,
            b'V' => flags.version = true,
            other => {
                eprintln!("sort: illegal option -- {}", other as char);
                return Err(format!("invalid key modifier `{}` in `{s}'", ch as char))
            }
        }
    }
    let (f_str, c_opt) = match pos_str.split_once('.') {
        Some((f, c)) => (f, Some(c.parse::<usize>().map_err(|_| format!("invalid key: {s}"))?)),
        None => (pos_str, None),
    };
    let field: usize = f_str.parse().map_err(|_| format!("invalid key: {s}"))?;
    if field == 0 {
        return Err(format!("field number must be >= 1: {s}"));
    }
    Ok((field, c_opt))
}

fn parse_key_spec(s: &str) -> Result<KeySpec, String> {
    let mut flags = SortFlags::default();
    let (start_s, end_opt) = match s.split_once(',') {
        Some((a, b)) => (a, Some(b)),
        None => (s, None),
    };
    let (start_field, start_char) = parse_key_pos(start_s, &mut flags)?;
    let (end_field, end_char) = if let Some(es) = end_opt {
        let (ef, ec) = parse_key_pos(es, &mut flags)?;
        (Some(ef), ec)
    } else {
        (None, None)
    };
    Ok(KeySpec {
        start_field,
        start_char,
        end_field,
        end_char,
        flags,
    })
}

fn extract_key<'a>(line: &'a str, key: &KeySpec, sep: Option<char>) -> &'a str {
    let spans: Vec<(usize, usize)> = if let Some(ch) = sep {
        let mut v = Vec::new();
        let mut start = 0;
        for (idx, c) in line.char_indices() {
            if c == ch {
                v.push((start, idx));
                start = idx + c.len_utf8();
            }
        }
        v.push((start, line.len()));
        v
    } else {
        // Default whitespace-delimited fields (each field includes leading blanks per POSIX)
        let mut v = Vec::new();
        let bytes = line.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            let f_start = i;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i == bytes.len() {
                break;
            }
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            v.push((f_start, i));
        }
        v
    };

    if key.start_field > spans.len() {
        return "";
    }
    let (mut s_byte, _) = spans[key.start_field - 1];
    if key.flags.ignore_leading_blanks || sep.is_none() {
        let slice = &line[s_byte..];
        let trimmed = slice.trim_start();
        s_byte = line.len() - trimmed.len();
    }
    if let Some(sc) = key.start_char {
        if sc > 1 {
            s_byte = line[s_byte..]
                .char_indices()
                .nth(sc - 1)
                .map(|(off, _)| s_byte + off)
                .unwrap_or(line.len());
        }
    }

    let e_byte = if let Some(ef) = key.end_field {
        if ef > spans.len() {
            line.len()
        } else {
            let (ef_start, ef_end) = spans[ef - 1];
            if let Some(ec) = key.end_char {
                if ec == 0 {
                    ef_end
                } else {
                    line[ef_start..]
                        .char_indices()
                        .nth(ec)
                        .map(|(off, _)| (ef_start + off).min(ef_end))
                        .unwrap_or(ef_end)
                }
            } else {
                ef_end
            }
        }
    } else {
        line.len()
    };

    if s_byte >= e_byte {
        ""
    } else {
        &line[s_byte..e_byte]
    }
}

fn parse_leading_number(s: &str) -> f64 {
    let trimmed = s.trim_start();
    let bytes = trimmed.as_bytes();
    let mut i = 0;
    if i < bytes.len() && matches!(bytes[i], b'+' | b'-') {
        i += 1;
    }
    let mut seen_dot = false;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            i += 1;
        } else if bytes[i] == b'.' && !seen_dot {
            seen_dot = true;
            i += 1;
        } else {
            break;
        }
    }
    trimmed[..i].parse::<f64>().unwrap_or(0.0)
}

fn parse_human_number(s: &str) -> f64 {
    let trimmed = s.trim_start();
    let bytes = trimmed.as_bytes();
    let mut i = 0;
    if i < bytes.len() && matches!(bytes[i], b'+' | b'-') {
        i += 1;
    }
    let mut seen_dot = false;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            i += 1;
        } else if bytes[i] == b'.' && !seen_dot {
            seen_dot = true;
            i += 1;
        } else {
            break;
        }
    }
    let base: f64 = trimmed[..i].parse().unwrap_or(0.0);
    let mult = match bytes.get(i).copied() {
        Some(b'k' | b'K') => 1024.0,
        Some(b'm' | b'M') => 1024.0_f64.powi(2),
        Some(b'g' | b'G') => 1024.0_f64.powi(3),
        Some(b't' | b'T') => 1024.0_f64.powi(4),
        Some(b'p' | b'P') => 1024.0_f64.powi(5),
        Some(b'e' | b'E') => 1024.0_f64.powi(6),
        _ => 1.0,
    };
    base * mult
}

fn parse_month(s: &str) -> u8 {
    let prefix: String = s.trim_start().chars().take(3).collect::<String>().to_ascii_uppercase();
    match prefix.as_str() {
        "JAN" => 1,
        "FEB" => 2,
        "MAR" => 3,
        "APR" => 4,
        "MAY" => 5,
        "JUN" => 6,
        "JUL" => 7,
        "AUG" => 8,
        "SEP" => 9,
        "OCT" => 10,
        "NOV" => 11,
        "DEC" => 12,
        _ => 0,
    }
}

fn cmp_version(a: &str, b: &str) -> Ordering {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    let (mut i, mut j) = (0, 0);
    while i < ab.len() && j < bb.len() {
        if ab[i].is_ascii_digit() && bb[j].is_ascii_digit() {
            let si = i;
            while i < ab.len() && ab[i].is_ascii_digit() {
                i += 1;
            }
            let sj = j;
            while j < bb.len() && bb[j].is_ascii_digit() {
                j += 1;
            }
            let na = std::str::from_utf8(&ab[si..i]).unwrap().trim_start_matches('0');
            let nb = std::str::from_utf8(&bb[sj..j]).unwrap().trim_start_matches('0');
            let ord = na.len().cmp(&nb.len()).then_with(|| na.cmp(nb));
            if ord != Ordering::Equal {
                return ord;
            }
        } else {
            let ord = ab[i].cmp(&bb[j]);
            if ord != Ordering::Equal {
                return ord;
            }
            i += 1;
            j += 1;
        }
    }
    ab.len().cmp(&bb.len())
}

fn cmp_slice(a: &str, b: &str, flags: &SortFlags, seed: u64) -> Ordering {
    let sa = if flags.ignore_leading_blanks { a.trim_start() } else { a };
    let sb = if flags.ignore_leading_blanks { b.trim_start() } else { b };

    let ord = if flags.numeric {
        let na = parse_leading_number(sa);
        let nb = parse_leading_number(sb);
        na.total_cmp(&nb)
    } else if flags.general_numeric {
        let na = sa.trim_start().parse::<f64>().unwrap_or(f64::NEG_INFINITY);
        let nb = sb.trim_start().parse::<f64>().unwrap_or(f64::NEG_INFINITY);
        na.total_cmp(&nb)
    } else if flags.human_numeric {
        parse_human_number(sa).total_cmp(&parse_human_number(sb))
    } else if flags.month_sort {
        parse_month(sa).cmp(&parse_month(sb))
    } else if flags.version {
        cmp_version(sa, sb)
    } else if flags.random {
        let hash_of = |s: &str| {
            let mut h = DefaultHasher::new();
            seed.hash(&mut h);
            s.hash(&mut h);
            h.finish()
        };
        hash_of(sa).cmp(&hash_of(sb))
    } else if flags.dict_order || flags.ignore_nonprint || flags.ignore_case {
        let filter = |s: &str| -> String {
            s.chars()
                .filter(|c| {
                    if flags.dict_order {
                        c.is_alphanumeric() || c.is_whitespace()
                    } else if flags.ignore_nonprint {
                        !c.is_control()
                    } else {
                        true
                    }
                })
                .map(|c| if flags.ignore_case { c.to_ascii_uppercase() } else { c })
                .collect()
        };
        filter(sa).cmp(&filter(sb))
    } else {
        sa.cmp(sb)
    };

    if flags.reverse {
        ord.reverse()
    } else {
        ord
    }
}

fn compare_lines(
    a: &str,
    b: &str,
    keys: &[KeySpec],
    global: &SortFlags,
    sep: Option<char>,
    stable: bool,
    seed: u64,
) -> Ordering {
    if keys.is_empty() {
        return cmp_slice(a, b, global, seed);
    }
    for k in keys {
        let ka = extract_key(a, k, sep);
        let kb = extract_key(b, k, sep);
        let eff = if k.flags.has_any_order() { &k.flags } else { global };
        let ord = cmp_slice(ka, kb, eff, seed);
        if ord != Ordering::Equal {
            return ord;
        }
    }
    if stable {
        Ordering::Equal
    } else if global.reverse {
        b.cmp(a)
    } else {
        a.cmp(b)
    }
}

fn read_records<R: BufRead>(mut r: R, zero_term: bool) -> io::Result<Vec<String>> {
    let delim = if zero_term { b'\0' } else { b'\n' };
    let mut out = Vec::new();
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let n = r.read_until(delim, &mut buf)?;
        if n == 0 {
            break;
        }
        if buf.last() == Some(&delim) {
            buf.pop();
        }
        out.push(String::from_utf8_lossy(&buf).into_owned());
    }
    Ok(out)
}

pub fn run(args: &[OsString]) -> ExitCode {
    let mut global = SortFlags::default();
    let mut unique = false;        // -u
    let mut stable = false;        // -s
    let mut check_only = false;    // -c
    let mut check_quiet = false;   // -C
    let mut zero_term = false;     // -z
    let mut sep: Option<char> = None; // -t
    let mut out_file: Option<PathBuf> = None; // -o
    let mut keys: Vec<KeySpec> = Vec::new();
    let mut files: Vec<PathBuf> = Vec::new();

    let mut i = 0;
    let mut parsing = true;
    while i < args.len() {
        if parsing {
            let b = args[i].as_bytes();
            if b == b"--" {
                parsing = false;
                i += 1;
                continue;
            }
            if b == b"--help" {
                print_help();
                return ExitCode::SUCCESS;
            }
            if b.len() > 1 && b[0] == b'-' {
                let mut j = 1;
                while j < b.len() {
                    match b[j] {
                        b'b' => global.ignore_leading_blanks = true,
                        b'c' => check_only = true,
                        b'C' => {
                            check_only = true;
                            check_quiet = true;
                        }
                        b'd' => global.dict_order = true,
                        b'f' => global.ignore_case = true,
                        b'g' => global.general_numeric = true,
                        b'h' => global.human_numeric = true,
                        b'i' => global.ignore_nonprint = true,
                        b'M' => global.month_sort = true,
                        b'm' => {} // merge handled naturally by reading all inputs
                        b'n' => global.numeric = true,
                        b'R' => global.random = true,
                        b'r' => global.reverse = true,
                        b's' => stable = true,
                        b'u' => unique = true,
                        b'V' => global.version = true,
                        b'z' => zero_term = true,
                        b'k' | b'o' | b't' => {
                            let opt = b[j];
                            let val = if j + 1 < b.len() {
                                String::from_utf8_lossy(&b[j + 1..]).into_owned()
                            } else if i + 1 < args.len() {
                                i += 1;
                                args[i].to_string_lossy().into_owned()
                            } else {
                                return usage();
                            };
                            match opt {
                                b'k' => match parse_key_spec(&val) {
                                    Ok(k) => keys.push(k),
                                    Err(e) => {
                                        eprintln!("sort: {e}");
                                        return ExitCode::from(2);
                                    }
                                },
                                b'o' => out_file = Some(PathBuf::from(val)),
                                b't' => {
                                    let mut chars = val.chars();
                                    let Some(ch) = chars.next() else {
                                        eprintln!("sort: empty tab");
                                        return ExitCode::from(2);
                                    };
                                    if chars.next().is_some() {
                                        eprintln!("sort: multi-character tab `{val}'");
                                        return ExitCode::from(2);
                                    }
                                    sep = Some(ch);
                                }
                                _ => unreachable!(),
                            }
                            break;
                        }
                        other => {
                            eprintln!("sort: illegal option -- {}", other as char);
                            return usage()
                        }
                    }
                    j += 1;
                }
                i += 1;
                continue;
            }
            parsing = false;
        }
        files.push(PathBuf::from(&args[i]));
        i += 1;
    }

    if files.is_empty() && out_file.is_none() {
        let _ = enter_sandbox();
    }

    let mut lines = Vec::new();
    if files.is_empty() {
        match read_records(BufReader::new(io::stdin().lock()), zero_term) {
            Ok(v) => lines = v,
            Err(e) => {
                eprintln!("sort: stdin: {e}");
                return ExitCode::from(2);
            }
        }
    } else {
        for p in &files {
            let res = if p.as_os_str() == "-" {
                read_records(BufReader::new(io::stdin().lock()), zero_term)
            } else {
                File::open(p).and_then(|f| read_records(BufReader::new(f), zero_term))
            };
            match res {
                Ok(mut v) => lines.append(&mut v),
                Err(e) => {
                    eprintln!("sort: {}: {e}", p.display());
                    return ExitCode::from(2);
                }
            }
        }
    }

    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x5eed);

    if check_only {
        for idx in 1..lines.len() {
            let ord = compare_lines(&lines[idx - 1], &lines[idx], &keys, &global, sep, stable, seed);
            let bad = if unique {
                ord != Ordering::Less
            } else {
                ord == Ordering::Greater
            };
            if bad {
                if !check_quiet {
                    eprintln!("sort: disorder at line {}: {}", idx + 1, lines[idx]);
                }
                return ExitCode::FAILURE;
            }
        }
        return ExitCode::SUCCESS;
    }

    lines.sort_by(|a, b| compare_lines(a, b, &keys, &global, sep, stable, seed));

    if unique {
        let mut deduped: Vec<String> = Vec::with_capacity(lines.len());
        for line in lines {
            if let Some(prev) = deduped.last() {
                if compare_lines(prev, &line, &keys, &global, sep, true, seed) == Ordering::Equal {
                    continue;
                }
            }
            deduped.push(line);
        }
        lines = deduped;
    }

    let term = if zero_term { b"\0".as_slice() } else { b"\n".as_slice() };
    let mut output_bytes = Vec::new();
    for l in &lines {
        output_bytes.extend_from_slice(l.as_bytes());
        output_bytes.extend_from_slice(term);
    }

    if let Some(ref out_p) = out_file {
        if let Err(e) = fs::write(out_p, &output_bytes) {
            eprintln!("sort: {}: {e}", out_p.display());
            return ExitCode::from(2);
        }
    } else if let Err(e) = io::stdout().write_all(&output_bytes) {
        if e.kind() != io::ErrorKind::BrokenPipe {
            eprintln!("sort: stdout: {e}");
            return ExitCode::from(2);
        }
    }

    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_and_human_sort() {
        assert_eq!(cmp_version("v1.2", "v1.10"), Ordering::Less);
        assert!(parse_human_number("500K") < parse_human_number("2M"));
    }
}
