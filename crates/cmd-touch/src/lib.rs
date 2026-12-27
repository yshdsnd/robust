use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io;
use std::path::Path;
use std::process::ExitCode;

use robust_core::{CmdResult, os_str_bytes};

#[derive(Debug, Clone, Copy)]
enum TimeVal {
    Now,
    Omit,
    Exact(i64, i64), // (tv_sec, tv_nsec)
}

struct Options {
    aflag: bool,
    mflag: bool,
    cflag: bool,
    hflag: bool,
    adjust: Option<i64>,
    ref_file: Option<OsString>,
    timestamp: Option<(i64, i64)>,
    files: Vec<OsString>,
}

/// Parse FreeBSD `-A [-][[hh]mm]SS` relative adjustment into signed seconds.
fn parse_adjust_seconds(s: &str) -> Option<i64> {
    let (neg, digits) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s),
    };
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (hh, mm, ss): (i64, i64, i64) = match digits.len() {
        2 => (0, 0, digits.parse().ok()?),
        4 => (0, digits[0..2].parse().ok()?, digits[2..4].parse().ok()?),
        6 => (
            digits[0..2].parse().ok()?,
            digits[2..4].parse().ok()?,
            digits[4..6].parse().ok()?,
        ),
        _ => return None,
    };
    if mm >= 60 || ss >= 60 {
        return None;
    }
    let total = hh * 3600 + mm * 60 + ss;
    Some(if neg { -total } else { total })
}

/// Parse POSIX `[[CC]YY]MMDDhhmm[.SS]` timestamp into UTC/local epoch seconds via `libc::mktime`.
#[cfg(unix)]
fn parse_posix_timestamp(s: &str) -> Option<(i64, i64)> {
    let (main_part, sec_part) = match s.split_once('.') {
        Some((m, sec)) => (m, Some(sec)),
        None => (s, None),
    };
    if !main_part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let sec: i32 = match sec_part {
        Some(ss) if ss.len() == 2 && ss.bytes().all(|b| b.is_ascii_digit()) => ss.parse().ok()?,
        None => 0,
        _ => return None,
    };
    let (year, rest) = match main_part.len() {
        8 => {
            let now = unsafe { libc::time(std::ptr::null_mut()) };
            let mut tm: libc::tm = unsafe { std::mem::zeroed() };
            unsafe { libc::localtime_r(&now, &mut tm) };
            (tm.tm_year + 1900, main_part)
        }
        10 => {
            let yy: i32 = main_part[..2].parse().ok()?;
            let y = if yy >= 69 { 1900 + yy } else { 2000 + yy };
            (y, &main_part[2..])
        }
        12 => {
            let yyyy: i32 = main_part[..4].parse().ok()?;
            (yyyy, &main_part[4..])
        }
        _ => return None,
    };
    let month: i32 = rest[0..2].parse().ok()?;
    let day: i32 = rest[2..4].parse().ok()?;
    let hour: i32 = rest[4..6].parse().ok()?;
    let min: i32 = rest[6..8].parse().ok()?;

    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    tm.tm_year = year - 1900;
    tm.tm_mon = month - 1;
    tm.tm_mday = day;
    tm.tm_hour = hour;
    tm.tm_min = min;
    tm.tm_sec = sec;
    tm.tm_isdst = -1;
    tm.tm_wday = -1;
    let t = unsafe { libc::mktime(&mut tm) };
    if t == -1 && tm.tm_wday == -1 {
        return None;
    }
    Some((t as i64, 0))
}

#[cfg(not(unix))]
fn parse_posix_timestamp(_s: &str) -> Option<(i64, i64)> {
    None
}

/// Parse ISO-8601 `YYYY-MM-DD[T ]HH:MM:SS[.frac][Z]` for `-d`.
#[cfg(unix)]
fn parse_iso_timestamp(s: &str) -> Option<(i64, i64)> {
    let (s, is_utc) = match s.strip_suffix(['Z', 'z']) {
        Some(r) => (r, true),
        None => (s, false),
    };
    let (date_str, time_str) = s.split_once(['T', 't', ' '])?;
    let mut dp = date_str.split('-');
    let year: i32 = dp.next()?.parse().ok()?;
    let month: i32 = dp.next()?.parse().ok()?;
    let day: i32 = dp.next()?.parse().ok()?;

    let (hms, nsec) = match time_str.split_once(['.', ',']) {
        Some((h, frac)) => {
            let mut ns_str = frac.chars().take(9).collect::<String>();
            while ns_str.len() < 9 {
                ns_str.push('0');
            }
            (h, ns_str.parse::<i64>().ok()?)
        }
        None => (time_str, 0),
    };
    let mut tp = hms.split(':');
    let hour: i32 = tp.next()?.parse().ok()?;
    let min: i32 = tp.next()?.parse().ok()?;
    let sec: i32 = tp.next()?.parse().ok()?;

    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    tm.tm_year = year - 1900;
    tm.tm_mon = month - 1;
    tm.tm_mday = day;
    tm.tm_hour = hour;
    tm.tm_min = min;
    tm.tm_sec = sec;
    tm.tm_isdst = -1;
    tm.tm_wday = -1;
    let t = if is_utc {
        unsafe { libc::timegm(&mut tm) }
    } else {
        unsafe { libc::mktime(&mut tm) }
    };
    if t == -1 && tm.tm_wday == -1 {
        return None;
    }
    Some((t as i64, nsec))
}

