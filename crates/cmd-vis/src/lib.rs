use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::process::ExitCode;

use robust_core::enter_sandbox;

#[derive(Default)]
struct VisOpts {
    cstyle: bool,  // -c
    http: bool,    // -h
    nl_dollar: bool, // -l
    octal: bool,   // -o
    tabs: bool,    // -t
    white: bool,   // -w
    no_bs: bool,   // -n
}

fn usage_vis() -> ExitCode {
    eprintln!("usage: vis [-chlnostw] [file ...]");
    ExitCode::FAILURE
}

fn usage_unvis() -> ExitCode {
    eprintln!("usage: unvis [-h] [file ...]");
    ExitCode::FAILURE
}

fn encode_vis(data: &[u8], opts: &VisOpts) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() * 2);
    for &b in data {
        if opts.http {
            let safe = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~');
            if safe {
                out.push(b);
            } else {
                out.extend_from_slice(format!("%{b:02X}").as_bytes());
            }
            continue;
        }
        if opts.nl_dollar && b == b'\n' {
            out.extend_from_slice(b"\\$\n");
            continue;
        }
        if b == b'\\' && !opts.no_bs {
            out.extend_from_slice(b"\\\\");
            continue;
        }
        if b == b'\n' && !opts.white {
            out.push(b'\n');
            continue;
        }
        if b == b'\t' && !opts.tabs && !opts.white {
            out.push(b'\t');
            continue;
        }
        if b == b' ' && !opts.white {
            out.push(b' ');
            continue;
        }
        if (0x21..=0x7e).contains(&b) {
            out.push(b);
            continue;
        }
        if opts.octal {
            out.extend_from_slice(format!("\\{b:03o}").as_bytes());
            continue;
        }
        if opts.cstyle {
            match b {
                b'\n' => { out.extend_from_slice(b"\\n"); continue; }
                b'\r' => { out.extend_from_slice(b"\\r"); continue; }
                b'\t' => { out.extend_from_slice(b"\\t"); continue; }
                0x08 => { out.extend_from_slice(b"\\b"); continue; }
                0x0c => { out.extend_from_slice(b"\\f"); continue; }
                0x0b => { out.extend_from_slice(b"\\v"); continue; }
                0x07 => { out.extend_from_slice(b"\\a"); continue; }
                b' ' => { out.extend_from_slice(b"\\s"); continue; }
                0x00 => { out.extend_from_slice(b"\\0"); continue; }
                _ => {}
            }
        }
        if b < 0x20 {
            out.extend_from_slice(b"\\^");
            out.push(b + b'@');
        } else if b == 0x7f {
            out.extend_from_slice(b"\\^?");
        } else if b >= 0x80 {
            let lo = b & 0x7f;
            if lo < 0x20 {
                out.extend_from_slice(b"\\M^");
                out.push(lo + b'@');
            } else if lo == 0x7f {
                out.extend_from_slice(b"\\M^?");
            } else {
                out.extend_from_slice(b"\\M-");
                out.push(lo);
            }
        } else {
            out.extend_from_slice(format!("\\{b:03o}").as_bytes());
        }
    }
    out
}

pub fn decode_vis(data: &[u8], http: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        if http {
            if data[i] == b'%' && i + 2 < data.len() {
                if let Ok(s) = std::str::from_utf8(&data[i + 1..i + 3]) {
                    if let Ok(v) = u8::from_str_radix(s, 16) {
                        out.push(v);
                        i += 3;
                        continue;
                    }
                }
            } else if data[i] == b'+' {
                out.push(b' ');
                i += 1;
                continue;
            }
            out.push(data[i]);
            i += 1;
            continue;
        }
        if data[i] != b'\\' || i + 1 >= data.len() {
            out.push(data[i]);
            i += 1;
            continue;
        }
        i += 1;
        match data[i] {
            b'\\' => { out.push(b'\\'); i += 1; }
            b'n' => { out.push(b'\n'); i += 1; }
            b'r' => { out.push(b'\r'); i += 1; }
            b't' => { out.push(b'\t'); i += 1; }
            b'b' => { out.push(0x08); i += 1; }
            b'f' => { out.push(0x0c); i += 1; }
            b'v' => { out.push(0x0b); i += 1; }
            b'a' => { out.push(0x07); i += 1; }
            b's' => { out.push(b' '); i += 1; }
            b'$' => { i += 1; } // hidden newline marker
            b'^' if i + 1 < data.len() => {
                let c = data[i + 1];
                if c == b'?' {
                    out.push(0x7f);
                } else {
                    out.push(c & 0x1f);
                }
                i += 2;
            }
            b'M' if i + 2 < data.len() && data[i + 1] == b'-' => {
                out.push(data[i + 2] | 0x80);
                i += 3;
            }
            b'M' if i + 2 < data.len() && data[i + 1] == b'^' => {
                let c = data[i + 2];
                let lo = if c == b'?' { 0x7f } else { c & 0x1f };
                out.push(lo | 0x80);
                i += 3;
            }
            b'0'..=b'7' => {
                let mut val = (data[i] - b'0') as u16;
                i += 1;
                for _ in 0..2 {
                    if i < data.len() && matches!(data[i], b'0'..=b'7') {
                        val = val * 8 + (data[i] - b'0') as u16;
                        i += 1;
                    } else {
                        break;
                    }
                }
                out.push((val & 0xff) as u8);
            }
            other => {
                out.push(other);
                i += 1;
            }
        }
    }
    out
}

