use std::ffi::OsString;
use std::io::{self, BufWriter, Read, Write};
use std::process::ExitCode;

use robust_core::{CmdResult, os_str_bytes};

fn usage() -> ExitCode {
    eprintln!("usage: tr [-Ccsu] string1 string2");
    eprintln!("       tr [-Ccu] -d string1");
    eprintln!("       tr [-Ccu] -s string1");
    eprintln!("       tr [-Ccu] -ds string1 string2");
    ExitCode::FAILURE
}

fn expand_class(name: &str) -> Option<Vec<u8>> {
    let mut v = Vec::new();
    for b in 0u8..=127 {
        let hit = match name {
            "alnum" => b.is_ascii_alphanumeric(),
            "alpha" => b.is_ascii_alphabetic(),
            "blank" => b == b' ' || b == b'\t',
            "cntrl" => b.is_ascii_control(),
            "digit" => b.is_ascii_digit(),
            "graph" => b.is_ascii_graphic(),
            "lower" => b.is_ascii_lowercase(),
            "print" => b.is_ascii_graphic() || b == b' ',
            "punct" => b.is_ascii_punctuation(),
            "space" => matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c),
            "upper" => b.is_ascii_uppercase(),
            "xdigit" => b.is_ascii_hexdigit(),
            _ => return None,
        };
        if hit {
            v.push(b);
        }
    }
    Some(v)
}

fn parse_one_char(bytes: &[u8], i: &mut usize) -> Option<u8> {
    if *i >= bytes.len() {
        return None;
    }
    let b = bytes[*i];
    *i += 1;
    if b != b'\\' || *i >= bytes.len() {
        return Some(b);
    }
    let next = bytes[*i];
    *i += 1;
    match next {
        b'a' => Some(0x07),
        b'b' => Some(0x08),
        b'f' => Some(0x0c),
        b'n' => Some(b'\n'),
        b'r' => Some(b'\r'),
        b't' => Some(b'\t'),
        b'v' => Some(0x0b),
        b'0'..=b'7' => {
            let mut val = (next - b'0') as u32;
            let mut cnt = 1;
            while *i < bytes.len() && cnt < 3 && (b'0'..=b'7').contains(&bytes[*i]) {
                val = val * 8 + (bytes[*i] - b'0') as u32;
                *i += 1;
                cnt += 1;
            }
            Some((val & 0xff) as u8)
        }
        other => Some(other),
    }
}

#[derive(Clone)]
enum SetElem {
    Byte(u8),
    RepeatFill(u8), // [c*] in string2
}

fn parse_set(bytes: &[u8]) -> Result<Vec<SetElem>, String> {
    let mut out = Vec::new();
    let mut i = 0;

    while i < bytes.len() {
        // Check [:class:]
        if bytes[i] == b'[' && i + 1 < bytes.len() && bytes[i + 1] == b':' {
            if let Some(end_rel) = bytes[i + 2..].windows(2).position(|w| w == b":]") {
                let cname = std::str::from_utf8(&bytes[i + 2..i + 2 + end_rel])
                    .map_err(|_| "invalid class".to_string())?;
                let cls = expand_class(cname)
                    .ok_or_else(|| format!("unknown class {cname}"))?;
                for b in cls {
                    out.push(SetElem::Byte(b));
                }
                i = i + 2 + end_rel + 2;
                continue;
            }
        }
        // Check [=c=]
        if bytes[i] == b'[' && i + 4 < bytes.len() && bytes[i + 1] == b'=' && bytes[i + 3] == b'=' && bytes[i + 4] == b']' {
            out.push(SetElem::Byte(bytes[i + 2]));
            i += 5;
            continue;
        }
        // Check [c*n] or [c*]
        if bytes[i] == b'[' && i + 2 < bytes.len() {
            let mut j = i + 1;
            if let Some(ch) = parse_one_char(bytes, &mut j) {
                if j < bytes.len() && bytes[j] == b'*' {
                    j += 1;
                    if let Some(close_rel) = bytes[j..].iter().position(|&b| b == b']') {
                        let count_str = std::str::from_utf8(&bytes[j..j + close_rel])
                            .map_err(|_| "invalid repeat count".to_string())?;
                        if count_str.is_empty() || count_str == "0" {
                            out.push(SetElem::RepeatFill(ch));
                        } else {
                            let n = if let Some(oct) = count_str.strip_prefix('0') {
                                usize::from_str_radix(oct, 8)
                            } else {
                                count_str.parse::<usize>()
                            }
                            .map_err(|_| format!("invalid repeat count: {count_str}"))?;
                            for _ in 0..n {
                                out.push(SetElem::Byte(ch));
                            }
                        }
                        i = j + close_rel + 1;
                        continue;
                    }
                }
            }
        }

        let Some(first) = parse_one_char(bytes, &mut i) else {
            break;
        };

        // Check range c1-c2
        if i + 1 < bytes.len() && bytes[i] == b'-' {
            let save = i;
            i += 1;
            if let Some(end) = parse_one_char(bytes, &mut i) {
                if first > end {
                    return Err("range-endpoints in reverse collating sequence order".to_string());
                }
                for b in first..=end {
                    out.push(SetElem::Byte(b));
                }
                continue;
            } else {
                i = save;
            }
        }
        out.push(SetElem::Byte(first));
    }

    Ok(out)
}

