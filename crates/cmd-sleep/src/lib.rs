use std::ffi::OsString;
use std::process::ExitCode;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use robust_core::CmdResult;

fn print_help() {
    println!("usage: sleep number[unit] [...]");
    println!("Unit can be 's' (seconds, the default), m (minutes), h (hours), or d (days).");
    println!();
    println!("ROBUST extensions:");
    println!("  --until TIME   Sleep until specified time (HH:MM[:SS] or YYYY-MM-DDTHH:MM[:SS][Z])");
    println!("  --help         Display this help message");
}

fn parse_until(spec: &str) -> Result<f64, ()> {
    let now_dur = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| ())?;
    let now_secs = now_dur.as_secs() as f64 + f64::from(now_dur.subsec_nanos()) / 1e9;
    let now_t = now_dur.as_secs() as libc::time_t;

    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe {
        libc::localtime_r(&now_t, &mut tm);
    }

    // Check ISO8601: YYYY-MM-DD[T| ]HH:MM[:SS][Z]
    if spec.len() >= 16 && spec.as_bytes()[4] == b'-' && spec.as_bytes()[7] == b'-' {
        let is_utc = spec.ends_with('Z') || spec.ends_with('z');
        let core = if is_utc { &spec[..spec.len() - 1] } else { spec };
        let year: i32 = core[0..4].parse().map_err(|_| ())?;
        let mon: i32 = core[5..7].parse().map_err(|_| ())?;
        let day: i32 = core[8..10].parse().map_err(|_| ())?;
        let sep = core.as_bytes()[10];
        if sep != b'T' && sep != b't' && sep != b' ' {
            return Err(());
        }
        let time_part = &core[11..];
        let parts: Vec<&str> = time_part.split(':').collect();
        if parts.len() != 2 && parts.len() != 3 {
            return Err(());
        }
        let hour: i32 = parts[0].parse().map_err(|_| ())?;
        let min: i32 = parts[1].parse().map_err(|_| ())?;
        let sec: i32 = if parts.len() == 3 {
            parts[2].parse().map_err(|_| ())?
        } else {
            0
        };
        let mut target_tm: libc::tm = unsafe { std::mem::zeroed() };
        target_tm.tm_year = year - 1900;
        target_tm.tm_mon = mon - 1;
        target_tm.tm_mday = day;
        target_tm.tm_hour = hour;
        target_tm.tm_min = min;
        target_tm.tm_sec = sec;
        target_tm.tm_isdst = -1;
        let target_t = if is_utc {
            unsafe { libc::timegm(&mut target_tm) }
        } else {
            unsafe { libc::mktime(&mut target_tm) }
        };
        if target_t == -1 {
            return Err(());
        }
        return Ok((target_t as f64 - now_secs).max(0.0));
    }

    // HH:MM or HH:MM:SS (local time; if already passed today, schedule for tomorrow)
    let parts: Vec<&str> = spec.split(':').collect();
    if parts.len() != 2 && parts.len() != 3 {
        return Err(());
    }
    let hour: i32 = parts[0].parse().map_err(|_| ())?;
    let min: i32 = parts[1].parse().map_err(|_| ())?;
    let sec: i32 = if parts.len() == 3 {
        parts[2].parse().map_err(|_| ())?
    } else {
        0
    };
    if !(0..=23).contains(&hour) || !(0..=59).contains(&min) || !(0..=60).contains(&sec) {
        return Err(());
    }
    tm.tm_hour = hour;
    tm.tm_min = min;
    tm.tm_sec = sec;
    tm.tm_isdst = -1;
    let mut target_t = unsafe { libc::mktime(&mut tm) };
    if target_t == -1 {
        return Err(());
    }
    if (target_t as f64) <= now_secs {
        target_t += 86400;
    }
    Ok((target_t as f64 - now_secs).max(0.0))
}