fn read_inputs(files: &[PathBuf]) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    if files.is_empty() {
        let _ = enter_sandbox();
        io::stdin()
            .read_to_end(&mut buf)
            .map_err(|e| format!("stdin: {e}"))?;
    } else {
        for p in files {
            if p.as_os_str() == "-" {
                io::stdin()
                    .read_to_end(&mut buf)
                    .map_err(|e| format!("stdin: {e}"))?;
            } else {
                let mut f = File::open(p).map_err(|e| format!("{}: {e}", p.display()))?;
                f.read_to_end(&mut buf)
                    .map_err(|e| format!("{}: {e}", p.display()))?;
            }
        }
    }
    Ok(buf)
}

pub fn run_vis(args: &[OsString]) -> ExitCode {
    let mut opts = VisOpts::default();
    let mut files: Vec<PathBuf> = Vec::new();
    let mut parsing = true;
    for arg in args {
        if parsing {
            let b = arg.as_bytes();
            if b == b"--" {
                parsing = false;
                continue;
            }
            if b.len() > 1 && b[0] == b'-' {
                for &ch in &b[1..] {
                    match ch {
                        b'c' => opts.cstyle = true,
                        b'h' => opts.http = true,
                        b'l' => opts.nl_dollar = true,
                        b'n' => opts.no_bs = true,
                        b'o' => opts.octal = true,
                        b't' => opts.tabs = true,
                        b'w' => opts.white = true,
                        b'f' | b's' => {}
                        other => {
                            eprintln!("vis: illegal option -- {}", other as char);
                            return usage_vis();
                        }
                    }
                }
                continue;
            }
            parsing = false;
        }
        files.push(PathBuf::from(arg));
    }

    let data = match read_inputs(&files) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("vis: {e}");
            return ExitCode::FAILURE;
        }
    };
    let encoded = encode_vis(&data, &opts);
    let _ = io::stdout().write_all(&encoded);
    ExitCode::SUCCESS
}

pub fn run_unvis(args: &[OsString]) -> ExitCode {
    let mut http = false;
    let mut files: Vec<PathBuf> = Vec::new();
    let mut parsing = true;
    for arg in args {
        if parsing {
            let b = arg.as_bytes();
            if b == b"--" {
                parsing = false;
                continue;
            }
            if b.len() > 1 && b[0] == b'-' {
                for &ch in &b[1..] {
                    match ch {
                        b'h' => http = true,
                        other => {
                            eprintln!("unvis: illegal option -- {}", other as char);
                            return usage_unvis();
                        }
                    }
                }
                continue;
            }
            parsing = false;
        }
        files.push(PathBuf::from(arg));
    }

    let data = match read_inputs(&files) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("unvis: {e}");
            return ExitCode::FAILURE;
        }
    };
    let decoded = decode_vis(&data, http);
    let _ = io::stdout().write_all(&decoded);
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vis_unvis_roundtrip() {
        let orig = b"hello\t\x00\x07\xffworld\n";
        let enc = encode_vis(orig, &VisOpts { cstyle: true, ..Default::default() });
        let dec = decode_vis(&enc, false);
        assert_eq!(dec, orig);
    }
}
