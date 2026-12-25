use std::ffi::{CString, OsString};
use std::io::{self, BufRead, Write};
use std::os::unix::ffi::OsStrExt;
use std::process::ExitCode;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use robust_core::{enter_sandbox, init_locale_time};

fn usage() -> ExitCode {
    eprintln!("usage: ts [-i | -s] [-m] [format]");
    ExitCode::FAILURE
}

fn format_wall(fmt: &str, now: SystemTime) -> String {
    let dur = now.duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO);
    let sec = dur.as_secs() as libc::time_t;
    let usec = dur.subsec_micros();
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe {
        libc::localtime_r(&sec, &mut tm);
    }
    let expanded = fmt.replace("%.S", &format!("%S.{usec:06}"));
    let Ok(c_fmt) = CString::new(expanded.as_str()) else {
        return String::new();
    };
    let mut buf = [0u8; 256];
    let n = unsafe {
        libc::strftime(
            buf.as_mut_ptr() as *mut libc::c_char,
            buf.len(),
            c_fmt.as_ptr(),
            &tm,
        )
    };
    String::from_utf8_lossy(&buf[..n]).into_owned()
}

fn format_elapsed(fmt: &str, d: Duration) -> String {
    let total_secs = d.as_secs();
    let hours = total_secs / 3600;
    let mins = (total_secs % 3600) / 60;
    let secs = total_secs % 60;
    let usec = d.subsec_micros();
    let mut out = fmt.replace("%.S", &format!("{secs:02}.{usec:06}"));
    out = out.replace("%H", &format!("{hours:02}"));
    out = out.replace("%M", &format!("{mins:02}"));
    out = out.replace("%S", &format!("{secs:02}"));
    out = out.replace("%T", &format!("{hours:02}:{mins:02}:{secs:02}"));
    out
}

pub fn run(args: &[OsString]) -> ExitCode {
    init_locale_time();

    let mut incremental = false; // -i
    let mut since_start = false; // -s
    let mut _monotonic = false;  // -m
    let mut fmt_arg: Option<String> = None;

    let mut i = 0;
    let mut parsing_opts = true;
    while i < args.len() {
        if parsing_opts {
            let b = args[i].as_bytes();
            if b == b"--" {
                parsing_opts = false;
                i += 1;
                continue;
            }
            if b.len() > 1 && b[0] == b'-' {
                for &ch in &b[1..] {
                    match ch {
                        b'i' => {
                            incremental = true;
                            since_start = false;
                        }
                        b's' => {
                            since_start = true;
                            incremental = false;
                        }
                        b'm' => _monotonic = true,
                        other => {
                            eprintln!("ts: illegal option -- {}", other as char);
                            return usage()
                        }
                    }
                }
                i += 1;
                continue;
            }
            parsing_opts = false;
        }
        if fmt_arg.is_none() {
            fmt_arg = Some(args[i].to_string_lossy().into_owned());
        } else {
            return usage();
        }
        i += 1;
    }

    let fmt = fmt_arg.unwrap_or_else(|| {
        if incremental || since_start {
            "%H:%M:%S".to_string()
        } else {
            "%b %d %H:%M:%S".to_string()
        }
    });

    let _ = enter_sandbox();

    let start = Instant::now();
    let mut prev = start;
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());
    let mut line = Vec::new();
    let mut lock = stdin.lock();

    loop {
        line.clear();
        match lock.read_until(b'\n', &mut line) {
            Ok(0) => break,
            Ok(_) => {
                let ts = if incremental {
                    let now = Instant::now();
                    let delta = now.duration_since(prev);
                    prev = now;
                    format_elapsed(&fmt, delta)
                } else if since_start {
                    format_elapsed(&fmt, start.elapsed())
                } else {
                    format_wall(&fmt, SystemTime::now())
                };
                if write!(out, "{ts} ").is_err() || out.write_all(&line).is_err() || out.flush().is_err() {
                    break;
                }
            }
            Err(e) => {
                eprintln!("ts: stdin: {e}");
                return ExitCode::FAILURE;
            }
        }
    }

    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elapsed_formatting() {
        let d = Duration::from_secs(3661);
        assert_eq!(format_elapsed("%H:%M:%S", d), "01:01:01");
    }
}
