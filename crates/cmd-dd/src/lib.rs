use std::ffi::{CString, OsString};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::io::FromRawFd;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use robust_core::enter_sandbox;

mod conv_tab;

fn open_interruptible(path: &Path, flags: libc::c_int, mode: libc::c_uint) -> io::Result<File> {
    let c_path = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains NUL byte"))?;
    let fd = unsafe { libc::open(c_path.as_ptr(), flags | libc::O_CLOEXEC, mode) };
    if fd < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(unsafe { File::from_raw_fd(fd) })
    }
}

static GOT_SIGINT: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_sigint(_sig: libc::c_int) {
    GOT_SIGINT.store(true, Ordering::SeqCst);
}

fn install_sigint_handler() -> Option<libc::sigaction> {
    GOT_SIGINT.store(false, Ordering::SeqCst);
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = handle_sigint as *const () as usize;
        libc::sigemptyset(&mut sa.sa_mask);
        // Intentionally omit SA_RESTART so blocking open()/read() returns EINTR.
        sa.sa_flags = 0;
        let mut old: libc::sigaction = std::mem::zeroed();
        if libc::sigaction(libc::SIGINT, &sa, &mut old) == 0 {
            Some(old)
        } else {
            None
        }
    }
}

fn restore_sigint_handler(old: Option<libc::sigaction>) {
    if let Some(ref sa) = old {
        unsafe {
            libc::sigaction(libc::SIGINT, sa, std::ptr::null_mut());
        }
    }
}

fn print_summary(
    status: StatusMode,
    start: Instant,
    in_full: u64,
    in_part: u64,
    out_full: u64,
    out_part: u64,
    total_bytes: u64,
) {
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
}

