use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use robust_core::enter_sandbox;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StatusMode {
    Default,
    None,
    NoXfer,
    Progress,
}

#[derive(Debug, Default)]
struct ConvFlags {
    lcase: bool,
    ucase: bool,
    swab: bool,
    noerror: bool,
    notrunc: bool,
    sync: bool,
    fsync: bool,
    fdatasync: bool,
    sparse: bool,
}

fn parse_size(s: &str) -> Result<u64, String> {
    if s.is_empty() {
        return Err("empty numeric value".to_string());
    }
    let mut product = 1u64;
    for part in s.split(['x', '*']) {
        if part.is_empty() {
            return Err(format!("illegal numeric value: {s}"));
        }
        let last = part.as_bytes()[part.len() - 1];
        let (num_str, mult): (&str, u64) = match last {
            b'b' => (&part[..part.len() - 1], 512),
            b'w' => (&part[..part.len() - 1], 2),
            b'k' | b'K' => (&part[..part.len() - 1], 1024),
            b'm' | b'M' => (&part[..part.len() - 1], 1024 * 1024),
            b'g' | b'G' => (&part[..part.len() - 1], 1024 * 1024 * 1024),
            b't' | b'T' => (&part[..part.len() - 1], 1024u64.pow(4)),
            _ => (part, 1),
        };
        let n: u64 = if let Some(hex) = num_str.strip_prefix("0x").or_else(|| num_str.strip_prefix("0X")) {
            u64::from_str_radix(hex, 16).map_err(|_| format!("illegal numeric value: {s}"))?
        } else {
            num_str
                .parse()
                .map_err(|_| format!("illegal numeric value: {s}"))?
        };
        product = product
            .checked_mul(n)
            .and_then(|v| v.checked_mul(mult))
            .ok_or_else(|| format!("numeric overflow: {s}"))?;
    }
    Ok(product)
}

fn apply_conversions(buf: &mut [u8], conv: &ConvFlags) {
    if conv.lcase {
        for b in buf.iter_mut() {
            if b.is_ascii_uppercase() {
                *b = b.to_ascii_lowercase();
            }
        }
    } else if conv.ucase {
        for b in buf.iter_mut() {
            if b.is_ascii_lowercase() {
                *b = b.to_ascii_uppercase();
            }
        }
    }
    if conv.swab {
        let pairs = buf.len() / 2;
        for i in 0..pairs {
            buf.swap(i * 2, i * 2 + 1);
        }
    }
}

enum Input {
    Stdin(io::Stdin),
    File(File),
}

impl Input {
    fn read_chunk(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Input::Stdin(s) => s.lock().read(buf),
            Input::File(f) => f.read(buf),
        }
    }

    fn skip_blocks(&mut self, blocks: u64, ibs: usize) -> io::Result<()> {
        if blocks == 0 {
            return Ok(());
        }
        let total = blocks.saturating_mul(ibs as u64);
        if let Input::File(f) = self {
            if f.seek(SeekFrom::Current(total as i64)).is_ok() {
                return Ok(());
            }
        }
        let mut discard = vec![0u8; ibs];
        for _ in 0..blocks {
            let mut rem = ibs;
            while rem > 0 {
                let n = self.read_chunk(&mut discard[..rem])?;
                if n == 0 {
                    return Ok(());
                }
                rem -= n;
            }
        }
        Ok(())
    }
}

enum Output {
    Stdout(io::Stdout),
    File(File),
}

impl Output {
    fn write_all_buf(&mut self, buf: &[u8], sparse: bool) -> io::Result<()> {
        if sparse && buf.iter().all(|&b| b == 0) {
            if let Output::File(f) = self {
                if f.seek(SeekFrom::Current(buf.len() as i64)).is_ok() {
                    return Ok(());
                }
            }
        }
        match self {
            Output::Stdout(s) => s.lock().write_all(buf),
            Output::File(f) => f.write_all(buf),
        }
    }

    fn seek_blocks(&mut self, blocks: u64, obs: usize) -> io::Result<()> {
        if blocks == 0 {
            return Ok(());
        }
        let offset = blocks.saturating_mul(obs as u64);
        if let Output::File(f) = self {
            f.seek(SeekFrom::Start(offset))?;
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "cannot seek on stdout",
            ))
        }
    }

    fn finish(&mut self, conv: &ConvFlags, final_size: Option<u64>) -> io::Result<()> {
        match self {
            Output::Stdout(s) => s.lock().flush(),
            Output::File(f) => {
                if let Some(sz) = final_size {
                    if conv.sparse {
                        let _ = f.set_len(sz);
                    }
                }
                f.flush()?;
                if conv.fsync {
                    f.sync_all()?;
                } else if conv.fdatasync {
                    f.sync_data()?;
                }
                Ok(())
            }
        }
    }
}

