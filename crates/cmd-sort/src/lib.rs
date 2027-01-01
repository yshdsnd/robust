mod vqsort;

use std::cmp::Ordering;
use std::collections::hash_map::DefaultHasher;
use std::ffi::{CStr, OsString};
use std::fs::File;
use std::hash::{Hash, Hasher};
use std::io::{self, Read, Write};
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

fn find_field_spans(
    line: &[u8],
    sep: Option<&[u8]>,
    f1: usize,
    f2: Option<usize>,
) -> (Option<(usize, usize)>, Option<(usize, usize)>) {
    let target_max = f1.max(f2.unwrap_or(0));
    if target_max == 0 {
        return (None, None);
    }
    let mut s1 = None;
    let mut s2 = None;
    let mut field_no = 0usize;

    if let Some(sep_bytes) = sep {
        let mut start = 0usize;
        let slen = sep_bytes.len();
        let mut idx = 0usize;
        while idx + slen <= line.len() {
            if &line[idx..idx + slen] == sep_bytes {
                field_no += 1;
                let sp = (start, idx);
                if field_no == f1 {
                    s1 = Some(sp);
                }
                if Some(field_no) == f2 {
                    s2 = Some(sp);
                }
                if field_no >= target_max {
                    return (s1, s2);
                }
                idx += slen;
                start = idx;
            } else {
                idx += 1;
            }
        }
        field_no += 1;
        let sp = (start, line.len());
        if field_no == f1 {
            s1 = Some(sp);
        }
        if Some(field_no) == f2 {
            s2 = Some(sp);
        }
    } else {
        // POSIX default fields: optional leading blanks followed by non-blanks.
        // Trailing blanks after the last non-blank form a final blank-only field.
        let mut i = 0usize;
        while i < line.len() {
            let f_start = i;
            while i < line.len() && is_blank(line[i]) {
                i += 1;
            }
            while i < line.len() && !is_blank(line[i]) {
                i += 1;
            }
            field_no += 1;
            let sp = (f_start, i);
            if field_no == f1 {
                s1 = Some(sp);
            }
            if Some(field_no) == f2 {
                s2 = Some(sp);
            }
            if field_no >= target_max {
                return (s1, s2);
            }
        }
    }

    (s1, s2)
}

