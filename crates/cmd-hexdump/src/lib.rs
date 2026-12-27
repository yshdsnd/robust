use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::process::ExitCode;

use robust_core::enter_sandbox;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HexMode {
    TwoByteHex, // default / -x
    OneByteOct, // -b
    OneByteChr, // -c
    Canonical,  // -C / hd
    TwoByteDec, // -d
    TwoByteOct, // -o
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AddrRadix {
    Octal,
    Decimal,
    Hex,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OdFmt {
    NamedChar,       // a
    EscapedChar,     // c
    Octal(usize),    // o1, o2, o4, o8
    Signed(usize),   // d1, d2, d4, d8
    Unsigned(usize), // u1, u2, u4, u8
    Hex(usize),      // x1, x2, x4, x8
}

fn usage_hexdump() -> ExitCode {
    eprintln!("usage: hexdump [-bcCdovx] [-n length] [-s skip] [file ...]");
    ExitCode::FAILURE
}

fn usage_od() -> ExitCode {
    eprintln!("usage: od [-aBbcDdeFfHhIiLlOosvXx] [-A base] [-j skip] [-N length] [-t type] [file ...]");
    ExitCode::FAILURE
}

fn parse_offset(s: &str) -> Result<u64, String> {
    if s.is_empty() {
        return Err("empty number".to_string());
    }
    let last = s.as_bytes()[s.len() - 1];
    let (num_str, mult): (&str, u64) = match last {
        b'b' => (&s[..s.len() - 1], 512),
        b'k' | b'K' => (&s[..s.len() - 1], 1024),
        b'm' | b'M' => (&s[..s.len() - 1], 1024 * 1024),
        _ => (s, 1),
    };
    let n = if let Some(hex) = num_str.strip_prefix("0x").or_else(|| num_str.strip_prefix("0X")) {
        u64::from_str_radix(hex, 16).map_err(|_| format!("bad number: {s}"))?
    } else if num_str.len() > 1 && num_str.starts_with('0') {
        u64::from_str_radix(&num_str[1..], 8).map_err(|_| format!("bad number: {s}"))?
    } else {
        num_str.parse::<u64>().map_err(|_| format!("bad number: {s}"))?
    };
    n.checked_mul(mult).ok_or_else(|| format!("overflow: {s}"))
}

fn read_stream_slice(
    files: &[PathBuf],
    skip: u64,
    length: Option<u64>,
) -> Result<(Vec<u8>, bool), String> {
    let mut raw = Vec::new();
    let mut had_err = false;
    let mut skipped = 0u64;
    let limit = length.unwrap_or(u64::MAX);

    let mut feed = |r: &mut dyn Read| -> io::Result<()> {
        let mut buf = [0u8; 8192];
        loop {
            if raw.len() as u64 >= limit {
                break;
            }
            let n = r.read(&mut buf)?;
            if n == 0 {
                break;
            }
            let mut start = 0usize;
            if skipped < skip {
                let need = (skip - skipped).min(n as u64) as usize;
                skipped += need as u64;
                start = need;
            }
            if start < n {
                let rem = (limit - raw.len() as u64).min((n - start) as u64) as usize;
                raw.extend_from_slice(&buf[start..start + rem]);
            }
        }
        Ok(())
    };

    if files.is_empty() {
        let _ = enter_sandbox();
        let stdin = io::stdin();
        let mut lock = stdin.lock();
        if let Err(e) = feed(&mut lock) {
            return Err(format!("stdin: {e}"));
        }
    } else {
        for p in files {
            if p.as_os_str() == "-" {
                let stdin = io::stdin();
                let mut lock = stdin.lock();
                if let Err(e) = feed(&mut lock) {
                    eprintln!("hexdump: stdin: {e}");
                    had_err = true;
                }
            } else {
                match File::open(p) {
                    Ok(mut f) => {
                        if let Err(e) = feed(&mut f) {
                            eprintln!("hexdump: {}: {e}", p.display());
                            had_err = true;
                        }
                    }
                    Err(e) => {
                        eprintln!("hexdump: {}: {e}", p.display());
                        had_err = true;
                    }
                }
            }
        }
    }

    Ok((raw, had_err))
}

fn escape_char(b: u8) -> String {
    match b {
        0 => " \\0".to_string(),
        0x07 => " \\a".to_string(),
        0x08 => " \\b".to_string(),
        0x09 => " \\t".to_string(),
        0x0a => " \\n".to_string(),
        0x0b => " \\v".to_string(),
        0x0c => " \\f".to_string(),
        0x0d => " \\r".to_string(),
        0x20..=0x7e => format!("  {}", b as char),
        _ => format!("{b:03o}"),
    }
}

fn named_char(b: u8) -> &'static str {
    const NAMES: [&str; 33] = [
        "nul", "soh", "stx", "etx", "eot", "enq", "ack", "bel", " bs", " ht", " nl", " vt", " ff",
        " cr", " so", " si", "dle", "dc1", "dc2", "dc3", "dc4", "nak", "syn", "etb", "can", " em",
        "sub", "esc", " fs", " gs", " rs", " us", " sp",
    ];
    let lo = (b & 0x7f) as usize;
    if lo < NAMES.len() {
        NAMES[lo]
    } else if lo == 0x7f {
        "del"
    } else {
        ""
    }
}

fn format_hexdump_line(offset: u64, chunk: &[u8], mode: HexMode) -> String {
    match mode {
        HexMode::Canonical => {
            let mut s = format!("{offset:08x}  ");
            for i in 0..16 {
                if i == 8 {
                    s.push(' ');
                }
                if i < chunk.len() {
                    s.push_str(&format!("{:02x} ", chunk[i]));
                } else {
                    s.push_str("   ");
                }
            }
            s.push_str(" |");
            for &b in chunk {
                if (0x20..=0x7e).contains(&b) {
                    s.push(b as char);
                } else {
                    s.push('.');
                }
            }
            s.push('|');
            s
        }
        HexMode::OneByteOct => {
            let mut s = format!("{offset:07x}");
            for &b in chunk {
                s.push_str(&format!(" {b:03o}"));
            }
            for _ in chunk.len()..16 {
                s.push_str("    ");
            }
            s
        }
        HexMode::OneByteChr => {
            let mut s = format!("{offset:07x}");
            for &b in chunk {
                s.push_str(&format!(" {}", escape_char(b)));
            }
            for _ in chunk.len()..16 {
                s.push_str("    ");
            }
            s
        }
        HexMode::TwoByteHex | HexMode::TwoByteDec | HexMode::TwoByteOct => {
            let mut s = format!("{offset:07x}");
            let mut i = 0;
            let mut cols = 0;
            while i < chunk.len() {
                let lo = chunk[i] as u16;
                let hi = if i + 1 < chunk.len() {
                    chunk[i + 1] as u16
                } else {
                    0
                };
                let val = lo | (hi << 8);
                match mode {
                    HexMode::TwoByteHex => s.push_str(&format!("    {val:04x}")),
                    HexMode::TwoByteDec => s.push_str(&format!("   {val:05}")),
                    HexMode::TwoByteOct => s.push_str(&format!("  {val:06o}")),
                    _ => unreachable!(),
                }
                i += 2;
                cols += 1;
            }
            for _ in cols..8 {
                s.push_str("        ");
            }
            s
        }
    }
}

fn run_hexdump_common(args: &[OsString], default_mode: HexMode) -> ExitCode {
    let mut mode = default_mode;
    let mut verbose = false;
    let mut skip = 0u64;
    let mut length: Option<u64> = None;
    let mut files: Vec<PathBuf> = Vec::new();

    let mut i = 0;
    let mut parsing_opts = true;
    while i < args.len() {
        if parsing_opts {
            let b = args[i].as_bytes();
            if b == b"--" {
                parsing_opts = false;
                i += 1;
                continue;
            }
            if b.len() > 1 && b[0] == b'-' {
                let mut j = 1;
                while j < b.len() {
                    match b[j] {
                        b'b' => mode = HexMode::OneByteOct,
                        b'c' => mode = HexMode::OneByteChr,
                        b'C' => mode = HexMode::Canonical,
                        b'd' => mode = HexMode::TwoByteDec,
                        b'o' => mode = HexMode::TwoByteOct,
                        b'x' => mode = HexMode::TwoByteHex,
                        b'v' => verbose = true,
                        b'n' | b's' => {
                            let opt = b[j];
                            let val = if j + 1 < b.len() {
                                String::from_utf8_lossy(&b[j + 1..]).into_owned()
                            } else if i + 1 < args.len() {
                                i += 1;
                                args[i].to_string_lossy().into_owned()
                            } else {
                                return usage_hexdump();
                            };
                            match parse_offset(&val) {
                                Ok(v) => {
                                    if opt == b'n' {
                                        length = Some(v);
                                    } else {
                                        skip = v;
                                    }
                                }
                                Err(e) => {
                                    eprintln!("hexdump: {e}");
                                    return ExitCode::FAILURE;
                                }
                            }
                            break;
                        }
                        other => {
                            eprintln!("hexdump: illegal option -- {}", other as char);
                            return usage_hexdump();
                        }
                    }
                    j += 1;
                }
                i += 1;
                continue;
            }
            parsing_opts = false;
        }
        files.push(PathBuf::from(&args[i]));
        i += 1;
    }

    let (data, had_err) = match read_stream_slice(&files, skip, length) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("hexdump: {e}");
            return ExitCode::FAILURE;
        }
    };

    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());
    let mut prev_chunk: Option<&[u8]> = None;
    let mut skipped_dup = false;

    for (idx, chunk) in data.chunks(16).enumerate() {
        let off = skip + (idx as u64) * 16;
        if !verbose && prev_chunk == Some(chunk) && chunk.len() == 16 {
            if !skipped_dup {
                let _ = writeln!(out, "*");
                skipped_dup = true;
            }
            continue;
        }
        skipped_dup = false;
        prev_chunk = Some(chunk);
        let _ = writeln!(out, "{}", format_hexdump_line(off, chunk, mode));
    }

    if !data.is_empty() {
        let end_off = skip + data.len() as u64;
        if mode == HexMode::Canonical {
            let _ = writeln!(out, "{end_off:08x}");
        } else {
            let _ = writeln!(out, "{end_off:07x}");
        }
    }
    let _ = out.flush();

    if had_err {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

pub fn run(args: &[OsString]) -> ExitCode {
    run_hexdump_common(args, HexMode::TwoByteHex)
}

pub fn run_hd(args: &[OsString]) -> ExitCode {
    run_hexdump_common(args, HexMode::Canonical)
}

fn format_od_addr(off: u64, radix: AddrRadix) -> String {
    match radix {
        AddrRadix::Octal => format!("{off:07o}"),
        AddrRadix::Decimal => format!("{off:07}"),
        AddrRadix::Hex => format!("{off:07x}"),
        AddrRadix::None => String::new(),
    }
}

fn is_utf8_locale() -> bool {
    for var in ["LC_ALL", "LC_CTYPE", "LANG"] {
        if let Ok(val) = std::env::var(var) {
            if !val.is_empty() {
                let lower = val.to_ascii_lowercase();
                return lower.contains("utf-8") || lower.contains("utf8");
            }
        }
    }
    false
}

fn build_od_escaped_slots(data: &[u8], utf8: bool) -> Vec<String> {
    let mut slots = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        let b = data[i];
        if utf8 && b >= 0x80 {
            let max_len = (data.len() - i).min(4);
            let mut matched = None;
            for len in 2..=max_len {
                if let Ok(s) = std::str::from_utf8(&data[i..i + len]) {
                    if let Some(ch) = s.chars().next() {
                        if ch.len_utf8() == len && !ch.is_control() {
                            matched = Some((ch, len));
                            break;
                        }
                    }
                }
            }
            if let Some((ch, len)) = matched {
                slots.push(format!("   {ch}"));
                for _ in 1..len {
                    slots.push("  **".to_string());
                }
                i += len;
                continue;
            }
        }
        slots.push(format!(" {}", escape_char(b)));
        i += 1;
    }
    slots
}