pub fn run(args: &[OsString]) -> ExitCode {
    let mut in_file: Option<PathBuf> = None;
    let mut out_file: Option<PathBuf> = None;
    let mut ibs: usize = 512;
    let mut obs: usize = 512;
    let mut bs_set = false;
    let mut count: Option<u64> = None;
    let mut skip: u64 = 0;
    let mut seek: u64 = 0;
    let mut status = StatusMode::Default;
    let mut conv = ConvFlags::default();

    for arg in args {
        let s = arg.to_string_lossy();
        let Some((k, v)) = s.split_once('=') else {
            eprintln!("dd: unknown operand {s}");
            return ExitCode::FAILURE;
        };
        match k {
            "if" => in_file = Some(PathBuf::from(v)),
            "of" => out_file = Some(PathBuf::from(v)),
            "bs" => match parse_size(v) {
                Ok(n) if n > 0 => {
                    ibs = n as usize;
                    obs = n as usize;
                    bs_set = true;
                }
                _ => {
                    eprintln!("dd: bs: illegal numeric value: {v}");
                    return ExitCode::FAILURE;
                }
            },
            "ibs" => match parse_size(v) {
                Ok(n) if n > 0 => ibs = n as usize,
                _ => {
                    eprintln!("dd: ibs: illegal numeric value: {v}");
                    return ExitCode::FAILURE;
                }
            },
            "obs" => match parse_size(v) {
                Ok(n) if n > 0 => obs = n as usize,
                _ => {
                    eprintln!("dd: obs: illegal numeric value: {v}");
                    return ExitCode::FAILURE;
                }
            },
            "count" => match parse_size(v) {
                Ok(n) => count = Some(n),
                Err(e) => {
                    eprintln!("dd: count: {e}");
                    return ExitCode::FAILURE;
                }
            },
            "skip" | "iseek" => match parse_size(v) {
                Ok(n) => skip = n,
                Err(e) => {
                    eprintln!("dd: skip: {e}");
                    return ExitCode::FAILURE;
                }
            },
            "seek" | "oseek" => match parse_size(v) {
                Ok(n) => seek = n,
                Err(e) => {
                    eprintln!("dd: seek: {e}");
                    return ExitCode::FAILURE;
                }
            },
            "status" => match v {
                "none" => status = StatusMode::None,
                "noxfer" => status = StatusMode::NoXfer,
                "progress" => status = StatusMode::Progress,
                _ => {
                    eprintln!("dd: unknown status: {v}");
                    return ExitCode::FAILURE;
                }
            },
            "conv" => {
                for tok in v.split(',') {
                    match tok {
                        "lcase" => conv.lcase = true,
                        "ucase" => conv.ucase = true,
                        "swab" => conv.swab = true,
                        "noerror" => conv.noerror = true,
                        "notrunc" => conv.notrunc = true,
                        "sync" => conv.sync = true,
                        "fsync" => conv.fsync = true,
                        "fdatasync" => conv.fdatasync = true,
                        "sparse" => conv.sparse = true,
                        "" => {}
                        _ => {
                            eprintln!("dd: unknown conversion {tok}");
                            return ExitCode::FAILURE;
                        }
                    }
                }
            }
            _ => {
                eprintln!("dd: unknown operand {k}");
                return ExitCode::FAILURE;
            }
        }
    }

    if in_file.is_none() && out_file.is_none() {
        let _ = enter_sandbox();
    }

    let mut input = match in_file {
        Some(ref p) => match File::open(p) {
            Ok(f) => Input::File(f),
            Err(e) => {
                eprintln!("dd: {}: {e}", p.display());
                return ExitCode::FAILURE;
            }
        },
        None => Input::Stdin(io::stdin()),
    };

    let mut output = match out_file {
        Some(ref p) => {
            let mut oo = OpenOptions::new();
            oo.write(true).create(true);
            if !conv.notrunc && seek == 0 {
                oo.truncate(true);
            }
            match oo.open(p) {
                Ok(f) => Output::File(f),
                Err(e) => {
                    eprintln!("dd: {}: {e}", p.display());
                    return ExitCode::FAILURE;
                }
            }
        }
        None => Output::Stdout(io::stdout()),
    };

    if let Err(e) = input.skip_blocks(skip, ibs) {
        eprintln!("dd: skip: {e}");
        return ExitCode::FAILURE;
    }
    if let Err(e) = output.seek_blocks(seek, obs) {
        eprintln!("dd: seek: {e}");
        return ExitCode::FAILURE;
    }

    let start = Instant::now();
    let mut last_progress = start;
    let mut in_full = 0u64;
    let mut in_part = 0u64;
    let mut out_full = 0u64;
    let mut out_part = 0u64;
    let mut total_bytes = 0u64;
    let mut had_err = false;

    let mut in_buf = vec![0u8; ibs];
    let mut out_acc: Vec<u8> = Vec::with_capacity(obs);
    let direct_block = bs_set && !conv.lcase && !conv.ucase && !conv.swab;

    let mut blocks_read = 0u64;
    loop {
        if let Some(lim) = count {
            if blocks_read >= lim {
                break;
            }
        }

        let n = match input.read_chunk(&mut in_buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => {
                eprintln!("dd: read error: {e}");
                had_err = true;
                if conv.noerror {
                    blocks_read += 1;
                    if conv.sync {
                        in_buf.fill(0);
                        ibs
                    } else {
                        continue;
                    }
                } else {
                    break;
                }
            }
        };

        blocks_read += 1;
        if n == ibs {
            in_full += 1;
        } else {
            in_part += 1;
        }

        let mut slice_len = n;
        if conv.sync && n < ibs {
            in_buf[n..ibs].fill(0);
            slice_len = ibs;
        }

        apply_conversions(&mut in_buf[..slice_len], &conv);

        if direct_block {
            if let Err(e) = output.write_all_buf(&in_buf[..slice_len], conv.sparse) {
                eprintln!("dd: write error: {e}");
                had_err = true;
                break;
            }
            if slice_len == obs {
                out_full += 1;
            } else {
                out_part += 1;
            }
            total_bytes += slice_len as u64;
        } else {
            out_acc.extend_from_slice(&in_buf[..slice_len]);
            while out_acc.len() >= obs {
                if let Err(e) = output.write_all_buf(&out_acc[..obs], conv.sparse) {
                    eprintln!("dd: write error: {e}");
                    had_err = true;
                    break;
                }
                out_full += 1;
                total_bytes += obs as u64;
                out_acc.drain(..obs);
            }
            if had_err {
                break;
            }
        }

        if status == StatusMode::Progress && last_progress.elapsed() >= Duration::from_secs(1) {
            let secs = start.elapsed().as_secs_f64().max(1e-6);
            eprint!(
                "\r{total_bytes} bytes transferred in {secs:.6} secs ({:.0} bytes/sec)",
                total_bytes as f64 / secs
            );
            let _ = io::stderr().flush();
            last_progress = Instant::now();
        }
    }

    if !out_acc.is_empty() && !had_err {
        if let Err(e) = output.write_all_buf(&out_acc, conv.sparse) {
            eprintln!("dd: write error: {e}");
            had_err = true;
        } else {
            out_part += 1;
            total_bytes += out_acc.len() as u64;
        }
    }

    let final_size = Some(seek.saturating_mul(obs as u64).saturating_add(total_bytes));
    if let Err(e) = output.finish(&conv, final_size) {
        eprintln!("dd: finish: {e}");
        had_err = true;
    }

    let elapsed = start.elapsed().as_secs_f64().max(1e-6);
    match status {
        StatusMode::None => {}
        StatusMode::NoXfer => {
            eprintln!("{in_full}+{in_part} records in");
            eprintln!("{out_full}+{out_part} records out");
        }
        StatusMode::Default | StatusMode::Progress => {
            if status == StatusMode::Progress {
                eprintln!();
            }
            eprintln!("{in_full}+{in_part} records in");
            eprintln!("{out_full}+{out_part} records out");
            eprintln!(
                "{total_bytes} bytes transferred in {elapsed:.6} secs ({:.0} bytes/sec)",
                total_bytes as f64 / elapsed
            );
        }
    }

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
    fn size_expressions() {
        assert_eq!(parse_size("512").unwrap(), 512);
        assert_eq!(parse_size("1k").unwrap(), 1024);
        assert_eq!(parse_size("2b").unwrap(), 1024);
        assert_eq!(parse_size("4x1k").unwrap(), 4096);
    }

    #[test]
    fn conv_swab_and_case() {
        let mut b = *b"AbCd";
        let conv = ConvFlags {
            ucase: true,
            swab: true,
            ..Default::default()
        };
        apply_conversions(&mut b, &conv);
        assert_eq!(&b, b"BADC");
    }
}
