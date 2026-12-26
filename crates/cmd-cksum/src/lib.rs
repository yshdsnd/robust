use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use std::process::ExitCode;

use robust_core::CmdResult;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Algo {
    PosixCrc,
    Sum1, // BSD 16-bit rotate
    Sum2, // SysV 16-bit
    Crc32,
}

const fn make_posix_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut crc = (i as u32) << 24;
        let mut j = 0;
        while j < 8 {
            if (crc & 0x8000_0000) != 0 {
                crc = (crc << 1) ^ 0x04c1_1db7;
            } else {
                crc <<= 1;
            }
            j += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
}

const fn make_crc32_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut crc = i as u32;
        let mut j = 0;
        while j < 8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xedb8_8320;
            } else {
                crc >>= 1;
            }
            j += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
}

static POSIX_TABLE: [u32; 256] = make_posix_table();
static CRC32_TABLE: [u32; 256] = make_crc32_table();

pub fn compute_posix_crc<R: Read>(mut reader: R) -> io::Result<(u32, u64)> {
    let mut crc: u32 = 0;
    let mut len: u64 = 0;
    let mut buf = [0u8; 64 * 1024];

    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        len += n as u64;
        for &b in &buf[..n] {
            let idx = ((crc >> 24) as u8 ^ b) as usize;
            crc = (crc << 8) ^ POSIX_TABLE[idx];
        }
    }

    let mut rem = len;
    while rem != 0 {
        let idx = ((crc >> 24) as u8 ^ (rem as u8)) as usize;
        crc = (crc << 8) ^ POSIX_TABLE[idx];
        rem >>= 8;
    }

    Ok((!crc, len))
}

fn compute_sum1<R: Read>(mut reader: R) -> io::Result<(u32, u64)> {
    let mut crc: u32 = 0;
    let mut len: u64 = 0;
    let mut buf = [0u8; 64 * 1024];

    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        len += n as u64;
        for &b in &buf[..n] {
            if (crc & 1) != 0 {
                crc = (crc >> 1) | 0x8000;
            } else {
                crc >>= 1;
            }
            crc = (crc + u32::from(b)) & 0xffff;
        }
    }
    Ok((crc, len))
}

fn compute_sum2<R: Read>(mut reader: R) -> io::Result<(u32, u64)> {
    let mut s: u32 = 0;
    let mut len: u64 = 0;
    let mut buf = [0u8; 64 * 1024];

    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        len += n as u64;
        for &b in &buf[..n] {
            s = s.wrapping_add(u32::from(b));
        }
    }
    let r = (s & 0xffff) + ((s & 0xffff_ffff) >> 16);
    let r = (r & 0xffff) + (r >> 16);
    Ok((r, len))
}

fn compute_crc32<R: Read>(mut reader: R) -> io::Result<(u32, u64)> {
    let mut crc: u32 = !0;
    let mut len: u64 = 0;
    let mut buf = [0u8; 64 * 1024];

    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        len += n as u64;
        for &b in &buf[..n] {
            let idx = ((crc as u8) ^ b) as usize;
            crc = (crc >> 8) ^ CRC32_TABLE[idx];
        }
    }
    Ok((!crc, len))
}

fn print_result(algo: Algo, val: u32, len: u64, name: Option<&OsString>) {
    let display_len = match algo {
        Algo::Sum1 => len.div_ceil(1024),
        Algo::Sum2 => len.div_ceil(512),
        Algo::PosixCrc | Algo::Crc32 => len,
    };
    match name {
        Some(n) => println!("{val} {display_len} {}", n.to_string_lossy()),
        None => println!("{val} {display_len}"),
    }
}

fn run_with_algo(algo: Algo, prog: &str, files: &[OsString]) -> CmdResult {
    if files.is_empty() {
        let _ = robust_core::enter_sandbox();
        let stdin = io::stdin();
        let res = match algo {
            Algo::PosixCrc => compute_posix_crc(stdin.lock()),
            Algo::Sum1 => compute_sum1(stdin.lock()),
            Algo::Sum2 => compute_sum2(stdin.lock()),
            Algo::Crc32 => compute_crc32(stdin.lock()),
        };
        return match res {
            Ok((v, l)) => {
                print_result(algo, v, l, None);
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{prog}: stdin: {e}");
                ExitCode::FAILURE
            }
        };
    }

    let mut exit_code = ExitCode::SUCCESS;
    for arg in files {
        match File::open(Path::new(arg)) {
            Ok(f) => {
                let res = match algo {
                    Algo::PosixCrc => compute_posix_crc(f),
                    Algo::Sum1 => compute_sum1(f),
                    Algo::Sum2 => compute_sum2(f),
                    Algo::Crc32 => compute_crc32(f),
                };
                match res {
                    Ok((v, l)) => print_result(algo, v, l, Some(arg)),
                    Err(e) => {
                        eprintln!("{prog}: {}: {e}", arg.to_string_lossy());
                        exit_code = ExitCode::FAILURE;
                    }
                }
            }
            Err(e) => {
                eprintln!("{prog}: {}: {e}", arg.to_string_lossy());
                exit_code = ExitCode::FAILURE;
            }
        }
    }
    exit_code
}

pub fn run(args: &[OsString]) -> CmdResult {
    let mut algo = Algo::PosixCrc;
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
        if s == "-o" {
            i += 1;
            if i >= args.len() {
                eprintln!("usage: cksum [-o 1 | 2 | 3] [file ...]");
                return ExitCode::FAILURE;
            }
            match args[i].to_string_lossy().as_ref() {
                "1" => algo = Algo::Sum1,
                "2" => algo = Algo::Sum2,
                "3" => algo = Algo::Crc32,
                _ => {
                    eprintln!("cksum: illegal argument to -o option");
                    eprintln!("usage: cksum [-o 1 | 2 | 3] [file ...]");
                    return ExitCode::FAILURE;
                }
            }
        } else if let Some(rest) = s.strip_prefix("-o") {
            match rest {
                "1" => algo = Algo::Sum1,
                "2" => algo = Algo::Sum2,
                "3" => algo = Algo::Crc32,
                _ => {
                    eprintln!("cksum: illegal argument to -o option");
                    eprintln!("usage: cksum [-o 1 | 2 | 3] [file ...]");
                    return ExitCode::FAILURE;
                }
            }
        } else {
            eprintln!("cksum: illegal option -- {}", s.chars().nth(1).unwrap_or('?'));
            eprintln!("usage: cksum [-o 1 | 2 | 3] [file ...]");
            return ExitCode::FAILURE;
        }
        i += 1;
    }

    run_with_algo(algo, "cksum", &args[i..])
}

pub fn run_sum(args: &[OsString]) -> CmdResult {
    run_with_algo(Algo::Sum1, "sum", args)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_known_posix_crc() {
        // POSIX cksum of empty input is 4294967295 0
        assert_eq!(compute_posix_crc(&b""[..]).unwrap(), (4294967295, 0));
        // POSIX cksum of "hello\n" is 3015617425 6
        assert_eq!(compute_posix_crc(&b"hello\n"[..]).unwrap(), (3015617425, 6));
    }
}
