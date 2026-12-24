use std::ffi::OsString;
use std::process::ExitCode;
use std::thread;
use std::time::Duration;

use robust_core::CmdResult;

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

fn parse_args(args: &[OsString]) -> Result<f64, Option<String>> {
    let mut i = 0;
    while i < args.len() {
        let s = args[i].to_str().ok_or(None)?;
        if s == "--" {
            i += 1;
            break;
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

    Ok(total)
}

fn print_usage() {
    eprintln!("usage: sleep number[unit] [...]");
    eprintln!("Unit can be 's' (seconds, the default), m (minutes), h (hours), or d (days).");
}

pub fn run(args: &[OsString]) -> CmdResult {
    if let Err(e) = robust_core::enter_sandbox() {
        eprintln!("sleep: capsicum: {e}");
        return ExitCode::FAILURE;
    }

    let seconds = match parse_args(args) {
        Ok(s) => s,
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
        let total = parse_args(&args).unwrap();
        assert!((total - 0.3).abs() < 1e-9);
    }
}
