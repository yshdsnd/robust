use std::cmp::Ordering;
use std::collections::hash_map::DefaultHasher;
use std::ffi::{CStr, OsString};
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

#[derive(Debug, Clone)]
struct KeySpec {
    start_field: usize,        // 1-based
    start_char: Option<usize>, // 1-based
    start_b: bool,
    end_field: Option<usize>,  // 1-based (Some(0) => before start, empty key)
    end_char: Option<usize>,   // 1-based (Some(0) => end of end_field)
    end_b: bool,
    has_own_flags: bool,
    flags: SortFlags,
}

#[derive(Debug, Default)]
struct MonthTable {
    entries: Vec<(String, u8)>,
}

impl MonthTable {
    fn from_locale() -> Self {
        let mut entries: Vec<(String, u8)> = Vec::new();
        unsafe {
            libc::setlocale(libc::LC_TIME, c"".as_ptr());
            let fmts = [c"%B", c"%OB", c"%b"];
            let mut buf = [0u8; 128];
            for m in 0..12 {
                let mut tm: libc::tm = std::mem::zeroed();
                tm.tm_mon = m;
                tm.tm_mday = 1;
                tm.tm_year = 100;
                for fmt in &fmts {
                    let n = libc::strftime(
                        buf.as_mut_ptr() as *mut libc::c_char,
                        buf.len(),
                        fmt.as_ptr(),
                        &tm,
                    );
                    if n > 0 {
                        if let Ok(s) = CStr::from_ptr(buf.as_ptr() as *const libc::c_char).to_str()
                        {
                            let up = s.trim().to_uppercase();
                            if !up.is_empty() && !entries.iter().any(|(k, _)| k == &up) {
                                entries.push((up, (m + 1) as u8));
                            }
                        }
                    }
                }
            }
        }
        // Fallback English abbreviations in case locale returned nothing
        if entries.is_empty() {
            for (idx, name) in [
                "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
            ]
            .iter()
            .enumerate()
            {
                entries.push(((*name).to_string(), (idx + 1) as u8));
            }
        }
        // Sort longest first so full/standalone names match before shorter prefixes
        entries.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
        Self { entries }
    }

    fn parse(&self, s: &[u8]) -> u8 {
        let trimmed = trim_leading_blanks(s);
        let text = String::from_utf8_lossy(trimmed);
        let up = text.to_uppercase();
        for (name, month) in &self.entries {
            if up.starts_with(name.as_str()) {
                return *month;
            }
        }
        0
    }
}

#[inline]
fn is_blank(b: u8) -> bool {
    b == b' ' || b == b'\t'
}

#[inline]
fn trim_leading_blanks(s: &[u8]) -> &[u8] {
    let mut i = 0;
    while i < s.len() && is_blank(s[i]) {
        i += 1;
    }
    &s[i..]
}

fn print_help() {
    println!(
        "usage: sort [-bCcdfghiMmnoRrsuVz] [-k keydef] [-o output] [-S size] [-T dir] [-t sep] [file ...]"
    );
}

fn usage() -> ExitCode {
    eprintln!(
        "usage: sort [-bCcdfghiMmnoRrsuVz] [-k keydef] [-o output] [-S size] [-T dir] [-t sep] [file ...]"
    );
    ExitCode::from(2)
}

fn apply_key_modifiers(mod_str: &str, flags: &mut SortFlags, pos_b: &mut bool, any_mod: &mut bool, full: &str) -> Result<(), String> {
    for ch in mod_str.bytes() {
        *any_mod = true;
        match ch {
            b'b' => *pos_b = true,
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
                return Err(format!("invalid key modifier `{}` in `{full}'", ch as char));
            }
        }
    }
    Ok(())
}