fn terminate_on_sigint() -> ! {
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = libc::SIG_DFL;
        libc::sigemptyset(&mut sa.sa_mask);
        sa.sa_flags = 0;
        libc::sigaction(libc::SIGINT, &sa, std::ptr::null_mut());
        libc::raise(libc::SIGINT);
    }
    std::process::exit(128 + libc::SIGINT);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StatusMode {
    Default,
    None,
    NoXfer,
    Progress,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CharsetConv {
    Ascii,
    Ebcdic,
    Ibm,
    OldAscii,
    OldEbcdic,
    OldIbm,
}

#[derive(Debug, Default)]
struct ConvFlags {
    charset: Option<CharsetConv>,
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
    if let Some(cs) = conv.charset {
        let tab: &[u8; 256] = match cs {
            CharsetConv::Ascii => &conv_tab::TABLE_ASCII,
            CharsetConv::Ebcdic => &conv_tab::TABLE_EBCDIC,
            CharsetConv::Ibm => &conv_tab::TABLE_IBM,
            CharsetConv::OldAscii => &conv_tab::TABLE_OLDASCII,
            CharsetConv::OldEbcdic => &conv_tab::TABLE_OLDEBCDIC,
            CharsetConv::OldIbm => &conv_tab::TABLE_OLDIBM,
        };
        for b in buf.iter_mut() {
            *b = tab[*b as usize];
        }
    }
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
        let offset = blocks
            .checked_mul(obs as u64)
            .filter(|&v| v <= i64::MAX as u64)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("seek offsets cannot be larger than {}", i64::MAX),
                )
            })?;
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
            "seek" | "oseek" => {
                if v.starts_with('-') {
                    eprintln!("dd: seek offsets cannot be larger than {}", i64::MAX);
                    return ExitCode::FAILURE;
                }
                match parse_size(v) {
                    Ok(n) => seek = n,
                    Err(e) => {
                        eprintln!("dd: seek: {e}");
                        return ExitCode::FAILURE;
                    }
                }
            }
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
                        "ascii" => conv.charset = Some(CharsetConv::Ascii),
                        "ebcdic" => conv.charset = Some(CharsetConv::Ebcdic),
                        "ibm" => conv.charset = Some(CharsetConv::Ibm),
                        "oldascii" => conv.charset = Some(CharsetConv::OldAscii),
                        "oldebcdic" => conv.charset = Some(CharsetConv::OldEbcdic),
                        "oldibm" => conv.charset = Some(CharsetConv::OldIbm),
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

    if seek > 0
        && seek
            .checked_mul(obs as u64)
            .is_none_or(|v| v > i64::MAX as u64)
    {
        eprintln!("dd: seek offsets cannot be larger than {}", i64::MAX);
        return ExitCode::FAILURE;
    }

    if in_file.is_none() && out_file.is_none() {
        let _ = enter_sandbox();
    }

    let old_sigint = install_sigint_handler();
    let start = Instant::now();

    let mut input = match in_file {
        Some(ref p) => match open_interruptible(p, libc::O_RDONLY, 0) {
            Ok(f) => Input::File(f),
            Err(e) if e.kind() == io::ErrorKind::Interrupted && GOT_SIGINT.load(Ordering::SeqCst) => {
                print_summary(status, start, 0, 0, 0, 0, 0);
                terminate_on_sigint();
            }
            Err(e) => {
                restore_sigint_handler(old_sigint);
                eprintln!("dd: {}: {e}", p.display());
                return ExitCode::FAILURE;
            }
        },
        None => Input::Stdin(io::stdin()),
    };

    let mut output = match out_file {
        Some(ref p) => {
            let mut flags = libc::O_WRONLY | libc::O_CREAT;
            if !conv.notrunc && seek == 0 {
                flags |= libc::O_TRUNC;
            }
            match open_interruptible(p, flags, 0o666) {
                Ok(f) => Output::File(f),
                Err(e)
                    if e.kind() == io::ErrorKind::Interrupted
                        && GOT_SIGINT.load(Ordering::SeqCst) =>
                {
                    print_summary(status, start, 0, 0, 0, 0, 0);
                    terminate_on_sigint();
                }
                Err(e) => {
                    restore_sigint_handler(old_sigint);
                    eprintln!("dd: {}: {e}", p.display());
                    return ExitCode::FAILURE;
                }
            }
        }
        None => Output::Stdout(io::stdout()),
    };

    if let Err(e) = input.skip_blocks(skip, ibs) {
        if e.kind() == io::ErrorKind::Interrupted && GOT_SIGINT.load(Ordering::SeqCst) {
            print_summary(status, start, 0, 0, 0, 0, 0);
            terminate_on_sigint();
        }
        restore_sigint_handler(old_sigint);
        eprintln!("dd: skip: {e}");
        return ExitCode::FAILURE;
    }
    if let Err(e) = output.seek_blocks(seek, obs) {
        restore_sigint_handler(old_sigint);
        eprintln!("dd: {e}");
        return ExitCode::FAILURE;
    }

    let mut last_progress = start;
    let mut in_full = 0u64;
    let mut in_part = 0u64;
    let mut out_full = 0u64;
    let mut out_part = 0u64;
    let mut total_bytes = 0u64;
    let mut had_err = false;

    let mut in_buf = vec![0u8; ibs];
    let mut out_acc: Vec<u8> = Vec::with_capacity(obs);
    let direct_block =
        bs_set && !conv.lcase && !conv.ucase && !conv.swab && conv.charset.is_none();

    let mut blocks_read = 0u64;
    loop {
        if GOT_SIGINT.load(Ordering::SeqCst) {
            break;
        }
        if let Some(lim) = count {
            if blocks_read >= lim {
                break;
            }
        }

        let n = match input.read_chunk(&mut in_buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                if GOT_SIGINT.load(Ordering::SeqCst) {
                    break;
                }
                continue;
            }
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

    print_summary(
        status,
        start,
        in_full,
        in_part,
        out_full,
        out_part,
        total_bytes,
    );

    if GOT_SIGINT.load(Ordering::SeqCst) {
        terminate_on_sigint();
    }
    restore_sigint_handler(old_sigint);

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