fn format_od_row(chunk: &[u8], fmt: OdFmt, escaped_slots: Option<&[String]>) -> String {
    let mut s = String::new();
    match fmt {
        OdFmt::NamedChar => {
            for &b in chunk {
                let name = named_char(b);
                if name.is_empty() {
                    s.push_str(&format!("   {}", (b & 0x7f) as char));
                } else {
                    s.push_str(&format!(" {name}"));
                }
            }
        }
        OdFmt::EscapedChar => {
            s.push(' ');
            if let Some(slots) = escaped_slots {
                for slot in slots {
                    s.push_str(slot);
                }
            } else {
                for &b in chunk {
                    s.push_str(&format!(" {}", escape_char(b)));
                }
            }
            for _ in chunk.len()..16 {
                s.push_str("    ");
            }
        }
        OdFmt::Octal(sz) | OdFmt::Signed(sz) | OdFmt::Unsigned(sz) | OdFmt::Hex(sz) => {
            let mut i = 0;
            while i < chunk.len() {
                let mut bytes = [0u8; 8];
                let take = sz.min(chunk.len() - i);
                bytes[..take].copy_from_slice(&chunk[i..i + take]);
                match fmt {
                    OdFmt::Octal(1) => s.push_str(&format!(" {:03o}", bytes[0])),
                    OdFmt::Octal(2) => s.push_str(&format!(" {:06o}", u16::from_ne_bytes([bytes[0], bytes[1]]))),
                    OdFmt::Octal(4) => s.push_str(&format!(" {:011o}", u32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))),
                    OdFmt::Octal(_) => s.push_str(&format!(" {:022o}", u64::from_ne_bytes(bytes))),
                    OdFmt::Hex(1) => s.push_str(&format!(" {:02x}", bytes[0])),
                    OdFmt::Hex(2) => s.push_str(&format!(" {:04x}", u16::from_ne_bytes([bytes[0], bytes[1]]))),
                    OdFmt::Hex(4) => s.push_str(&format!(" {:08x}", u32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))),
                    OdFmt::Hex(_) => s.push_str(&format!(" {:016x}", u64::from_ne_bytes(bytes))),
                    OdFmt::Unsigned(1) => s.push_str(&format!(" {:3}", bytes[0])),
                    OdFmt::Unsigned(2) => s.push_str(&format!(" {:5}", u16::from_ne_bytes([bytes[0], bytes[1]]))),
                    OdFmt::Unsigned(4) => s.push_str(&format!(" {:10}", u32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))),
                    OdFmt::Unsigned(_) => s.push_str(&format!(" {:20}", u64::from_ne_bytes(bytes))),
                    OdFmt::Signed(1) => s.push_str(&format!(" {:4}", bytes[0] as i8)),
                    OdFmt::Signed(2) => s.push_str(&format!(" {:6}", i16::from_ne_bytes([bytes[0], bytes[1]]))),
                    OdFmt::Signed(4) => s.push_str(&format!(" {:11}", i32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))),
                    OdFmt::Signed(_) => s.push_str(&format!(" {:20}", i64::from_ne_bytes(bytes))),
                    _ => unreachable!(),
                }
                i += sz;
            }
        }
    }
    s
}

