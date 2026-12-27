use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::ExitCode;

use robust_core::CmdResult;

const B64_ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(input: &[u8], wrap: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len().div_ceil(3) * 4 + input.len() / 57 + 2);
    let mut col = 0usize;

    let push_byte = |b: u8, out: &mut Vec<u8>, col: &mut usize| {
        out.push(b);
        if wrap > 0 {
            *col += 1;
            if *col >= wrap {
                out.push(b'\n');
                *col = 0;
            }
        }
    };

    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = if chunk.len() > 1 { chunk[1] } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] } else { 0 };

        let c0 = B64_ALPHABET[(b0 >> 2) as usize];
        let c1 = B64_ALPHABET[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize];
        let c2 = if chunk.len() > 1 {
            B64_ALPHABET[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize]
        } else {
            b'='
        };
        let c3 = if chunk.len() > 2 {
            B64_ALPHABET[(b2 & 0x3f) as usize]
        } else {
            b'='
        };

        push_byte(c0, &mut out, &mut col);
        push_byte(c1, &mut out, &mut col);
        push_byte(c2, &mut out, &mut col);
        push_byte(c3, &mut out, &mut col);
    }

    if wrap > 0 && col > 0 {
        out.push(b'\n');
    }
    out
}

fn b64_val(b: u8) -> Option<u8> {
    match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

pub fn base64_decode(input: &[u8]) -> Result<Vec<u8>, &'static str> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut quad = [0u8; 4];
    let mut qlen = 0usize;
    let mut pad = 0usize;

    for &b in input {
        if b.is_ascii_whitespace() {
            continue;
        }
        if b == b'=' {
            pad += 1;
            quad[qlen] = 0;
            qlen += 1;
        } else if let Some(v) = b64_val(b) {
            if pad > 0 {
                return Err("invalid base64 padding");
            }
            quad[qlen] = v;
            qlen += 1;
        } else {
            return Err("invalid base64 character");
        }

        if qlen == 4 {
            let n = (u32::from(quad[0]) << 18)
                | (u32::from(quad[1]) << 12)
                | (u32::from(quad[2]) << 6)
                | u32::from(quad[3]);
            out.push(((n >> 16) & 0xff) as u8);
            if pad < 2 {
                out.push(((n >> 8) & 0xff) as u8);
            }
            if pad < 1 {
                out.push((n & 0xff) as u8);
            }
            qlen = 0;
            pad = 0;
        }
    }

    if qlen != 0 {
        return Err("truncated base64 input");
    }
    Ok(out)
}

fn uu_enc_byte(v: u8) -> u8 {
    let v = v & 0x3f;
    if v == 0 { b'`' } else { v + 0x20 }
}

fn uu_dec_byte(b: u8) -> u8 {
    b.wrapping_sub(0x20) & 0x3f
}

fn write_uuencode<W: Write>(data: &[u8], mode: u32, name: &str, base64_mode: bool, out: &mut W) -> io::Result<()> {
    if base64_mode {
        writeln!(out, "begin-base64 {:o} {name}", mode & 0o777)?;
        let encoded = base64_encode(data, 76);
        out.write_all(&encoded)?;
        writeln!(out, "====")?;
    } else {
        writeln!(out, "begin {:o} {name}", mode & 0o777)?;
        for chunk in data.chunks(45) {
            out.write_all(&[uu_enc_byte(chunk.len() as u8)])?;
            for triple in chunk.chunks(3) {
                let b0 = triple[0];
                let b1 = if triple.len() > 1 { triple[1] } else { 0 };
                let b2 = if triple.len() > 2 { triple[2] } else { 0 };
                let out4 = [
                    uu_enc_byte(b0 >> 2),
                    uu_enc_byte(((b0 & 0x03) << 4) | (b1 >> 4)),
                    uu_enc_byte(((b1 & 0x0f) << 2) | (b2 >> 6)),
                    uu_enc_byte(b2 & 0x3f),
                ];
                out.write_all(&out4)?;
            }
            out.write_all(b"\n")?;
        }
        writeln!(out, "`")?;
        writeln!(out, "end")?;
    }
    out.flush()
}