fn parse_key_pos(
    s: &str,
    flags: &mut SortFlags,
    pos_b: &mut bool,
    any_mod: &mut bool,
) -> Result<(usize, Option<usize>), String> {
    let mut num_end = 0;
    let bytes = s.as_bytes();
    while num_end < bytes.len() && (bytes[num_end].is_ascii_digit() || bytes[num_end] == b'.') {
        num_end += 1;
    }
    let pos_str = &s[..num_end];
    let mod_str = &s[num_end..];
    apply_key_modifiers(mod_str, flags, pos_b, any_mod, s)?;
    let (f_str, c_opt) = match pos_str.split_once('.') {
        Some((f, c)) => (
            f,
            Some(c.parse::<usize>().map_err(|_| format!("invalid key: {s}"))?),
        ),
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
    let mut start_b = false;
    let mut end_b = false;
    let mut has_own_flags = false;
    let (start_s, end_opt) = match s.split_once(',') {
        Some((a, b)) => (a, Some(b)),
        None => (s, None),
    };
    let (start_field, start_char) =
        parse_key_pos(start_s, &mut flags, &mut start_b, &mut has_own_flags)?;
    let (end_field, end_char) = if let Some(es) = end_opt {
        let (ef, ec) = parse_key_pos(es, &mut flags, &mut end_b, &mut has_own_flags)?;
        (Some(ef), ec)
    } else {
        (None, None)
    };
    Ok(KeySpec {
        start_field,
        start_char,
        start_b,
        end_field,
        end_char,
        end_b,
        has_own_flags,
        flags,
    })
}

fn parse_obsolete_pos(
    s: &str,
    flags: &mut SortFlags,
    pos_b: &mut bool,
    any_mod: &mut bool,
) -> Result<(usize, Option<usize>), String> {
    let mut num_end = 0;
    let bytes = s.as_bytes();
    while num_end < bytes.len() && (bytes[num_end].is_ascii_digit() || bytes[num_end] == b'.') {
        num_end += 1;
    }
    let pos_str = &s[..num_end];
    let mod_str = &s[num_end..];
    apply_key_modifiers(mod_str, flags, pos_b, any_mod, s)?;
    let (f_str, c_opt) = match pos_str.split_once('.') {
        Some((f, c)) => (
            f,
            Some(c.parse::<usize>().map_err(|_| format!("invalid key: {s}"))?),
        ),
        None => (pos_str, None),
    };
    let field: usize = f_str.parse().map_err(|_| format!("invalid key: {s}"))?;
    Ok((field, c_opt))
}

fn parse_obsolete_key(start_arg: &str, end_arg: Option<&str>) -> Result<KeySpec, String> {
    let mut flags = SortFlags::default();
    let mut start_b = false;
    let mut end_b = false;
    let mut has_own_flags = false;
    let (f1, c1) = parse_obsolete_pos(start_arg, &mut flags, &mut start_b, &mut has_own_flags)?;
    let start_field = f1 + 1;
    let start_char = c1.map(|c| c + 1);

    let (end_field, end_char) = if let Some(ea) = end_arg {
        let (f2, c2) = parse_obsolete_pos(ea, &mut flags, &mut end_b, &mut has_own_flags)?;
        match c2 {
            Some(c) if c > 0 => (Some(f2 + 1), Some(c)),
            _ => (Some(f2), Some(0)),
        }
    } else {
        (None, None)
    };

    Ok(KeySpec {
        start_field,
        start_char,
        start_b,
        end_field,
        end_char,
        end_b,
        has_own_flags,
        flags,
    })
}

fn advance_chars(line: &[u8], start: usize, count: usize) -> usize {
    if count == 0 || start >= line.len() {
        return start.min(line.len());
    }
    if let Ok(s) = std::str::from_utf8(&line[start..]) {
        s.char_indices()
            .nth(count)
            .map(|(off, _)| start + off)
            .unwrap_or(line.len())
    } else {
        (start + count).min(line.len())
    }
}

fn extract_key<'a>(
    line: &'a [u8],
    key: &KeySpec,
    global: &SortFlags,
    sep: Option<&[u8]>,
) -> &'a [u8] {
    let spans: Vec<(usize, usize)> = if let Some(sep_bytes) = sep {
        let mut v = Vec::new();
        let mut start = 0;
        let slen = sep_bytes.len();
        let mut idx = 0;
        while idx + slen <= line.len() {
            if &line[idx..idx + slen] == sep_bytes {
                v.push((start, idx));
                idx += slen;
                start = idx;
            } else {
                idx += 1;
            }
        }
        v.push((start, line.len()));
        v
    } else {
        // POSIX default fields: optional leading blanks followed by non-blanks.
        // Trailing blanks after the last non-blank form a final blank-only field.
        let mut v = Vec::new();
        let mut i = 0;
        while i < line.len() {
            let f_start = i;
            while i < line.len() && is_blank(line[i]) {
                i += 1;
            }
            while i < line.len() && !is_blank(line[i]) {
                i += 1;
            }
            v.push((f_start, i));
        }
        v
    };

    if key.start_field == 0 || key.start_field > spans.len() {
        return &[];
    }
    let start_b = if key.has_own_flags {
        key.start_b
    } else {
        global.ignore_leading_blanks
    };
    let end_b = if key.has_own_flags {
        key.end_b
    } else {
        global.ignore_leading_blanks
    };

    let (mut s_byte, _) = spans[key.start_field - 1];
    if start_b {
        while s_byte < line.len() && is_blank(line[s_byte]) {
            s_byte += 1;
        }
    }
    if let Some(sc) = key.start_char {
        if sc > 1 {
            s_byte = advance_chars(line, s_byte, sc - 1);
        }
    }

    let e_byte = if let Some(ef) = key.end_field {
        if ef == 0 {
            0
        } else if ef > spans.len() {
            line.len()
        } else {
            let (ef_start, ef_end) = spans[ef - 1];
            if let Some(ec) = key.end_char {
                if ec == 0 {
                    ef_end
                } else {
                    let mut pos = ef_start;
                    if end_b {
                        while pos < line.len() && is_blank(line[pos]) {
                            pos += 1;
                        }
                    }
                    advance_chars(line, pos, ec)
                }
            } else {
                ef_end
            }
        }
    } else {
        line.len()
    };

    if s_byte >= e_byte {
        &[]
    } else {
        &line[s_byte..e_byte]
    }
}