fn flatten_set1(elems: &[SetElem], complement: bool) -> Vec<u8> {
    let mut set: Vec<u8> = Vec::new();
    for e in elems {
        match *e {
            SetElem::Byte(b) | SetElem::RepeatFill(b) => set.push(b),
        }
    }
    if complement {
        let mut present = [false; 256];
        for &b in &set {
            present[b as usize] = true;
        }
        let mut comp = Vec::new();
        for b in 0u8..=255 {
            if !present[b as usize] {
                comp.push(b);
            }
        }
        comp
    } else {
        set
    }
}

fn flatten_set2(elems: &[SetElem], target_len: usize) -> Vec<u8> {
    let fixed_len = elems
        .iter()
        .filter(|e| matches!(e, SetElem::Byte(_)))
        .count();
    let fill_count = target_len.saturating_sub(fixed_len);
    let mut out = Vec::with_capacity(target_len.max(fixed_len));
    let mut used_fill = false;
    for e in elems {
        match *e {
            SetElem::Byte(b) => out.push(b),
            SetElem::RepeatFill(b) => {
                if !used_fill {
                    for _ in 0..fill_count {
                        out.push(b);
                    }
                    used_fill = true;
                }
            }
        }
    }
    out
}

pub fn run(args: &[OsString]) -> CmdResult {
    if let Err(e) = robust_core::enter_sandbox() {
        eprintln!("tr: capsicum: {e}");
        return ExitCode::FAILURE;
    }

    let mut complement = false;
    let mut dflag = false;
    let mut sflag = false;
    let mut uflag = false;

    let mut i = 0;
    while i < args.len() {
        let bytes = os_str_bytes(&args[i]);
        if bytes.as_ref() == b"--" {
            i += 1;
            break;
        }
        if bytes.len() > 1 && bytes[0] == b'-' {
            for &ch in &bytes[1..] {
                match ch {
                    b'C' | b'c' => complement = true,
                    b'd' => dflag = true,
                    b's' => sflag = true,
                    b'u' => uflag = true,
                    other => {
                        eprintln!("tr: illegal option -- {}", other as char);
                        return usage()
                    }
                }
            }
            i += 1;
        } else {
            break;
        }
    }

    let rest = &args[i..];
    let (s1_raw, s2_raw) = match rest.len() {
        1 => (os_str_bytes(&rest[0]), None),
        2 => (os_str_bytes(&rest[0]), Some(os_str_bytes(&rest[1]))),
        _ => return usage(),
    };

    let set1_elems = match parse_set(&s1_raw) {
        Ok(v) => v,
        Err(msg) => {
            eprintln!("tr: {msg}");
            return ExitCode::FAILURE;
        }
    };
    let set1 = flatten_set1(&set1_elems, complement);

    let set2_elems = match s2_raw {
        Some(ref raw) => match parse_set(raw) {
            Ok(v) => Some(v),
            Err(msg) => {
                eprintln!("tr: {msg}");
                return ExitCode::FAILURE;
            }
        },
        None => None,
    };

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = stdin.lock();
    let mut buffered_out;
    let mut raw_out;
    let out: &mut dyn Write = if uflag {
        raw_out = stdout.lock();
        &mut raw_out
    } else {
        buffered_out = BufWriter::new(stdout.lock());
        &mut buffered_out
    };

    let mut buf = [0u8; 64 * 1024];

    if dflag && sflag {
        let Some(ref s2e) = set2_elems else {
            return usage();
        };
        let mut del = [false; 256];
        for &b in &set1 {
            del[b as usize] = true;
        }
        let mut sq = [false; 256];
        for &b in &flatten_set2(s2e, 0) {
            sq[b as usize] = true;
        }
        let mut prev: Option<u8> = None;
        loop {
            let n = match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) => {
                    eprintln!("tr: stdin: {e}");
                    return ExitCode::FAILURE;
                }
            };
            for &b in &buf[..n] {
                if del[b as usize] {
                    continue;
                }
                if sq[b as usize] && prev == Some(b) {
                    continue;
                }
                if let Err(e) = out.write_all(&[b]) {
                    eprintln!("tr: stdout: {e}");
                    return ExitCode::FAILURE;
                }
                prev = Some(b);
            }
        }
    } else if dflag {
        if set2_elems.is_some() {
            return usage();
        }
        let mut del = [false; 256];
        for &b in &set1 {
            del[b as usize] = true;
        }
        loop {
            let n = match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) => {
                    eprintln!("tr: stdin: {e}");
                    return ExitCode::FAILURE;
                }
            };
            for &b in &buf[..n] {
                if !del[b as usize] {
                    if let Err(e) = out.write_all(&[b]) {
                        eprintln!("tr: stdout: {e}");
                        return ExitCode::FAILURE;
                    }
                }
            }
        }
    } else if sflag && set2_elems.is_none() {
        let mut sq = [false; 256];
        for &b in &set1 {
            sq[b as usize] = true;
        }
        let mut prev: Option<u8> = None;
        loop {
            let n = match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) => {
                    eprintln!("tr: stdin: {e}");
                    return ExitCode::FAILURE;
                }
            };
            for &b in &buf[..n] {
                if sq[b as usize] && prev == Some(b) {
                    continue;
                }
                if let Err(e) = out.write_all(&[b]) {
                    eprintln!("tr: stdout: {e}");
                    return ExitCode::FAILURE;
                }
                prev = Some(b);
            }
        }
    } else {
        let Some(ref s2e) = set2_elems else {
            return usage();
        };
        let set2 = flatten_set2(s2e, set1.len());
        if set2.is_empty() && !set1.is_empty() {
            eprintln!("tr: empty string2");
            return ExitCode::FAILURE;
        }
        let mut map = [0u8; 256];
        for b in 0..=255u8 {
            map[b as usize] = b;
        }
        for (idx, &src) in set1.iter().enumerate() {
            let dst = set2.get(idx).copied().unwrap_or_else(|| *set2.last().unwrap());
            map[src as usize] = dst;
        }
        let mut sq = [false; 256];
        if sflag {
            for &b in &set2 {
                sq[b as usize] = true;
            }
        }
        let mut prev: Option<u8> = None;
        loop {
            let n = match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) => {
                    eprintln!("tr: stdin: {e}");
                    return ExitCode::FAILURE;
                }
            };
            for &b in &buf[..n] {
                let mapped = map[b as usize];
                if sflag && sq[mapped as usize] && prev == Some(mapped) {
                    continue;
                }
                if let Err(e) = out.write_all(&[mapped]) {
                    eprintln!("tr: stdout: {e}");
                    return ExitCode::FAILURE;
                }
                prev = Some(mapped);
            }
        }
    }

    let _ = out.flush();
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_ranges_and_classes() {
        let s = flatten_set1(&parse_set(b"a-d").unwrap(), false);
        assert_eq!(s, b"abcd");
        let d = flatten_set1(&parse_set(b"[:digit:]").unwrap(), false);
        assert_eq!(d, b"0123456789");
    }
}