fn parse_od_types(spec: &str) -> Result<Vec<OdFmt>, String> {
    let chars: Vec<char> = spec.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        match c {
            'a' => out.push(OdFmt::NamedChar),
            'c' => out.push(OdFmt::EscapedChar),
            'd' | 'o' | 'u' | 'x' => {
                let sz = if i < chars.len() && chars[i].is_ascii_digit() {
                    let d = (chars[i] as u8 - b'0') as usize;
                    i += 1;
                    match d {
                        1 | 2 | 4 | 8 => d,
                        _ => return Err(format!("invalid size {d} in -t {spec}")),
                    }
                } else {
                    4
                };
                out.push(match c {
                    'd' => OdFmt::Signed(sz),
                    'o' => OdFmt::Octal(sz),
                    'u' => OdFmt::Unsigned(sz),
                    'x' => OdFmt::Hex(sz),
                    other => {
                        eprintln!("hexdump: illegal option -- {other}");
                        unreachable!()
                    }
                });
            }
            other => {
                eprintln!("hexdump: illegal option -- {other}");
                return Err(format!("invalid type `{c}' in -t {spec}"))
            }
        }
    }
    Ok(out)
}

pub fn run_od(args: &[OsString]) -> ExitCode {
    let mut radix = AddrRadix::Octal;
    let mut fmts: Vec<OdFmt> = Vec::new();
    let mut skip = 0u64;
    let mut length: Option<u64> = None;
    let mut verbose = false;
    let mut files: Vec<PathBuf> = Vec::new();

    let mut i = 0;
    let mut parsing_opts = true;
    while i < args.len() {
        if parsing_opts {
            let b = args[i].as_bytes();
            if b == b"--" {
                parsing_opts = false;
                i += 1;
                continue;
            }
            if b.len() > 1 && b[0] == b'-' {
                let mut j = 1;
                while j < b.len() {
                    match b[j] {
                        b'a' => fmts.push(OdFmt::NamedChar),
                        b'b' => fmts.push(OdFmt::Octal(1)),
                        b'c' => fmts.push(OdFmt::EscapedChar),
                        b'd' => fmts.push(OdFmt::Unsigned(2)),
                        b'o' | b'B' => fmts.push(OdFmt::Octal(2)),
                        b'O' => fmts.push(OdFmt::Octal(4)),
                        b'x' | b'h' => fmts.push(OdFmt::Hex(2)),
                        b'X' | b'H' => fmts.push(OdFmt::Hex(4)),
                        b'i' | b's' => fmts.push(OdFmt::Signed(2)),
                        b'I' | b'L' | b'l' => fmts.push(OdFmt::Signed(4)),
                        b'D' => fmts.push(OdFmt::Unsigned(4)),
                        b'v' => verbose = true,
                        b'A' | b'j' | b'N' | b't' => {
                            let opt = b[j];
                            let val = if j + 1 < b.len() {
                                String::from_utf8_lossy(&b[j + 1..]).into_owned()
                            } else if i + 1 < args.len() {
                                i += 1;
                                args[i].to_string_lossy().into_owned()
                            } else {
                                return usage_od();
                            };
                            match opt {
                                b'A' => match val.as_str() {
                                    "d" => radix = AddrRadix::Decimal,
                                    "o" => radix = AddrRadix::Octal,
                                    "x" => radix = AddrRadix::Hex,
                                    "n" => radix = AddrRadix::None,
                                    _ => return usage_od(),
                                },
                                b'j' => match parse_offset(&val) {
                                    Ok(v) => skip = v,
                                    Err(e) => {
                                        eprintln!("od: {e}");
                                        return ExitCode::FAILURE;
                                    }
                                },
                                b'N' => match parse_offset(&val) {
                                    Ok(v) => length = Some(v),
                                    Err(e) => {
                                        eprintln!("od: {e}");
                                        return ExitCode::FAILURE;
                                    }
                                },
                                b't' => match parse_od_types(&val) {
                                    Ok(mut v) => fmts.append(&mut v),
                                    Err(e) => {
                                        eprintln!("od: {e}");
                                        return ExitCode::FAILURE;
                                    }
                                },
                                _ => unreachable!(),
                            }
                            break;
                        }
                        other => {
                            eprintln!("od: illegal option -- {}", other as char);
                            return usage_od();
                        }
                    }
                    j += 1;
                }
                i += 1;
                continue;
            }
            parsing_opts = false;
        }
        files.push(PathBuf::from(&args[i]));
        i += 1;
    }

    if fmts.is_empty() {
        fmts.push(OdFmt::Octal(2));
    }

    let (data, had_err) = match read_stream_slice(&files, skip, length) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("od: {e}");
            return ExitCode::FAILURE;
        }
    };

    let escaped_all = if fmts.contains(&OdFmt::EscapedChar) {
        Some(build_od_escaped_slots(&data, is_utf8_locale()))
    } else {
        None
    };

    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());
    let mut prev_chunk: Option<&[u8]> = None;
    let mut skipped_dup = false;

    for (idx, chunk) in data.chunks(16).enumerate() {
        let off = skip + (idx as u64) * 16;
        if !verbose && prev_chunk == Some(chunk) && chunk.len() == 16 {
            if !skipped_dup {
                let _ = writeln!(out, "*");
                skipped_dup = true;
            }
            continue;
        }
        skipped_dup = false;
        prev_chunk = Some(chunk);

        let chunk_slots = escaped_all
            .as_deref()
            .map(|all| &all[idx * 16..idx * 16 + chunk.len()]);

        for (fi, &fmt) in fmts.iter().enumerate() {
            let addr = if fi == 0 {
                format_od_addr(off, radix)
            } else if radix == AddrRadix::None {
                String::new()
            } else {
                "       ".to_string()
            };
            let _ = writeln!(out, "{addr}{}", format_od_row(chunk, fmt, chunk_slots));
        }
    }

    if radix != AddrRadix::None {
        let _ = writeln!(out, "{}", format_od_addr(skip + data.len() as u64, radix));
    }
    let _ = out.flush();

    if had_err {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_hd_line() {
        let line = format_hexdump_line(0, b"hello\n", HexMode::Canonical);
        assert!(line.starts_with("00000000  68 65 6c 6c 6f 0a"));
        assert!(line.ends_with("|hello.|"));
    }
}