fn extract_key<'a>(
    line: &'a [u8],
    key: &KeySpec,
    global: &SortFlags,
    sep: Option<&[u8]>,
) -> &'a [u8] {
    if key.start_field == 0 {
        return &[];
    }
    let ef_query = key.end_field.filter(|&ef| ef > 0);
    let (start_span, end_span) = find_field_spans(line, sep, key.start_field, ef_query);
    let Some((mut s_byte, _)) = start_span else {
        return &[];
    };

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
        } else if let Some((ef_start, ef_end)) = end_span {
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
        } else {
            line.len()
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

struct Arena {
    data: Vec<u8>,
    spans: Vec<(usize, usize)>,
}

impl Arena {
    fn new() -> Self {
        Self {
            data: Vec::new(),
            spans: Vec::new(),
        }
    }

    #[inline(always)]
    fn line(&self, idx: u32) -> &[u8] {
        let (s, e) = self.spans[idx as usize];
        &self.data[s..e]
    }

    #[inline(always)]
    fn len(&self) -> usize {
        self.spans.len()
    }

    fn append_reader<R: Read>(&mut self, mut r: R, delim: u8, threads: usize) -> io::Result<()> {
        let start_off = self.data.len();
        r.read_to_end(&mut self.data)?;
        let end_off = self.data.len();
        if end_off == start_off {
            return Ok(());
        }
        let slice = &self.data[start_off..end_off];
        if threads > 1 && slice.len() >= 262_144 {
            let chunk_sz = slice.len().div_ceil(threads);
            let mut per_thread: Vec<Vec<usize>> = Vec::with_capacity(threads);
            std::thread::scope(|s| {
                let mut handles = Vec::with_capacity(threads);
                for (ci, chunk) in slice.chunks(chunk_sz).enumerate() {
                    let base = start_off + ci * chunk_sz;
                    handles.push(s.spawn(move || collect_delim_positions(chunk, base, delim)));
                }
                for h in handles {
                    per_thread.push(h.join().unwrap());
                }
            });
            let total_delims: usize = per_thread.iter().map(|v| v.len()).sum();
            self.spans.reserve(total_delims + 1);
            let mut pos = start_off;
            for v in per_thread {
                for nl in v {
                    self.spans.push((pos, nl));
                    pos = nl + 1;
                }
            }
            if pos < end_off {
                self.spans.push((pos, end_off));
            }
        } else {
            let delims = collect_delim_positions(slice, start_off, delim);
            self.spans.reserve(delims.len() + 1);
            let mut pos = start_off;
            for nl in delims {
                self.spans.push((pos, nl));
                pos = nl + 1;
            }
            if pos < end_off {
                self.spans.push((pos, end_off));
            }
        }
        Ok(())
    }
}

fn collect_delim_positions(chunk: &[u8], base_off: usize, delim: u8) -> Vec<usize> {
    let mut out = Vec::with_capacity(chunk.len() / 32 + 16);
    #[cfg(target_arch = "x86_64")]
    {
        if std::arch::is_x86_feature_detected!("avx2") {
            unsafe {
                collect_delim_avx2(chunk, base_off, delim, &mut out);
            }
            return out;
        }
    }
    let mut pos = 0usize;
    while pos < chunk.len() {
        if let Some(rel) = find_byte(&chunk[pos..], delim) {
            let nl = pos + rel;
            out.push(base_off + nl);
            pos = nl + 1;
        } else {
            break;
        }
    }
    out
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn collect_delim_avx2(chunk: &[u8], base_off: usize, delim: u8, out: &mut Vec<usize>) {
    use std::arch::x86_64::*;
    let n = chunk.len();
    let ptr = chunk.as_ptr();
    let target = _mm256_set1_epi8(delim as i8);
    let mut i = 0usize;
    while i + 32 <= n {
        let v = unsafe { _mm256_loadu_si256(ptr.add(i) as *const __m256i) };
        let eq = _mm256_cmpeq_epi8(v, target);
        let mut mask = _mm256_movemask_epi8(eq) as u32;
        while mask != 0 {
            let tz = mask.trailing_zeros() as usize;
            out.push(base_off + i + tz);
            mask &= mask - 1;
        }
        i += 32;
    }
    while i < n {
        if chunk[i] == delim {
            out.push(base_off + i);
        }
        i += 1;
    }
}

/// Fast byte search (SWAR 8-byte chunks) for record delimiter (non-AVX2 fallback).
#[inline]
fn find_byte(haystack: &[u8], needle: u8) -> Option<usize> {
    let n = haystack.len();
    let mut i = 0usize;
    let pat = u64::from_ne_bytes([needle; 8]);
    let ones = 0x0101_0101_0101_0101u64;
    let highs = 0x8080_8080_8080_8080u64;
    while i + 8 <= n {
        let w = u64::from_ne_bytes(haystack[i..i + 8].try_into().unwrap());
        let x = w ^ pat;
        let has_zero = x.wrapping_sub(ones) & !x & highs;
        if has_zero != 0 {
            #[cfg(target_endian = "little")]
            let tz = (has_zero.trailing_zeros() / 8) as usize;
            #[cfg(target_endian = "big")]
            let tz = (has_zero.leading_zeros() / 8) as usize;
            return Some(i + tz);
        }
        i += 8;
    }
    while i < n {
        if haystack[i] == needle {
            return Some(i);
        }
        i += 1;
    }
    None
}

#[inline]
fn try_parse_fast_i64(s: &[u8]) -> Option<i64> {
    let (neg, int_part, frac_part) = parse_decimal_parts(s);
    if !frac_part.is_empty() {
        return None;
    }
    if int_part.is_empty() {
        return Some(0);
    }
    if int_part.len() > 18 {
        return None;
    }
    let mut val: i64 = 0;
    for &b in int_part {
        val = val * 10 + (b - b'0') as i64;
    }
    Some(if neg { -val } else { val })
}

/// Convert `f64` into an `i64` preserving `f64::total_cmp` ordering.
#[inline(always)]
fn f64_to_sortable_i64(v: f64) -> i64 {
    let mut bits = v.to_bits() as i64;
    bits ^= ((bits >> 63) as u64 >> 1) as i64;
    bits
}

#[inline(always)]
fn prefix_key_at(line: &[u8], offset: usize, reverse: bool, ignore_case: bool) -> i64 {
    let mut buf = [0u8; 8];
    if offset < line.len() {
        let rem = (line.len() - offset).min(8);
        buf[..rem].copy_from_slice(&line[offset..offset + rem]);
        if ignore_case {
            for b in &mut buf[..rem] {
                if b.is_ascii_lowercase() {
                    *b -= 32;
                }
            }
        }
    }
    let u = u64::from_be_bytes(buf);
    let k = vqsort::u64_to_sortable_i64(u);
    if reverse {
        vqsort::reverse_sortable_i64(k)
    } else {
        k
    }
}

fn fill_prefix_keys(
    arena: &Arena,
    idxs: &[u32],
    keys: &mut [i64],
    offset: usize,
    reverse: bool,
    ignore_case: bool,
    threads: usize,
) {
    let n = idxs.len();
    if threads > 1 && n >= 65_536 {
        let chunk = n.div_ceil(threads);
        std::thread::scope(|s| {
            for (ic, kc) in idxs.chunks(chunk).zip(keys.chunks_mut(chunk)) {
                s.spawn(move || {
                    for (&id, slot) in ic.iter().zip(kc.iter_mut()) {
                        *slot = prefix_key_at(arena.line(id), offset, reverse, ignore_case);
                    }
                });
            }
        });
    } else {
        for (&id, slot) in idxs.iter().zip(keys.iter_mut()) {
            *slot = prefix_key_at(arena.line(id), offset, reverse, ignore_case);
        }
    }
}

#[inline]
fn cmp_bytes_from(
    la: &[u8],
    lb: &[u8],
    offset: usize,
    reverse: bool,
    ignore_case: bool,
    stable: bool,
    a_id: u32,
    b_id: u32,
) -> Ordering {
    let sa = if offset < la.len() { &la[offset..] } else { &[] };
    let sb = if offset < lb.len() { &lb[offset..] } else { &[] };
    let ord = if ignore_case {
        let mut o = Ordering::Equal;
        for (&x, &y) in sa.iter().zip(sb.iter()) {
            let c = x.to_ascii_uppercase().cmp(&y.to_ascii_uppercase());
            if c != Ordering::Equal {
                o = c;
                break;
            }
        }
        if o == Ordering::Equal {
            o = sa.len().cmp(&sb.len());
        }
        if reverse {
            o = o.reverse();
        }
        if o == Ordering::Equal {
            if stable {
                a_id.cmp(&b_id)
            } else if reverse {
                lb.cmp(la)
            } else {
                la.cmp(lb)
            }
        } else {
            o
        }
    } else if reverse {
        sb.cmp(sa)
    } else {
        sa.cmp(sb)
    };
    ord
}

/// Split `keys[..n]` into at most `threads` contiguous ranges without splitting
/// any equal-key run.
fn split_run_aligned_ranges(keys: &[i64], threads: usize) -> Vec<(usize, usize)> {
    let n = keys.len();
    if n == 0 || threads <= 1 {
        return vec![(0, n)];
    }
    let target = n.div_ceil(threads);
    let mut ranges = Vec::with_capacity(threads);
    let mut start = 0usize;
    while start < n {
        let mut end = (start + target).min(n);
        if end < n {
            let k = keys[end - 1];
            while end < n && keys[end] == k {
                end += 1;
            }
        }
        ranges.push((start, end));
        start = end;
    }
    ranges
}

fn resolve_byte_ties_chunk(
    arena: &Arena,
    idxs: &mut [u32],
    keys_buf: &mut [i64],
    offset: usize,
    reverse: bool,
    ignore_case: bool,
    stable: bool,
    threads: usize,
) {
    let n = idxs.len();
    let mut lo = 0usize;
    while lo < n {
        let k0 = keys_buf[lo];
        let mut hi = lo + 1;
        while hi < n && keys_buf[hi] == k0 {
            hi += 1;
        }
        let run_len = hi - lo;
        if run_len > 1 {
            let next_off = offset + 8;
            let any_longer = idxs[lo..hi]
                .iter()
                .any(|&id| arena.line(id).len() > next_off);
            if run_len > 64 && any_longer {
                sort_bytes_vq(
                    arena,
                    &mut idxs[lo..hi],
                    &mut keys_buf[lo..hi],
                    next_off,
                    reverse,
                    ignore_case,
                    stable,
                    if run_len >= 32_768 { threads } else { 1 },
                );
            } else {
                idxs[lo..hi].sort_unstable_by(|&a, &b| {
                    cmp_bytes_from(
                        arena.line(a),
                        arena.line(b),
                        offset,
                        reverse,
                        ignore_case,
                        stable,
                        a,
                        b,
                    )
                });
            }
        }
        lo = hi;
    }
}

#[allow(clippy::too_many_arguments)]
fn sort_bytes_vq(
    arena: &Arena,
    idxs: &mut [u32],
    keys_buf: &mut [i64],
    offset: usize,
    reverse: bool,
    ignore_case: bool,
    stable: bool,
    threads: usize,
) {
    let n = idxs.len();
    if n <= 1 {
        return;
    }
    if n <= 64 {
        idxs.sort_unstable_by(|&a, &b| {
            cmp_bytes_from(
                arena.line(a),
                arena.line(b),
                offset,
                reverse,
                ignore_case,
                stable,
                a,
                b,
            )
        });
        return;
    }

    fill_prefix_keys(arena, idxs, keys_buf, offset, reverse, ignore_case, threads);
    vqsort::sort_key_idx(keys_buf, idxs, threads);

    if threads > 1 && n >= 32_768 {
        let ranges = split_run_aligned_ranges(keys_buf, threads);
        if ranges.len() > 1 {
            std::thread::scope(|s| {
                let mut i_rem = &mut idxs[..];
                let mut k_rem = &mut keys_buf[..];
                let mut cur = 0usize;
                for (r_start, r_end) in ranges {
                    debug_assert_eq!(r_start, cur);
                    let len = r_end - r_start;
                    let (i_chunk, i_next) = i_rem.split_at_mut(len);
                    let (k_chunk, k_next) = k_rem.split_at_mut(len);
                    i_rem = i_next;
                    k_rem = k_next;
                    cur = r_end;
                    s.spawn(move || {
                        resolve_byte_ties_chunk(
                            arena,
                            i_chunk,
                            k_chunk,
                            offset,
                            reverse,
                            ignore_case,
                            stable,
                            1,
                        );
                    });
                }
            });
            return;
        }
    }

    resolve_byte_ties_chunk(
        arena,
        idxs,
        keys_buf,
        offset,
        reverse,
        ignore_case,
        stable,
        threads,
    );
}

fn resolve_key_ties_chunk(
    arena: &Arena,
    idxs: &mut [u32],
    keys_buf: &mut [i64],
    stable: bool,
    global_reverse: bool,
    threads: usize,
) {
    let n = idxs.len();
    let mut lo = 0usize;
    while lo < n {
        let k0 = keys_buf[lo];
        let mut hi = lo + 1;
        while hi < n && keys_buf[hi] == k0 {
            hi += 1;
        }
        let run_len = hi - lo;
        if run_len > 1 {
            if stable {
                idxs[lo..hi].sort_unstable();
            } else if run_len > 64 {
                sort_bytes_vq(
                    arena,
                    &mut idxs[lo..hi],
                    &mut keys_buf[lo..hi],
                    0,
                    global_reverse,
                    false,
                    false,
                    if run_len >= 32_768 { threads } else { 1 },
                );
            } else {
                idxs[lo..hi].sort_unstable_by(|&a, &b| {
                    let la = arena.line(a);
                    let lb = arena.line(b);
                    if global_reverse {
                        lb.cmp(la)
                    } else {
                        la.cmp(lb)
                    }
                });
            }
        }
        lo = hi;
    }
}

#[derive(Clone, Copy)]
enum PrecompMode {
    Numeric,
    GeneralNumeric,
    HumanNumeric,
    Random,
}

#[allow(clippy::too_many_arguments)]
fn try_sort_precomputed_vq(
    arena: &Arena,
    idxs: &mut [u32],
    keys: &[KeySpec],
    global: &SortFlags,
    sep: Option<&[u8]>,
    stable: bool,
    seed: u64,
    threads: usize,
) -> bool {
    let key_spec = keys.first();
    let eff = match key_spec {
        Some(k) if k.has_own_flags => &k.flags,
        _ => global,
    };
    let mode = if eff.numeric {
        PrecompMode::Numeric
    } else if eff.general_numeric {
        PrecompMode::GeneralNumeric
    } else if eff.human_numeric {
        PrecompMode::HumanNumeric
    } else if eff.random {
        PrecompMode::Random
    } else {
        return false;
    };

    let rev = eff.reverse;
    let trim_leading = key_spec.is_none() && global.ignore_leading_blanks;
    let n = idxs.len();
    let mut num_keys = vec![0i64; n];

    let compute_one = |line: &[u8]| -> Option<i64> {
        let slice = match key_spec {
            Some(k) => extract_key(line, k, global, sep),
            None => {
                if trim_leading {
                    trim_leading_blanks(line)
                } else {
                    line
                }
            }
        };
        let raw = match mode {
            PrecompMode::Numeric => try_parse_fast_i64(slice)?,
            PrecompMode::GeneralNumeric => {
                let v = std::str::from_utf8(trim_leading_blanks(slice))
                    .ok()
                    .and_then(|t| t.parse::<f64>().ok())
                    .unwrap_or(f64::NEG_INFINITY);
                f64_to_sortable_i64(v)
            }
            PrecompMode::HumanNumeric => f64_to_sortable_i64(parse_human_number(slice)),
            PrecompMode::Random => {
                let mut h = DefaultHasher::new();
                seed.hash(&mut h);
                slice.hash(&mut h);
                vqsort::u64_to_sortable_i64(h.finish())
            }
        };
        Some(if rev {
            vqsort::reverse_sortable_i64(raw)
        } else {
            raw
        })
    };

    let all_fast = if threads > 1 && n >= 65_536 {
        use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
        let ok = AtomicBool::new(true);
        let chunk = n.div_ceil(threads);
        std::thread::scope(|s| {
            for (ic, kc) in idxs.chunks(chunk).zip(num_keys.chunks_mut(chunk)) {
                let ok_ref = &ok;
                let comp = &compute_one;
                s.spawn(move || {
                    for (&id, slot) in ic.iter().zip(kc.iter_mut()) {
                        if !ok_ref.load(AtomicOrdering::Relaxed) {
                            return;
                        }
                        match comp(arena.line(id)) {
                            Some(v) => *slot = v,
                            None => {
                                ok_ref.store(false, AtomicOrdering::Relaxed);
                                return;
                            }
                        }
                    }
                });
            }
        });
        ok.load(AtomicOrdering::Relaxed)
    } else {
        let mut ok = true;
        for (&id, slot) in idxs.iter().zip(num_keys.iter_mut()) {
            match compute_one(arena.line(id)) {
                Some(v) => *slot = v,
                None => {
                    ok = false;
                    break;
                }
            }
        }
        ok
    };

    if !all_fast {
        return false;
    }

    vqsort::sort_key_idx(&mut num_keys, idxs, threads);

    // Parallel tie-break resolution on run-aligned chunks
    if threads > 1 && n >= 32_768 {
        let ranges = split_run_aligned_ranges(&num_keys, threads);
        if ranges.len() > 1 {
            std::thread::scope(|s| {
                let mut i_rem = &mut idxs[..];
                let mut k_rem = &mut num_keys[..];
                let mut cur = 0usize;
                for (r_start, r_end) in ranges {
                    debug_assert_eq!(r_start, cur);
                    let len = r_end - r_start;
                    let (i_chunk, i_next) = i_rem.split_at_mut(len);
                    let (k_chunk, k_next) = k_rem.split_at_mut(len);
                    i_rem = i_next;
                    k_rem = k_next;
                    cur = r_end;
                    s.spawn(move || {
                        resolve_key_ties_chunk(
                            arena,
                            i_chunk,
                            k_chunk,
                            stable,
                            global.reverse,
                            1,
                        );
                    });
                }
            });
            return true;
        }
    }

    resolve_key_ties_chunk(arena, idxs, &mut num_keys, stable, global.reverse, threads);
    true
}

fn parallel_sort_by<F>(slice: &mut [u32], stable: bool, threads: usize, cmp: &F)
where
    F: Fn(&u32, &u32) -> Ordering + Sync,
{
    let n = slice.len();
    if threads <= 1 || n < 32_768 {
        if stable {
            slice.sort_by(cmp);
        } else {
            slice.sort_unstable_by(cmp);
        }
        return;
    }
    let mid = n / 2;
    let left_t = threads / 2;
    let right_t = threads - left_t;
    {
        let (left, right) = slice.split_at_mut(mid);
        std::thread::scope(|s| {
            s.spawn(move || parallel_sort_by(left, stable, left_t, cmp));
            parallel_sort_by(right, stable, right_t, cmp);
        });
    }
    // Merge sorted halves
    let (left, right) = slice.split_at(mid);
    let mut merged = Vec::with_capacity(n);
    let (mut i, mut j) = (0usize, 0usize);
    while i < left.len() && j < right.len() {
        if cmp(&left[i], &right[j]) != Ordering::Greater {
            merged.push(left[i]);
            i += 1;
        } else {
            merged.push(right[j]);
            j += 1;
        }
    }
    merged.extend_from_slice(&left[i..]);
    merged.extend_from_slice(&right[j..]);
    slice.copy_from_slice(&merged);
}

fn is_plain_or_fold_byte_sort(keys: &[KeySpec], global: &SortFlags) -> bool {
    keys.is_empty()
        && !global.ignore_leading_blanks
        && !global.dict_order
        && !global.general_numeric
        && !global.human_numeric
        && !global.ignore_nonprint
        && !global.month_sort
        && !global.numeric
        && !global.random
        && !global.version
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

    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);

    let need_months = global.month_sort || keys.iter().any(|k| k.flags.month_sort);
    let month_table = if need_months {
        Some(MonthTable::from_locale())
    } else {
        None
    };

    if files.is_empty() && out_file.is_none() {
        let _ = enter_sandbox();
    }

    let delim = if zero_term { b'\0' } else { b'\n' };
    let mut arena = Arena::new();
    if files.is_empty() {
        if let Err(e) = arena.append_reader(io::stdin().lock(), delim, threads) {
            eprintln!("sort: stdin: {e}");
            return ExitCode::from(2);
        }
    } else {
        for p in &files {
            let res = if p.as_os_str() == "-" {
                arena.append_reader(io::stdin().lock(), delim, threads)
            } else {
                File::open(p).and_then(|f| arena.append_reader(f, delim, threads))
            };
            if let Err(e) = res {
                eprintln!("sort: {}: {e}", p.display());
                return ExitCode::from(2);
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
        for idx in 1..arena.len() {
            let ord = compare_lines(
                arena.line((idx - 1) as u32),
                arena.line(idx as u32),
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
                        String::from_utf8_lossy(arena.line(idx as u32))
                    );
                }
                return ExitCode::FAILURE;
            }
        }
        return ExitCode::SUCCESS;
    }

    let mut idxs: Vec<u32> = (0..arena.len() as u32).collect();

    if is_plain_or_fold_byte_sort(&keys, &global) {
        let mut keys_buf = vec![0i64; idxs.len()];
        sort_bytes_vq(
            &arena,
            &mut idxs,
            &mut keys_buf,
            0,
            global.reverse,
            global.ignore_case,
            stable,
            threads,
        );
    } else if keys.len() <= 1
        && try_sort_precomputed_vq(
            &arena,
            &mut idxs,
            &keys,
            &global,
            sep_ref,
            stable,
            seed,
            threads,
        )
    {
        // Sorted via AVX2 vectorized quicksort on precomputed i64 keys
    } else {
        let cmp = |a: &u32, b: &u32| {
            compare_lines(
                arena.line(*a),
                arena.line(*b),
                &keys,
                &global,
                sep_ref,
                stable,
                seed,
                months_ref,
            )
        };
        parallel_sort_by(&mut idxs, stable, threads, &cmp);
    }

    if unique {
        let mut deduped: Vec<u32> = Vec::with_capacity(idxs.len());
        for id in idxs {
            if let Some(&prev) = deduped.last() {
                if compare_lines(
                    arena.line(prev),
                    arena.line(id),
                    &keys,
                    &global,
                    sep_ref,
                    true,
                    seed,
                    months_ref,
                ) == Ordering::Equal
                {
                    continue;
                }
            }
            deduped.push(id);
        }
        idxs = deduped;
    }

    let term = if zero_term { b'\0' } else { b'\n' };

    let write_all_lines = |w: &mut dyn Write| -> io::Result<()> {
        const OUT_CAP: usize = 1024 * 1024;
        let mut buf = Vec::with_capacity(OUT_CAP + 4096);
        for &id in &idxs {
            let line = arena.line(id);
            if buf.len() + line.len() + 1 > OUT_CAP && !buf.is_empty() {
                w.write_all(&buf)?;
                buf.clear();
            }
            buf.extend_from_slice(line);
            buf.push(term);
        }
        if !buf.is_empty() {
            w.write_all(&buf)?;
        }
        Ok(())
    };

    if let Some(ref out_p) = out_file {
        match File::create(out_p).and_then(|mut f| write_all_lines(&mut f)) {
            Ok(()) => {}
            Err(e) => {
                eprintln!("sort: {}: {e}", out_p.display());
                return ExitCode::from(2);
            }
        }
    } else {
        let stdout = io::stdout();
        let mut lock = stdout.lock();
        if let Err(e) = write_all_lines(&mut lock) {
            if e.kind() != io::ErrorKind::BrokenPipe {
                eprintln!("sort: stdout: {e}");
                return ExitCode::from(2);
            }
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
