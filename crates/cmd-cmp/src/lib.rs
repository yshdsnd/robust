use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufReader, Read};
use std::path::Path;
use std::process::ExitCode;

use robust_core::CmdResult;

#[derive(Default)]
struct Options {
    bflag: bool,
    hflag: bool,
    lflag: bool,
    sflag: bool,
    xflag: bool,
    zflag: bool,
    skip1: u64,
    skip2: u64,
    limit: Option<u64>,
    file1: OsString,
    file2: OsString,
}

fn usage() -> ExitCode {
    eprintln!("usage: cmp [-l | -s | -x] [-bhz] [file1 [file2 [skip1 [skip2]]]]");
    ExitCode::from(2)
}

fn parse_size(s: &str) -> Result<u64, ()> {
    let s = s.trim();
    if s.is_empty() {
        return Err(());
    }
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        return u64::from_str_radix(hex, 16).map_err(|_| ());
    }
    let bytes = s.as_bytes();
    let num_end = bytes
        .iter()
        .position(|b| !b.is_ascii_digit())
        .unwrap_or(bytes.len());
    if num_end == 0 {
        return Err(());
    }
    let base: u64 = if s.starts_with('0') && num_end > 1 && bytes[1..num_end].iter().all(|b| (b'0'..=b'7').contains(b)) {
        u64::from_str_radix(&s[1..num_end], 8).map_err(|_| ())?
    } else {
        s[..num_end].parse::<u64>().map_err(|_| ())?
    };
    let mult: u64 = match s[num_end..].to_ascii_lowercase().as_str() {
        "" | "b" => 1,
        "k" | "kb" => 1 << 10,
        "m" | "mb" => 1 << 20,
        "g" | "gb" => 1 << 30,
        "t" | "tb" => 1 << 40,
        _ => return Err(()),
    };
    base.checked_mul(mult).ok_or(())
}

fn parse_args(args: &[OsString]) -> Result<Options, ExitCode> {
    let mut opts = Options::default();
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
        if s.starts_with("--") {
            if s == "--print-bytes" {
                opts.bflag = true;
            } else if s == "--verbose" {
                opts.lflag = true;
            } else if s == "--silent" || s == "--quiet" {
                opts.sflag = true;
            } else if let Some(v) = s.strip_prefix("--bytes=") {
                opts.limit = Some(parse_size(v).map_err(|_| usage())?);
            } else if let Some(v) = s.strip_prefix("--ignore-initial=") {
                if let Some((a, b)) = v.split_once(':') {
                    opts.skip1 = parse_size(a).map_err(|_| usage())?;
                    opts.skip2 = parse_size(b).map_err(|_| usage())?;
                } else {
                    let v = parse_size(v).map_err(|_| usage())?;
                    opts.skip1 = v;
                    opts.skip2 = v;
                }
            } else {
                return Err(usage());
            }
            i += 1;
            continue;
        }

        let chars: Vec<char> = s[1..].chars().collect();
        let mut idx = 0;
        while idx < chars.len() {
            match chars[idx] {
                'b' => opts.bflag = true,
                'h' => opts.hflag = true,
                'l' => opts.lflag = true,
                's' => opts.sflag = true,
                'x' => {
                    opts.lflag = true;
                    opts.xflag = true;
                }
                'z' => opts.zflag = true,
                'i' | 'n' => {
                    let flag = chars[idx];
                    let rest: String = chars[idx + 1..].iter().collect();
                    let val = if !rest.is_empty() {
                        rest
                    } else {
                        i += 1;
                        if i >= args.len() {
                            return Err(usage());
                        }
                        args[i].to_string_lossy().into_owned()
                    };
                    if flag == 'n' {
                        opts.limit = Some(parse_size(&val).map_err(|_| usage())?);
                    } else if let Some((a, b)) = val.split_once(':') {
                        opts.skip1 = parse_size(a).map_err(|_| usage())?;
                        opts.skip2 = parse_size(b).map_err(|_| usage())?;
                    } else {
                        let v = parse_size(&val).map_err(|_| usage())?;
                        opts.skip1 = v;
                        opts.skip2 = v;
                    }
                    break;
                }
                other => {
                    eprintln!("cmp: illegal option -- {other}");
                    return Err(usage())
                }
            }
            idx += 1;
        }
        i += 1;
    }

    if opts.lflag && opts.sflag {
        eprintln!("cmp: only one of -l and -s may be specified");
        return Err(ExitCode::from(2));
    }

    let rest = &args[i..];
    if rest.len() < 2 || rest.len() > 4 {
        return Err(usage());
    }
    opts.file1 = rest[0].clone();
    opts.file2 = rest[1].clone();
    if rest.len() >= 3 {
        opts.skip1 = parse_size(&rest[2].to_string_lossy()).map_err(|_| usage())?;
    }
    if rest.len() == 4 {
        opts.skip2 = parse_size(&rest[3].to_string_lossy()).map_err(|_| usage())?;
    }

    Ok(opts)
}

fn format_byte(b: u8) -> String {
    if (0x20..0x7f).contains(&b) {
        format!("{}", b as char)
    } else if b < 0x20 {
        format!("^{}", (b | 0x40) as char)
    } else if b == 0x7f {
        "^?".to_string()
    } else {
        let low = b & 0x7f;
        if low < 0x20 {
            format!("M-^{}", (low | 0x40) as char)
        } else if low == 0x7f {
            "M-^?".to_string()
        } else {
            format!("M-{}", low as char)
        }
    }
}

