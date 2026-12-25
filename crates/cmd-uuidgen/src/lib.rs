use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufWriter, Read, Write};
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use robust_core::CmdResult;

// 100-nanosecond intervals between 1582-10-15 and 1970-01-01
const UUID_EPOCH_OFFSET: u64 = 0x01b2_1dd2_1381_4000;

fn usage() -> ExitCode {
    eprintln!("usage: uuidgen [-1] [-c] [-r] [-n count] [-o filename]");
    ExitCode::FAILURE
}

fn fill_random(buf: &mut [u8]) -> io::Result<()> {
    let mut f = File::open("/dev/urandom")?;
    f.read_exact(buf)
}

fn make_v4(rand_bytes: [u8; 16]) -> [u8; 16] {
    let mut b = rand_bytes;
    b[6] = (b[6] & 0x0f) | 0x40; // version 4
    b[8] = (b[8] & 0x3f) | 0x80; // RFC 4122 variant
    b
}

fn make_v1(timestamp_100ns: u64, clock_seq: u16, node: [u8; 6]) -> [u8; 16] {
    let time_low = (timestamp_100ns & 0xffff_ffff) as u32;
    let time_mid = ((timestamp_100ns >> 32) & 0xffff) as u16;
    let time_hi_and_version = (((timestamp_100ns >> 48) & 0x0fff) as u16) | 0x1000;
    let clock_seq_hi = (((clock_seq >> 8) & 0x3f) as u8) | 0x80;
    let clock_seq_lo = (clock_seq & 0xff) as u8;

    let mut b = [0u8; 16];
    b[0..4].copy_from_slice(&time_low.to_be_bytes());
    b[4..6].copy_from_slice(&time_mid.to_be_bytes());
    b[6..8].copy_from_slice(&time_hi_and_version.to_be_bytes());
    b[8] = clock_seq_hi;
    b[9] = clock_seq_lo;
    b[10..16].copy_from_slice(&node);
    b
}

fn format_uuid(b: &[u8; 16], compact: bool) -> String {
    if compact {
        format!(
            "{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
            b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
        )
    } else {
        format!(
            "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
            b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
        )
    }
}

fn current_timestamp_100ns() -> u64 {
    let dur = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let ticks = dur.as_secs().saturating_mul(10_000_000) + u64::from(dur.subsec_nanos() / 100);
    ticks.saturating_add(UUID_EPOCH_OFFSET)
}

pub fn run(args: &[OsString]) -> CmdResult {
    let mut iterate = false;
    let mut compact = false;
    let mut version4 = false;
    let mut count: Option<usize> = None;
    let mut output: Option<OsString> = None;

    let mut i = 0;
    while i < args.len() {
        let s = args[i].to_string_lossy();
        if s == "--" {
            i += 1;
            break;
        }
        if !s.starts_with('-') || s == "-" {
            return usage();
        }
        let chars: Vec<char> = s[1..].chars().collect();
        let mut idx = 0;
        while idx < chars.len() {
            match chars[idx] {
                '1' => iterate = true,
                'c' => compact = true,
                'r' => version4 = true,
                'n' => {
                    if count.is_some() {
                        return usage();
                    }
                    let rest: String = chars[idx + 1..].iter().collect();
                    let val = if !rest.is_empty() {
                        rest
                    } else {
                        i += 1;
                        if i >= args.len() {
                            return usage();
                        }
                        args[i].to_string_lossy().into_owned()
                    };
                    match val.parse::<usize>() {
                        Ok(n) if n >= 1 => count = Some(n),
                        _ => return usage(),
                    }
                    break;
                }
                'o' => {
                    if output.is_some() {
                        eprintln!("uuidgen: multiple output files not allowed");
                        return ExitCode::FAILURE;
                    }
                    let rest: String = chars[idx + 1..].iter().collect();
                    if !rest.is_empty() {
                        output = Some(OsString::from(rest));
                    } else {
                        i += 1;
                        if i >= args.len() {
                            return usage();
                        }
                        output = Some(args[i].clone());
                    }
                    break;
                }
                other => {
                    eprintln!("uuidgen: illegal option -- {other}");
                    return usage()
                }
            }
            idx += 1;
        }
        i += 1;
    }

    if i < args.len() {
        return usage();
    }

    let count = count.unwrap_or(1);

    // Open output file before generating
    let mut out_writer: Box<dyn Write> = if let Some(ref path) = output {
        match File::create(path) {
            Ok(f) => Box::new(BufWriter::new(f)),
            Err(e) => {
                eprintln!("uuidgen: {}: {e}", path.to_string_lossy());
                return ExitCode::FAILURE;
            }
        }
    } else {
        Box::new(BufWriter::new(io::stdout().lock()))
    };

    if version4 {
        let mut raw = vec![0u8; count * 16];
        if let Err(e) = fill_random(&mut raw) {
            eprintln!("uuidgen: /dev/urandom: {e}");
            return ExitCode::FAILURE;
        }
        for chunk in raw.chunks_exact(16) {
            let mut arr = [0u8; 16];
            arr.copy_from_slice(chunk);
            let u = make_v4(arr);
            if let Err(e) = writeln!(out_writer, "{}", format_uuid(&u, compact)) {
                eprintln!("uuidgen: {e}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        let mut seed = [0u8; 8];
        if let Err(e) = fill_random(&mut seed) {
            eprintln!("uuidgen: /dev/urandom: {e}");
            return ExitCode::FAILURE;
        }
        let clock_seq = u16::from_be_bytes([seed[0], seed[1]]);
        let mut node = [seed[2], seed[3], seed[4], seed[5], seed[6], seed[7]];
        node[0] |= 0x01; // multicast bit set for random node ID (RFC 4122)

        let base_ts = current_timestamp_100ns();
        for n in 0..count {
            let ts = if iterate {
                current_timestamp_100ns().max(base_ts + n as u64)
            } else {
                base_ts + n as u64
            };
            let u = make_v1(ts, clock_seq, node);
            if let Err(e) = writeln!(out_writer, "{}", format_uuid(&u, compact)) {
                eprintln!("uuidgen: {e}");
                return ExitCode::FAILURE;
            }
        }
    }

    if let Err(e) = out_writer.flush() {
        eprintln!("uuidgen: {e}");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_v4_standard_and_compact() {
        let u = make_v4([0xab; 16]);
        let s = format_uuid(&u, false);
        assert_eq!(s.len(), 36);
        assert_eq!(&s[14..15], "4");
        let c = format_uuid(&u, true);
        assert_eq!(c.len(), 32);
        assert!(!c.contains('-'));
    }

    #[test]
    fn formats_v1_uuid() {
        let u = make_v1(UUID_EPOCH_OFFSET + 12345, 0x1234, [1, 2, 3, 4, 5, 6]);
        let s = format_uuid(&u, false);
        assert_eq!(s.len(), 36);
        assert_eq!(&s[14..15], "1");
    }
}