#[cfg(not(unix))]
fn parse_iso_timestamp(_s: &str) -> Option<(i64, i64)> {
    None
}

fn parse_args(args: &[OsString]) -> Result<Options, Option<String>> {
    let mut aflag = false;
    let mut mflag = false;
    let mut cflag = false;
    let mut hflag = false;
    let mut adjust: Option<i64> = None;
    let mut ref_file: Option<OsString> = None;
    let mut timestamp: Option<(i64, i64)> = None;
    let mut i = 0;

    while i < args.len() {
        let bytes = os_str_bytes(&args[i]);
        if bytes.as_ref() == b"--" {
            i += 1;
            break;
        }
        if bytes.len() > 1 && bytes[0] == b'-' {
            let mut j = 1;
            while j < bytes.len() {
                match bytes[j] {
                    b'a' => {
                        aflag = true;
                        j += 1;
                    }
                    b'c' => {
                        cflag = true;
                        j += 1;
                    }
                    b'f' => j += 1, // compatibility no-op
                    b'h' => {
                        hflag = true;
                        cflag = true;
                        j += 1;
                    }
                    b'm' => {
                        mflag = true;
                        j += 1;
                    }
                    b'A' | b'r' | b't' | b'd' => {
                        let flag = bytes[j];
                        let val_os: OsString = if j + 1 < bytes.len() {
                            #[cfg(unix)]
                            {
                                use std::os::unix::ffi::OsStringExt;
                                OsString::from_vec(bytes[j + 1..].to_vec())
                            }
                            #[cfg(not(unix))]
                            {
                                OsString::from(String::from_utf8_lossy(&bytes[j + 1..]).into_owned())
                            }
                        } else {
                            i += 1;
                            if i >= args.len() {
                                return Err(None);
                            }
                            args[i].clone()
                        };
                        match flag {
                            b'A' => {
                                let s = val_os.to_str().ok_or(None)?;
                                let adj = parse_adjust_seconds(s).ok_or_else(|| {
                                    Some(format!("invalid argument to -A: {s}"))
                                })?;
                                adjust = Some(adj);
                                cflag = true;
                            }
                            b'r' => ref_file = Some(val_os),
                            b't' => {
                                let s = val_os.to_str().ok_or(None)?;
                                let ts = parse_posix_timestamp(s)
                                    .ok_or_else(|| Some(format!("out of range or illegal time specification: {s}")))?;
                                timestamp = Some(ts);
                            }
                            b'd' => {
                                let s = val_os.to_str().ok_or(None)?;
                                let ts = parse_iso_timestamp(s)
                                    .ok_or_else(|| Some(format!("out of range or illegal time specification: {s}")))?;
                                timestamp = Some(ts);
                            }
                            _ => unreachable!(),
                        }
                        break;
                    }
                    other => {
                        eprintln!("touch: illegal option -- {}", other as char);
                        return Err(None)
                    }
                }
            }
            i += 1;
        } else {
            break;
        }
    }

    if !aflag && !mflag {
        aflag = true;
        mflag = true;
    }

    let files = args[i..].to_vec();
    if files.is_empty() {
        return Err(None);
    }

    Ok(Options {
        aflag,
        mflag,
        cflag,
        hflag,
        adjust,
        ref_file,
        timestamp,
        files,
    })
}

#[cfg(unix)]
fn set_file_times(path: &Path, atime: TimeVal, mtime: TimeVal, nofollow: bool) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let to_ts = |tv: TimeVal| -> libc::timespec {
        match tv {
            TimeVal::Now => libc::timespec {
                tv_sec: 0,
                tv_nsec: libc::UTIME_NOW,
            },
            TimeVal::Omit => libc::timespec {
                tv_sec: 0,
                tv_nsec: libc::UTIME_OMIT,
            },
            TimeVal::Exact(s, ns) => libc::timespec {
                tv_sec: s as _,
                tv_nsec: ns as _,
            },
        }
    };

    let cpath = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "interior NUL"))?;
    let times = [to_ts(atime), to_ts(mtime)];
    let flags = if nofollow { libc::AT_SYMLINK_NOFOLLOW } else { 0 };
    let ret = unsafe { libc::utimensat(libc::AT_FDCWD, cpath.as_ptr(), times.as_ptr(), flags) };
    if ret != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(unix))]