fn open_input(arg: &OsString) -> io::Result<(Box<dyn Read>, Option<u64>)> {
    if arg == "-" {
        Ok((Box::new(io::stdin()), None))
    } else {
        let f = File::open(Path::new(arg))?;
        let len = f.metadata().ok().filter(|m| m.is_file()).map(|m| m.len());
        Ok((Box::new(f), len))
    }
}

fn skip_bytes<R: Read>(r: &mut R, mut n: u64) -> io::Result<()> {
    let mut buf = [0u8; 8192];
    while n > 0 {
        let to_read = (n as usize).min(buf.len());
        let got = r.read(&mut buf[..to_read])?;
        if got == 0 {
            break;
        }
        n -= got as u64;
    }
    Ok(())
}

pub fn run(args: &[OsString]) -> CmdResult {
    let opts = match parse_args(args) {
        Ok(o) => o,
        Err(code) => return code,
    };

    let (r1, len1) = match open_input(&opts.file1) {
        Ok(v) => v,
        Err(e) => {
            if !opts.sflag {
                eprintln!("cmp: {}: {e}", opts.file1.to_string_lossy());
            }
            return ExitCode::from(2);
        }
    };
    let (r2, len2) = match open_input(&opts.file2) {
        Ok(v) => v,
        Err(e) => {
            if !opts.sflag {
                eprintln!("cmp: {}: {e}", opts.file2.to_string_lossy());
            }
            return ExitCode::from(2);
        }
    };

    let _ = robust_core::enter_sandbox();

    // -z fast size check for regular files
    if opts.zflag {
        if let (Some(l1), Some(l2)) = (len1, len2) {
            let eff1 = l1.saturating_sub(opts.skip1);
            let eff2 = l2.saturating_sub(opts.skip2);
            let eff1 = opts.limit.map_or(eff1, |lim| eff1.min(lim));
            let eff2 = opts.limit.map_or(eff2, |lim| eff2.min(lim));
            if eff1 != eff2 {
                if !opts.sflag {
                    println!(
                        "{} {} differ: size",
                        opts.file1.to_string_lossy(),
                        opts.file2.to_string_lossy()
                    );
                }
                return ExitCode::FAILURE;
            }
        }
    }

    let mut b1 = BufReader::new(r1);
    let mut b2 = BufReader::new(r2);

    if let Err(e) = skip_bytes(&mut b1, opts.skip1) {
        if !opts.sflag {
            eprintln!("cmp: {}: {e}", opts.file1.to_string_lossy());
        }
        return ExitCode::from(2);
    }
    if let Err(e) = skip_bytes(&mut b2, opts.skip2) {
        if !opts.sflag {
            eprintln!("cmp: {}: {e}", opts.file2.to_string_lossy());
        }
        return ExitCode::from(2);
    }

    let mut byte_pos: u64 = 0;
    let mut line_no: u64 = 1;
    let mut differed = false;
    let mut c1 = [0u8; 1];
    let mut c2 = [0u8; 1];

    loop {
        if let Some(lim) = opts.limit {
            if byte_pos >= lim {
                break;
            }
        }
        let n1 = match b1.read(&mut c1) {
            Ok(n) => n,
            Err(e) => {
                if !opts.sflag {
                    eprintln!("cmp: {}: {e}", opts.file1.to_string_lossy());
                }
                return ExitCode::from(2);
            }
        };
        let n2 = match b2.read(&mut c2) {
            Ok(n) => n,
            Err(e) => {
                if !opts.sflag {
                    eprintln!("cmp: {}: {e}", opts.file2.to_string_lossy());
                }
                return ExitCode::from(2);
            }
        };

        if n1 == 0 && n2 == 0 {
            break;
        }
        if n1 == 0 {
            if !opts.sflag {
                eprintln!("cmp: EOF on {}", opts.file1.to_string_lossy());
            }
            return ExitCode::FAILURE;
        }
        if n2 == 0 {
            if !opts.sflag {
                eprintln!("cmp: EOF on {}", opts.file2.to_string_lossy());
            }
            return ExitCode::FAILURE;
        }

        byte_pos += 1;
        if c1[0] != c2[0] {
            differed = true;
            if opts.sflag {
                return ExitCode::FAILURE;
            }
            if opts.xflag {
                println!("{:08x} {:02x} {:02x}", byte_pos - 1, c1[0], c2[0]);
            } else if opts.lflag {
                if opts.bflag {
                    println!(
                        "{:6} {:3o} {:4} {:3o} {}",
                        byte_pos,
                        c1[0],
                        format_byte(c1[0]),
                        c2[0],
                        format_byte(c2[0])
                    );
                } else {
                    println!("{:6} {:3o} {:3o}", byte_pos, c1[0], c2[0]);
                }
            } else {
                if opts.bflag {
                    println!(
                        "{} {} differ: char {}, line {} is {:o} {} {:o} {}",
                        opts.file1.to_string_lossy(),
                        opts.file2.to_string_lossy(),
                        byte_pos,
                        line_no,
                        c1[0],
                        format_byte(c1[0]),
                        c2[0],
                        format_byte(c2[0])
                    );
                } else {
                    println!(
                        "{} {} differ: char {}, line {}",
                        opts.file1.to_string_lossy(),
                        opts.file2.to_string_lossy(),
                        byte_pos,
                        line_no
                    );
                }
                return ExitCode::FAILURE;
            }
        }
        if c1[0] == b'\n' {
            line_no += 1;
        }
    }

    if differed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sizes() {
        assert_eq!(parse_size("10"), Ok(10));
        assert_eq!(parse_size("0x10"), Ok(16));
        assert_eq!(parse_size("2k"), Ok(2048));
    }
}