pub fn run_base64(args: &[OsString]) -> CmdResult {
    let mut decode = false;
    let mut wrap: usize = 76;
    let mut i = 0;

    while i < args.len() {
        let s = args[i].to_string_lossy();
        if s == "--" {
            i += 1;
            break;
        }
        if !s.starts_with('-') || s == "-" {
            break;
        }
        if s == "--help" {
            println!("usage: base64 [-w col | --wrap=col] [-d | --decode] [FILE]");
            println!("       base64 --help");
            println!("       base64 --version");
            return ExitCode::SUCCESS;
        } else if s == "--version" {
            println!("base64 (robust) {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        } else if s == "-d" || s == "-D" || s == "--decode" {
            decode = true;
        } else if let Some(val) = s.strip_prefix("--wrap=") {
            match val.parse::<usize>() {
                Ok(w) => wrap = w,
                Err(_) => {
                    eprintln!("base64: invalid wrap size: {val}");
                    return ExitCode::FAILURE;
                }
            }
        } else if s == "-w" || s == "--wrap" {
            i += 1;
            if i >= args.len() {
                eprintln!("usage: base64 [-w col | --wrap=col] [-d | --decode] [FILE]");
                return ExitCode::FAILURE;
            }
            let val = args[i].to_string_lossy();
            match val.parse::<usize>() {
                Ok(w) => wrap = w,
                Err(_) => {
                    eprintln!("base64: invalid wrap size: {val}");
                    return ExitCode::FAILURE;
                }
            }
        } else if let Some(rest) = s.strip_prefix("-w") {
            match rest.parse::<usize>() {
                Ok(w) => wrap = w,
                Err(_) => {
                    eprintln!("base64: invalid wrap size: {rest}");
                    return ExitCode::FAILURE;
                }
            }
        } else {
            eprintln!("base64: illegal option -- {}", s.chars().nth(1).unwrap_or('?'));
            eprintln!("usage: base64 [-w col | --wrap=col] [-d | --decode] [FILE]");
            return ExitCode::FAILURE;
        }
        i += 1;
    }

    if args.len().saturating_sub(i) > 1 {
        eprintln!("usage: base64 [-w col | --wrap=col] [-d | --decode] [FILE]");
        return ExitCode::FAILURE;
    }

    let mut data = Vec::new();
    let read_res = match args.get(i) {
        Some(p) if p != "-" => File::open(Path::new(p)).and_then(|mut f| f.read_to_end(&mut data)),
        _ => {
            let _ = robust_core::enter_sandbox();
            io::stdin().read_to_end(&mut data)
        }
    };
    if let Err(e) = read_res {
        eprintln!("base64: {e}");
        return ExitCode::FAILURE;
    }

    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());
    if decode {
        match base64_decode(&data) {
            Ok(decoded) => {
                if let Err(e) = out.write_all(&decoded).and_then(|()| out.flush()) {
                    eprintln!("base64: stdout: {e}");
                    return ExitCode::FAILURE;
                }
            }
            Err(msg) => {
                eprintln!("base64: {msg}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        let encoded = base64_encode(&data, wrap);
        if let Err(e) = out.write_all(&encoded).and_then(|()| out.flush()) {
            eprintln!("base64: stdout: {e}");
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}

pub fn run_uuencode(args: &[OsString], default_b64: bool) -> CmdResult {
    let prog = if default_b64 { "b64encode" } else { "uuencode" };
    let mut base64_mode = default_b64;
    let mut output_file: Option<OsString> = None;
    let mut i = 0;

    while i < args.len() {
        let s = args[i].to_string_lossy();
        if s == "--" {
            i += 1;
            break;
        }
        if !s.starts_with('-') || s == "-" {
            break;
        }
        if s == "-m" {
            base64_mode = true;
        } else if s == "-o" {
            i += 1;
            if i >= args.len() {
                eprintln!("usage: uuencode [-m] [-o output_file] [file] name");
                return ExitCode::FAILURE;
            }
            output_file = Some(args[i].clone());
        } else {
            eprintln!("{prog}: illegal option -- {}", s.chars().nth(1).unwrap_or('?'));
            eprintln!("usage: uuencode [-m] [-o output_file] [file] name");
            return ExitCode::FAILURE;
        }
        i += 1;
    }

    let rest = &args[i..];
    let (in_file, name) = match rest.len() {
        1 => (None, rest[0].to_string_lossy().into_owned()),
        2 => (Some(&rest[0]), rest[1].to_string_lossy().into_owned()),
        _ => {
            eprintln!("usage: uuencode [-m] [-o output_file] [file] name");
            return ExitCode::FAILURE;
        }
    };

    let mut data = Vec::new();
    let mode = match in_file {
        Some(p) => match File::open(Path::new(p)) {
            Ok(mut f) => {
                let m = f.metadata().map(|md| md.permissions().mode()).unwrap_or(0o644);
                if let Err(e) = f.read_to_end(&mut data) {
                    eprintln!("uuencode: {}: {e}", p.to_string_lossy());
                    return ExitCode::FAILURE;
                }
                m
            }
            Err(e) => {
                eprintln!("uuencode: {}: {e}", p.to_string_lossy());
                return ExitCode::FAILURE;
            }
        },
        None => {
            if let Err(e) = io::stdin().read_to_end(&mut data) {
                eprintln!("uuencode: stdin: {e}");
                return ExitCode::FAILURE;
            }
            0o644
        }
    };

    let mut writer: Box<dyn Write> = match output_file {
        Some(ref p) => match File::create(Path::new(p)) {
            Ok(f) => Box::new(BufWriter::new(f)),
            Err(e) => {
                eprintln!("uuencode: {}: {e}", p.to_string_lossy());
                return ExitCode::FAILURE;
            }
        },
        None => Box::new(BufWriter::new(io::stdout())),
    };

    if let Err(e) = write_uuencode(&data, mode, &name, base64_mode, &mut writer) {
        eprintln!("uuencode: {e}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

pub fn run_uudecode(args: &[OsString], default_b64: bool) -> CmdResult {
    let prog = if default_b64 { "b64decode" } else { "uudecode" };
    let mut to_stdout = false;
    let mut output_file: Option<OsString> = None;
    let mut i = 0;

    while i < args.len() {
        let s = args[i].to_string_lossy();
        if s == "--" {
            i += 1;
            break;
        }
        if !s.starts_with('-') || s == "-" {
            break;
        }
        for ch in s[1..].chars() {
            match ch {
                'p' => to_stdout = true,
                'c' | 'i' | 'm' | 'r' | 's' => {}
                'o' => {
                    i += 1;
                    if i >= args.len() {
                        eprintln!("usage: uudecode [-cimprs] [file ...]");
                        return ExitCode::FAILURE;
                    }
                    output_file = Some(args[i].clone());
                    break;
                }
                other => {
                    eprintln!("{prog}: illegal option -- {other}");
                    eprintln!("usage: uudecode [-cimprs] [file ...]");
                    return ExitCode::FAILURE;
                }
            }
        }
        i += 1;
    }

    let files = &args[i..];
    let in_name = files
        .first()
        .filter(|p| *p != "-")
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "stdin".to_string());
    let reader: Box<dyn Read> = if let Some(p) = files.first() {
        if p == "-" {
            Box::new(io::stdin())
        } else {
            match File::open(Path::new(p)) {
                Ok(f) => Box::new(f),
                Err(e) => {
                    eprintln!("uudecode: {}: {e}", p.to_string_lossy());
                    return ExitCode::FAILURE;
                }
            }
        }
    } else {
        Box::new(io::stdin())
    };

    let mut br = BufReader::new(reader);
    let mut line = String::new();
    let mut is_b64 = false;
    let mut target_name = String::new();
    let mut mode: u32 = 0o644;
    let mut found_header = false;

    loop {
        line.clear();
        match br.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) => {
                eprintln!("uudecode: {e}");
                return ExitCode::FAILURE;
            }
        }
        let trimmed = line.trim_end_matches(['\n', '\r']);
        if let Some(rest) = trimmed.strip_prefix("begin-base64 ") {
            let mut parts = rest.splitn(2, ' ');
            if let (Some(m), Some(n)) = (parts.next(), parts.next()) {
                mode = u32::from_str_radix(m, 8).unwrap_or(0o644);
                target_name = n.to_string();
                is_b64 = true;
                found_header = true;
                break;
            }
        } else if let Some(rest) = trimmed.strip_prefix("begin ") {
            let mut parts = rest.splitn(2, ' ');
            if let (Some(m), Some(n)) = (parts.next(), parts.next()) {
                mode = u32::from_str_radix(m, 8).unwrap_or(0o644);
                target_name = n.to_string();
                is_b64 = false;
                found_header = true;
                break;
            }
        }
    }

    if !found_header {
        eprintln!("uudecode: no \"begin\" line");
        return ExitCode::FAILURE;
    }

    let dest_name = if to_stdout {
        "stdout".to_string()
    } else {
        output_file
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| target_name.clone())
    };

    let mut decoded = Vec::new();
    if is_b64 {
        let mut b64_buf = Vec::new();
        loop {
            line.clear();
            if br.read_line(&mut line).unwrap_or(0) == 0 {
                break;
            }
            let trimmed = line.trim_end_matches(['\n', '\r']);
            if trimmed == "====" {
                break;
            }
            b64_buf.extend_from_slice(trimmed.as_bytes());
        }
        match base64_decode(&b64_buf) {
            Ok(v) => decoded = v,
            Err(msg) => {
                eprintln!("uudecode: {msg}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        loop {
            line.clear();
            if br.read_line(&mut line).unwrap_or(0) == 0 {
                break;
            }
            let trimmed = line.trim_end_matches(['\n', '\r']);
            if trimmed == "end" {
                break;
            }
            let bytes = trimmed.as_bytes();
            if bytes.is_empty() || !(32..=96).contains(&bytes[0]) {
                eprintln!("uudecode: {in_name}: {dest_name}: character out of range: [32-96]");
                return ExitCode::FAILURE;
            }
            let n = uu_dec_byte(bytes[0]) as usize;
            if n == 0 {
                continue;
            }
            let mut produced = 0usize;
            for chunk in bytes[1..].chunks(4) {
                if chunk.len() < 4 {
                    break;
                }
                for &b in chunk {
                    if !(32..=96).contains(&b) {
                        eprintln!(
                            "uudecode: {in_name}: {dest_name}: character out of range: [32-96]"
                        );
                        return ExitCode::FAILURE;
                    }
                }
                let c0 = uu_dec_byte(chunk[0]);
                let c1 = uu_dec_byte(chunk[1]);
                let c2 = uu_dec_byte(chunk[2]);
                let c3 = uu_dec_byte(chunk[3]);
                if produced < n {
                    decoded.push((c0 << 2) | (c1 >> 4));
                    produced += 1;
                }
                if produced < n {
                    decoded.push((c1 << 4) | (c2 >> 2));
                    produced += 1;
                }
                if produced < n {
                    decoded.push((c2 << 6) | c3);
                    produced += 1;
                }
            }
        }
    }

    if to_stdout {
        let stdout = io::stdout();
        let mut out = stdout.lock();
        if let Err(e) = out.write_all(&decoded).and_then(|()| out.flush()) {
            eprintln!("uudecode: stdout: {e}");
            return ExitCode::FAILURE;
        }
    } else {
        let dest = output_file
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or(target_name);
        match File::create(&dest) {
            Ok(mut f) => {
                if let Err(e) = f.write_all(&decoded) {
                    eprintln!("uudecode: {dest}: {e}");
                    return ExitCode::FAILURE;
                }
                let _ = std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(mode & 0o777));
            }
            Err(e) => {
                eprintln!("uudecode: {dest}: {e}");
                return ExitCode::FAILURE;
            }
        }
    }

    ExitCode::SUCCESS
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'A'..=b'F' => Some(b - b'A' + 10),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    }
}

pub fn qp_decode(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'=' {
            if i + 2 < input.len() && input[i + 1] == b'\r' && input[i + 2] == b'\n' {
                i += 3;
                continue;
            }
            if i + 1 < input.len() && input[i + 1] == b'\n' {
                i += 2;
                continue;
            }
            if i + 2 < input.len() {
                if let (Some(hi), Some(lo)) = (hex_val(input[i + 1]), hex_val(input[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(input[i]);
        i += 1;
    }
    out
}

pub fn qp_encode(input: &[u8]) -> Vec<u8> {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = Vec::with_capacity(input.len() + input.len() / 8);
    let mut col = 0usize;
    let mut i = 0;
    while i < input.len() {
        let b = input[i];
        if b == b'\n' {
            out.push(b'\n');
            col = 0;
            i += 1;
            continue;
        }
        let at_eol = i + 1 >= input.len() || input[i + 1] == b'\n' || input[i + 1] == b'\r';
        let needs_enc = b == b'='
            || b > 0x7e
            || (b < 0x20 && b != b'\t')
            || (at_eol && matches!(b, b' ' | b'\t' | b'.'));
        if needs_enc {
            if col + 3 > 75 {
                out.extend_from_slice(b"=\r\n");
                col = 0;
            }
            out.push(b'=');
            out.push(HEX[(b >> 4) as usize]);
            out.push(HEX[(b & 0x0f) as usize]);
            col += 3;
        } else {
            if col + 1 > 75 {
                out.extend_from_slice(b"=\r\n");
                col = 0;
            }
            out.push(b);
            col += 1;
        }
        i += 1;
    }
    out
}

pub fn run_qp(args: &[OsString]) -> CmdResult {
    let mut decode = false;
    let mut output_file: Option<OsString> = None;
    let mut i = 0;

    while i < args.len() {
        let s = args[i].to_string_lossy();
        if s == "--" {
            i += 1;
            break;
        }
        if !s.starts_with('-') || s == "-" {
            break;
        }
        match s.as_ref() {
            "-u" | "-d" => decode = true,
            "-o" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("usage: bintrans qp [-u] [-o outputfile] [file]");
                    return ExitCode::from(64);
                }
                output_file = Some(args[i].clone());
            }
            _ => {
                eprintln!("bintrans: illegal option -- {}", s.chars().nth(1).unwrap_or('?'));
                eprintln!("usage: bintrans qp [-u] [-o outputfile] [file]");
                return ExitCode::from(64);
            }
        }
        i += 1;
    }

    let mut data = Vec::new();
    let read_res = match args.get(i) {
        Some(p) if p != "-" => File::open(Path::new(p)).and_then(|mut f| f.read_to_end(&mut data)),
        _ => io::stdin().read_to_end(&mut data),
    };
    if let Err(e) = read_res {
        eprintln!("bintrans: {e}");
        return ExitCode::FAILURE;
    }

    let res = if decode {
        qp_decode(&data)
    } else {
        qp_encode(&data)
    };

    let mut writer: Box<dyn Write> = match output_file {
        Some(ref p) => match File::create(Path::new(p)) {
            Ok(f) => Box::new(BufWriter::new(f)),
            Err(e) => {
                eprintln!("bintrans: {}: {e}", p.to_string_lossy());
                return ExitCode::FAILURE;
            }
        },
        None => Box::new(BufWriter::new(io::stdout())),
    };

    if let Err(e) = writer.write_all(&res).and_then(|()| writer.flush()) {
        eprintln!("bintrans: {e}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

pub fn run(args: &[OsString]) -> CmdResult {
    let Some(sub) = args.first().and_then(|s| s.to_str()) else {
        eprintln!("usage: bintrans <uuencode | uudecode | b64encode | b64decode | base64 | qp> ...");
        return ExitCode::from(64);
    };
    match sub {
        "base64" => run_base64(&args[1..]),
        "uuencode" => run_uuencode(&args[1..], false),
        "b64encode" => run_uuencode(&args[1..], true),
        "uudecode" => run_uudecode(&args[1..], false),
        "b64decode" => run_uudecode(&args[1..], true),
        "qp" | "quoted-printable" => run_qp(&args[1..]),
        _ => {
            eprintln!("usage: bintrans <uuencode | uudecode | b64encode | b64decode | base64 | qp> ...");
            ExitCode::from(64)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_roundtrip() {
        let enc = base64_encode(b"Hello, ROBUST!", 76);
        assert_eq!(enc, b"SGVsbG8sIFJPQlVTVCE=\n");
        let dec = base64_decode(&enc).unwrap();
        assert_eq!(dec, b"Hello, ROBUST!");
    }
}