fn parse_interval(arg: &str) -> Result<f64, ()> {
    let s = arg.trim_start();
    if s.is_empty() {
        return Err(());
    }
    let (num_str, mult) = match s.as_bytes().last() {
        Some(b's') => (&s[..s.len() - 1], 1.0),
        Some(b'm') => (&s[..s.len() - 1], 60.0),
        Some(b'h') => (&s[..s.len() - 1], 3600.0),
        Some(b'd') => (&s[..s.len() - 1], 86400.0),
        _ => (s, 1.0),
    };
    let num: f64 = num_str.parse().map_err(|_| ())?;
    if num.is_nan() {
        return Err(());
    }
    Ok(num * mult)
}

enum ParseOutcome {
    Sleep(f64),
    Help,
}

fn parse_args(args: &[OsString]) -> Result<ParseOutcome, Option<String>> {
    let mut i = 0;
    while i < args.len() {
        let s = args[i].to_str().ok_or(None)?;
        if s == "--" {
            i += 1;
            break;
        }
        if s == "--help" {
            return Ok(ParseOutcome::Help);
        }
        if let Some(val) = s.strip_prefix("--until=") {
            if i + 1 < args.len() {
                return Err(None);
            }
            let secs = parse_until(val).map_err(|_| Some(val.to_string()))?;
            return Ok(ParseOutcome::Sleep(secs));
        }
        if s == "--until" {
            if i + 2 != args.len() {
                return Err(None);
            }
            let val = args[i + 1].to_str().ok_or(None)?;
            let secs = parse_until(val).map_err(|_| Some(val.to_string()))?;
            return Ok(ParseOutcome::Sleep(secs));
        }
        if s.starts_with('-') && s.len() > 1 {
            return Err(None);
        }
        break;
    }

    if i >= args.len() {
        return Err(None);
    }

    let mut total = 0.0_f64;
    for arg in &args[i..] {
        let s = arg.to_str().ok_or_else(|| Some(arg.to_string_lossy().into_owned()))?;
        match parse_interval(s) {
            Ok(secs) => total += secs,
            Err(()) => return Err(Some(s.to_string())),
        }
    }

    if total > i32::MAX as f64 {
        return Err(None);
    }

    Ok(ParseOutcome::Sleep(total))
}

fn print_usage() {
    eprintln!("usage: sleep number[unit] [...]");
    eprintln!("Unit can be 's' (seconds, the default), m (minutes), h (hours), or d (days).");
}

pub fn run(args: &[OsString]) -> CmdResult {
    let seconds = match parse_args(args) {
        Ok(ParseOutcome::Help) => {
            print_help();
            return ExitCode::SUCCESS;
        }
        Ok(ParseOutcome::Sleep(s)) => s,
        Err(Some(bad)) => {
            eprintln!("sleep: invalid time interval: {bad}");
            print_usage();
            return ExitCode::FAILURE;
        }
        Err(None) => {
            print_usage();
            return ExitCode::FAILURE;
        }
    };

    if let Err(e) = robust_core::enter_sandbox() {
        eprintln!("sleep: capsicum: {e}");
        return ExitCode::FAILURE;
    }

    if seconds < 1e-9 {
        return ExitCode::SUCCESS;
    }

    thread::sleep(Duration::from_secs_f64(seconds));
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interval_parsing() {
        assert_eq!(parse_interval("0"), Ok(0.0));
        assert_eq!(parse_interval("0.5"), Ok(0.5));
        assert_eq!(parse_interval("2s"), Ok(2.0));
        assert_eq!(parse_interval("1m"), Ok(60.0));
        assert_eq!(parse_interval("1h"), Ok(3600.0));
        assert_eq!(parse_interval("1d"), Ok(86400.0));
        assert!(parse_interval("1x").is_err());
        assert!(parse_interval("abc").is_err());
        assert!(parse_interval("NaN").is_err());
    }

    #[test]
    fn sums_multiple_intervals() {
        let args = vec![OsString::from("0.1"), OsString::from("0.2s")];
        let ParseOutcome::Sleep(total) = parse_args(&args).unwrap() else {
            panic!("expected sleep");
        };
        assert!((total - 0.3).abs() < 1e-9);
    }
}