fn parse_decimal_parts(s: &[u8]) -> (bool, &[u8], &[u8]) {
    let bytes = trim_leading_blanks(s);
    let mut i = 0;
    let neg = if i < bytes.len() && bytes[i] == b'-' {
        i += 1;
        true
    } else {
        false
    };
    let int_start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    let mut int_part = &bytes[int_start..i];
    while let Some(&b'0') = int_part.first() {
        int_part = &int_part[1..];
    }

    let mut frac_part: &[u8] = &[];
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        let frac_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        frac_part = &bytes[frac_start..i];
        while let Some(&b'0') = frac_part.last() {
            frac_part = &frac_part[..frac_part.len() - 1];
        }
    }

    if int_part.is_empty() && frac_part.is_empty() {
        (false, &[], &[])
    } else {
        (neg, int_part, frac_part)
    }
}

fn cmp_numeric(a: &[u8], b: &[u8]) -> Ordering {
    let (neg_a, int_a, frac_a) = parse_decimal_parts(a);
    let (neg_b, int_b, frac_b) = parse_decimal_parts(b);
    if neg_a != neg_b {
        return if neg_a {
            Ordering::Less
        } else {
            Ordering::Greater
        };
    }
    let mag = int_a
        .len()
        .cmp(&int_b.len())
        .then_with(|| int_a.cmp(int_b))
        .then_with(|| frac_a.cmp(frac_b));
    if neg_a {
        mag.reverse()
    } else {
        mag
    }
}

