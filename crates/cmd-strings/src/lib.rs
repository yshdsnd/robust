use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::process::ExitCode;

use robust_core::enter_sandbox;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OffsetRadix {
    None,
    Octal,
    Decimal,
    Hex,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Encoding {
    SevenBit, // s (default)
    EightBit, // S
    Utf16Be,  // b
    Utf16Le,  // l
}

fn usage() -> ExitCode {
    eprintln!("usage: strings [-afho] [-e encoding] [-n number] [-t format] [file ...]");
    ExitCode::FAILURE
}

fn is_printable(b: u8, enc: Encoding) -> bool {
    match enc {
        Encoding::SevenBit | Encoding::Utf16Be | Encoding::Utf16Le => {
            b == b'\t' || (0x20..=0x7e).contains(&b)
        }
        Encoding::EightBit => b == b'\t' || (0x20..=0x7e).contains(&b) || b >= 0xa0,
    }
}

fn emit_string(
    out: &mut impl Write,
    file_label: Option<&str>,
    radix: OffsetRadix,
    offset: usize,
    s: &str,
) -> io::Result<()> {
    if let Some(f) = file_label {
        write!(out, "{f}: ")?;
    }
    match radix {
        OffsetRadix::None => {}
        OffsetRadix::Octal => write!(out, "{offset:7o} ")?,
        OffsetRadix::Decimal => write!(out, "{offset:7} ")?,
        OffsetRadix::Hex => write!(out, "{offset:7x} ")?,
    }
    writeln!(out, "{s}")
}

fn scan_bytes(
    data: &[u8],
    min_len: usize,
    enc: Encoding,
    radix: OffsetRadix,
    file_label: Option<&str>,
    out: &mut impl Write,
) -> io::Result<()> {
    match enc {
        Encoding::SevenBit | Encoding::EightBit => {
            let mut cur = Vec::new();
            let mut start = 0usize;
            for (idx, &b) in data.iter().enumerate() {
                if is_printable(b, enc) {
                    if cur.is_empty() {
                        start = idx;
                    }
                    cur.push(b);
                } else {
                    if cur.len() >= min_len {
                        let s = String::from_utf8_lossy(&cur);
                        emit_string(out, file_label, radix, start, &s)?;
                    }
                    cur.clear();
                }
            }
            if cur.len() >= min_len {
                let s = String::from_utf8_lossy(&cur);
                emit_string(out, file_label, radix, start, &s)?;
            }
        }
        Encoding::Utf16Be | Encoding::Utf16Le => {
            let mut cur = Vec::new();
            let mut start = 0usize;
            let mut idx = 0usize;
            while idx + 1 < data.len() {
                let code = if enc == Encoding::Utf16Be {
                    u16::from_be_bytes([data[idx], data[idx + 1]])
                } else {
                    u16::from_le_bytes([data[idx], data[idx + 1]])
                };
                if code < 128 && is_printable(code as u8, enc) {
                    if cur.is_empty() {
                        start = idx;
                    }
                    cur.push(code as u8);
                } else {
                    if cur.len() >= min_len {
                        let s = String::from_utf8_lossy(&cur);
                        emit_string(out, file_label, radix, start, &s)?;
                    }
                    cur.clear();
                }
                idx += 2;
            }
            if cur.len() >= min_len {
                let s = String::from_utf8_lossy(&cur);
                emit_string(out, file_label, radix, start, &s)?;
            }
        }
    }
    Ok(())
}

pub fn run(args: &[OsString]) -> ExitCode {
    let mut min_len = 4usize;
    let mut radix = OffsetRadix::None;
    let mut print_filename = false;
    let mut enc = Encoding::SevenBit;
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
            if b.len() > 1 && b[0] == b'-' {
                // Obsolete -<num>
                if b[1..].iter().all(|c| c.is_ascii_digit()) {
                    if let Ok(n) = std::str::from_utf8(&b[1..]).unwrap().parse::<usize>() {
                        if n > 0 {
                            min_len = n;
                            i += 1;
                            continue;
                        }
                    }
                }
                let mut j = 1;
                while j < b.len() {
                    match b[j] {
                        b'a' => {}
                        b'f' => print_filename = true,
                        b'o' => radix = OffsetRadix::Octal,
                        b'n' | b't' | b'e' => {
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
                                b'n' => match val.parse::<usize>() {
                                    Ok(n) if n > 0 => min_len = n,
                                    _ => {
                                        eprintln!("strings: invalid minimum length: {val}");
                                        return ExitCode::FAILURE;
                                    }
                                },
                                b't' => match val.as_str() {
                                    "d" => radix = OffsetRadix::Decimal,
                                    "o" => radix = OffsetRadix::Octal,
                                    "x" => radix = OffsetRadix::Hex,
                                    _ => return usage(),
                                },
                                b'e' => match val.as_str() {
                                    "s" => enc = Encoding::SevenBit,
                                    "S" => enc = Encoding::EightBit,
                                    "b" => enc = Encoding::Utf16Be,
                                    "l" => enc = Encoding::Utf16Le,
                                    _ => return usage(),
                                },
                                _ => unreachable!(),
                            }
                            break;
                        }
                        other => {
                            eprintln!("strings: illegal option -- {}", other as char);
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

    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());
    let mut had_err = false;

    if files.is_empty() {
        let _ = enter_sandbox();
        let mut data = Vec::new();
        if let Err(e) = io::stdin().read_to_end(&mut data) {
            eprintln!("strings: stdin: {e}");
            return ExitCode::FAILURE;
        }
        let lbl = if print_filename { Some("{standard input}") } else { None };
        let _ = scan_bytes(&data, min_len, enc, radix, lbl, &mut out);
    } else {
        for p in &files {
            let mut data = Vec::new();
            let res = if p.as_os_str() == "-" {
                io::stdin().read_to_end(&mut data)
            } else {
                File::open(p).and_then(|mut f| f.read_to_end(&mut data))
            };
            match res {
                Ok(_) => {
                    let s = p.to_string_lossy();
                    let lbl = if print_filename { Some(s.as_ref()) } else { None };
                    if let Err(e) = scan_bytes(&data, min_len, enc, radix, lbl, &mut out) {
                        if e.kind() == io::ErrorKind::BrokenPipe {
                            break;
                        }
                    }
                }
                Err(e) => {
                    eprintln!("strings: {}: {e}", p.display());
                    had_err = true;
                }
            }
        }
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
    fn extract_ascii_strings() {
        let mut out = Vec::new();
        scan_bytes(
            b"\x00\x01hello\x00ab\x00world123\x00",
            4,
            Encoding::SevenBit,
            OffsetRadix::None,
            None,
            &mut out,
        )
        .unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "hello\nworld123\n");
    }
}