fn set_file_times(_path: &Path, _atime: TimeVal, _mtime: TimeVal, _nofollow: bool) -> io::Result<()> {
    Ok(())
}

pub fn run(args: &[OsString]) -> CmdResult {
    let opts = match parse_args(args) {
        Ok(o) => o,
        Err(Some(msg)) => {
            eprintln!("touch: {msg}");
            return ExitCode::FAILURE;
        }
        Err(None) => {
            eprintln!("usage: touch [-acfhmt] [-d YYYY-MM-DDThh:mm:SS[.frac][Z]] [-r file] [-t [[CC]YY]MMDDhhmm[.SS]] file ...");
            return ExitCode::FAILURE;
        }
    };

    let (base_atime, base_mtime) = if let Some(ref rf) = opts.ref_file {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let meta = if opts.hflag {
                fs::symlink_metadata(Path::new(rf))
            } else {
                fs::metadata(Path::new(rf))
            };
            match meta {
                Ok(m) => (
                    TimeVal::Exact(m.atime(), m.atime_nsec()),
                    TimeVal::Exact(m.mtime(), m.mtime_nsec()),
                ),
                Err(e) => {
                    eprintln!("touch: {}: {e}", Path::new(rf).display());
                    return ExitCode::FAILURE;
                }
            }
        }
        #[cfg(not(unix))]
        {
            (TimeVal::Now, TimeVal::Now)
        }
    } else if let Some((s, ns)) = opts.timestamp {
        (TimeVal::Exact(s, ns), TimeVal::Exact(s, ns))
    } else {
        (TimeVal::Now, TimeVal::Now)
    };

    let atime = if opts.aflag { base_atime } else { TimeVal::Omit };
    let mtime = if opts.mflag { base_mtime } else { TimeVal::Omit };

    let mut exit_code = ExitCode::SUCCESS;
    for arg in &opts.files {
        let path = Path::new(arg);
        let exists = if opts.hflag {
            fs::symlink_metadata(path).is_ok()
        } else {
            fs::metadata(path).is_ok()
        };

        if !exists {
            if opts.cflag {
                continue;
            }
            if let Err(e) = OpenOptions::new().write(true).create(true).open(path) {
                eprintln!("touch: {}: {e}", path.display());
                exit_code = ExitCode::FAILURE;
                continue;
            }
        }

        let (cur_atime, cur_mtime) = if let Some(adj) = opts.adjust {
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                let meta = if opts.hflag {
                    fs::symlink_metadata(path)
                } else {
                    fs::metadata(path)
                };
                match meta {
                    Ok(m) => {
                        let a = match atime {
                            TimeVal::Omit => TimeVal::Omit,
                            TimeVal::Exact(s, ns) => TimeVal::Exact(s.saturating_add(adj), ns),
                            TimeVal::Now => {
                                TimeVal::Exact(m.atime().saturating_add(adj), m.atime_nsec())
                            }
                        };
                        let mt = match mtime {
                            TimeVal::Omit => TimeVal::Omit,
                            TimeVal::Exact(s, ns) => TimeVal::Exact(s.saturating_add(adj), ns),
                            TimeVal::Now => {
                                TimeVal::Exact(m.mtime().saturating_add(adj), m.mtime_nsec())
                            }
                        };
                        (a, mt)
                    }
                    Err(e) => {
                        eprintln!("touch: {}: {e}", path.display());
                        exit_code = ExitCode::FAILURE;
                        continue;
                    }
                }
            }
            #[cfg(not(unix))]
            {
                let _ = adj;
                (atime, mtime)
            }
        } else {
            (atime, mtime)
        };

        if let Err(e) = set_file_times(path, cur_atime, cur_mtime, opts.hflag) {
            eprintln!("touch: {}: {e}", path.display());
            exit_code = ExitCode::FAILURE;
        }
    }

    exit_code
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn parses_iso_and_posix_timestamps() {
        assert!(parse_iso_timestamp("2026-01-02T03:04:05Z").is_some());
        assert!(parse_posix_timestamp("202601020304.05").is_some());
        assert!(parse_posix_timestamp("bad").is_none());
    }
}