fn parse_human_number(s: &[u8]) -> f64 {
    let bytes = trim_leading_blanks(s);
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
    let base: f64 = std::str::from_utf8(&bytes[..i])
        .ok()
        .and_then(|t| t.parse().ok())
        .unwrap_or(0.0);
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

fn cmp_version(ab: &[u8], bb: &[u8]) -> Ordering {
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
            let mut na = &ab[si..i];
            while let Some(&b'0') = na.first() {
                na = &na[1..];
            }
            let mut nb = &bb[sj..j];
            while let Some(&b'0') = nb.first() {
                nb = &nb[1..];
            }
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

fn cmp_filtered_bytes(a: &[u8], b: &[u8], flags: &SortFlags) -> Ordering {
    let mut ia = a
        .iter()
        .copied()
        .filter(|&c| {
            if flags.dict_order {
                c.is_ascii_alphanumeric() || is_blank(c)
            } else if flags.ignore_nonprint {
                (0x20..=0x7e).contains(&c)
            } else {
                true
            }
        })
        .map(|c| {
            if flags.ignore_case {
                c.to_ascii_uppercase()
            } else {
                c
            }
        });
    let mut ib = b
        .iter()
        .copied()
        .filter(|&c| {
            if flags.dict_order {
                c.is_ascii_alphanumeric() || is_blank(c)
            } else if flags.ignore_nonprint {
                (0x20..=0x7e).contains(&c)
            } else {
                true
            }
        })
        .map(|c| {
            if flags.ignore_case {
                c.to_ascii_uppercase()
            } else {
                c
            }
        });
    loop {
        match (ia.next(), ib.next()) {
            (Some(x), Some(y)) => {
                let ord = x.cmp(&y);
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
        }
    }
}

fn cmp_slice(
    a: &[u8],
    b: &[u8],
    flags: &SortFlags,
    trim_leading: bool,
    seed: u64,
    months: Option<&MonthTable>,
) -> Ordering {
    let sa = if trim_leading {
        trim_leading_blanks(a)
    } else {
        a
    };
    let sb = if trim_leading {
        trim_leading_blanks(b)
    } else {
        b
    };

    let ord = if flags.numeric {
        cmp_numeric(sa, sb)
    } else if flags.general_numeric {
        let parse_g = |s: &[u8]| {
            std::str::from_utf8(trim_leading_blanks(s))
                .ok()
                .and_then(|t| t.parse::<f64>().ok())
                .unwrap_or(f64::NEG_INFINITY)
        };
        parse_g(sa).total_cmp(&parse_g(sb))
    } else if flags.human_numeric {
        parse_human_number(sa).total_cmp(&parse_human_number(sb))
    } else if flags.month_sort {
        let ma = months.map(|m| m.parse(sa)).unwrap_or(0);
        let mb = months.map(|m| m.parse(sb)).unwrap_or(0);
        ma.cmp(&mb)
    } else if flags.version {
        cmp_version(sa, sb)
    } else if flags.random {
        let hash_of = |s: &[u8]| {
            let mut h = DefaultHasher::new();
            seed.hash(&mut h);
            s.hash(&mut h);
            h.finish()
        };
        hash_of(sa).cmp(&hash_of(sb))
    } else if flags.dict_order || flags.ignore_nonprint || flags.ignore_case {
        cmp_filtered_bytes(sa, sb, flags)
    } else {
        sa.cmp(sb)
    };

    if flags.reverse {
        ord.reverse()
    } else {
        ord
    }
}

#[allow(clippy::too_many_arguments)]
fn compare_lines(
    a: &[u8],
    b: &[u8],
    keys: &[KeySpec],
    global: &SortFlags,
    sep: Option<&[u8]>,
    stable: bool,
    seed: u64,
    months: Option<&MonthTable>,
) -> Ordering {
    if keys.is_empty() {
        let ord = cmp_slice(a, b, global, global.ignore_leading_blanks, seed, months);
        if ord != Ordering::Equal || stable {
            return ord;
        }
        return if global.reverse { b.cmp(a) } else { a.cmp(b) };
    }
    for k in keys {
        let ka = extract_key(a, k, global, sep);
        let kb = extract_key(b, k, global, sep);
        let eff = if k.has_own_flags { &k.flags } else { global };
        let ord = cmp_slice(ka, kb, eff, false, seed, months);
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

fn read_records<R: BufRead>(mut r: R, zero_term: bool) -> io::Result<Vec<Vec<u8>>> {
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
        out.push(buf.clone());
    }
    Ok(out)
}

pub fn run(args: &[OsString]) -> ExitCode {
    let mut global = SortFlags::default();
    let mut unique = false; // -u
    let mut stable = false; // -s
    let mut check_only = false; // -c
    let mut check_quiet = false; // -C
    let mut zero_term = false; // -z
    let mut sep: Option<Vec<u8>> = None; // -t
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
            // Obsolete +POS1 [-POS2] key syntax
            if b.len() > 1 && b[0] == b'+' && b[1].is_ascii_digit() {
                let start_s = String::from_utf8_lossy(&b[1..]).into_owned();
                let end_s = if i + 1 < args.len() {
                    let nb = args[i + 1].as_bytes();
                    if nb.len() > 1 && nb[0] == b'-' && nb[1].is_ascii_digit() {
                        i += 1;
                        Some(String::from_utf8_lossy(&nb[1..]).into_owned())
                    } else {
                        None
                    }
                } else {
                    None
                };
                match parse_obsolete_key(&start_s, end_s.as_deref()) {
                    Ok(k) => keys.push(k),
                    Err(e) => {
                        eprintln!("sort: {e}");
                        return ExitCode::from(2);
                    }
                }
                i += 1;
                continue;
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
                        b'k' | b'o' | b't' | b'T' | b'S' => {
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
                                    let mut buf = [0u8; 4];
                                    sep = Some(ch.encode_utf8(&mut buf).as_bytes().to_vec());
                                }
                                b'T' | b'S' => {
                                    // Accepted for FreeBSD/POSIX compatibility (in-memory sort)
                                }
                                _ => unreachable!(),
                            }
                            break;
                        }
                        other => {
                            eprintln!("sort: illegal option -- {}", other as char);
                            return usage();
                        }
                    }
                    j += 1;
                }
                i += 1;
                continue;
            }
        }
        files.push(PathBuf::from(&args[i]));
        i += 1;
    }

    let need_months = global.month_sort || keys.iter().any(|k| k.flags.month_sort);
    let month_table = if need_months {
        Some(MonthTable::from_locale())
    } else {
        None
    };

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

    let sep_ref = sep.as_deref();
    let months_ref = month_table.as_ref();

    if check_only {
        for idx in 1..lines.len() {
            let ord = compare_lines(
                &lines[idx - 1],
                &lines[idx],
                &keys,
                &global,
                sep_ref,
                stable,
                seed,
                months_ref,
            );
            let bad = if unique {
                ord != Ordering::Less
            } else {
                ord == Ordering::Greater
            };
            if bad {
                if !check_quiet {
                    eprintln!(
                        "sort: disorder at line {}: {}",
                        idx + 1,
                        String::from_utf8_lossy(&lines[idx])
                    );
                }
                return ExitCode::FAILURE;
            }
        }
        return ExitCode::SUCCESS;
    }

    lines.sort_by(|a, b| {
        compare_lines(a, b, &keys, &global, sep_ref, stable, seed, months_ref)
    });

    if unique {
        let mut deduped: Vec<Vec<u8>> = Vec::with_capacity(lines.len());
        for line in lines {
            if let Some(prev) = deduped.last() {
                if compare_lines(prev, &line, &keys, &global, sep_ref, true, seed, months_ref)
                    == Ordering::Equal
                {
                    continue;
                }
            }
            deduped.push(line);
        }
        lines = deduped;
    }

    let term = if zero_term {
        b"\0".as_slice()
    } else {
        b"\n".as_slice()
    };
    let mut output_bytes = Vec::new();
    for l in &lines {
        output_bytes.extend_from_slice(l);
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
        assert_eq!(cmp_version(b"v1.2", b"v1.10"), Ordering::Less);
        assert!(parse_human_number(b"500K") < parse_human_number(b"2M"));
    }

    #[test]
    fn arbitrary_precision_numeric() {
        assert_eq!(
            cmp_numeric(b"10", b"0010.000000000000000000000000000000000001"),
            Ordering::Less
        );
        assert_eq!(cmp_numeric(b"-99.1", b"-99.0"), Ordering::Less);
        assert_eq!(cmp_numeric(b"-.0002", b"x"), Ordering::Less);
        assert_eq!(cmp_numeric(b"-0.0", b"x"), Ordering::Equal);
    }
}
