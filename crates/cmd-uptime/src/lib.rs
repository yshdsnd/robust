//! `uptime` — show how long the system has been running, logged-in users, and load averages.

use std::ffi::OsString;
use std::process::ExitCode;

use robust_core::json_quote;

fn print_help() {
    println!("usage: uptime");
    println!();
    println!("ROBUST extensions:");
    println!("  --json    Output uptime and load averages as JSON");
    println!("  --help    Display this help message");
}

#[cfg(any(target_os = "freebsd", target_os = "macos"))]
fn get_uptime_secs(now_sec: i64) -> u64 {
    let mut mib = [libc::CTL_KERN, libc::KERN_BOOTTIME];
    let mut boottime = libc::timeval {
        tv_sec: 0,
        tv_usec: 0,
    };
    let mut len = std::mem::size_of::<libc::timeval>();
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            2,
            &mut boottime as *mut libc::timeval as *mut libc::c_void,
            &mut len,
            std::ptr::null_mut() as _,
            0,
        )
    };
    if rc == 0 && now_sec >= boottime.tv_sec {
        (now_sec - boottime.tv_sec) as u64
    } else {
        0
    }
}

#[cfg(not(any(target_os = "freebsd", target_os = "macos")))]
fn get_uptime_secs(_now_sec: i64) -> u64 {
    if let Ok(s) = std::fs::read_to_string("/proc/uptime") {
        if let Some(first) = s.split_whitespace().next() {
            if let Ok(f) = first.parse::<f64>() {
                return f.max(0.0) as u64;
            }
        }
    }
    0
}

fn get_loadavg() -> [f64; 3] {
    let mut avg = [0.0f64; 3];
    let n = unsafe { libc::getloadavg(avg.as_mut_ptr(), 3) };
    if n < 0 {
        [0.0, 0.0, 0.0]
    } else {
        avg
    }
}

fn count_logged_in_users() -> usize {
    let mut count = 0usize;
    unsafe {
        libc::setutxent();
        loop {
            let ent = libc::getutxent();
            if ent.is_null() {
                break;
            }
            if (*ent).ut_type == libc::USER_PROCESS {
                count += 1;
            }
        }
        libc::endutxent();
    }
    count
}

fn format_local_clock(now_sec: libc::time_t) -> String {
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe {
        libc::localtime_r(&now_sec, &mut tm);
    }
    format!("{:2}:{:02}:{:02}", tm.tm_hour, tm.tm_min, tm.tm_sec)
}

pub fn format_uptime_duration(secs: u64) -> String {
    let total_mins = (secs + 30) / 60;
    let days = total_mins / (24 * 60);
    let rem = total_mins % (24 * 60);
    let hours = rem / 60;
    let mins = rem % 60;

    let mut parts = Vec::new();
    if days > 0 {
        parts.push(format!(
            "{days} {}",
            if days == 1 { "day" } else { "days" }
        ));
    }
    if hours > 0 {
        parts.push(format!("{hours}:{mins:02}"));
    } else {
        parts.push(format!(
            "{mins} {}",
            if mins == 1 { "min" } else { "mins" }
        ));
    }
    parts.join(", ")
}

pub fn run(args: &[OsString]) -> ExitCode {
    let mut json = false;
    for arg in args {
        let s = arg.to_string_lossy();
        match s.as_ref() {
            "--help" => {
                print_help();
                return ExitCode::SUCCESS;
            }
            "--json" => json = true,
            _ if s.starts_with('-') => {
                eprintln!(
                    "uptime: illegal option -- {}",
                    s.chars().nth(1).unwrap_or('?')
                );
                eprintln!("usage: uptime");
                return ExitCode::FAILURE;
            }
            _ => {
                eprintln!("usage: uptime");
                return ExitCode::FAILURE;
            }
        }
    }

    let now_sec = unsafe { libc::time(std::ptr::null_mut()) };
    let up_secs = get_uptime_secs(now_sec);
    let users = count_logged_in_users();
    let avg = get_loadavg();
    let clock = format_local_clock(now_sec);

    if json {
        println!(
            "{{\"time\":{},\"uptime_seconds\":{},\"users\":{},\"load_averages\":[{:.2},{:.2},{:.2}]}}",
            json_quote(clock.trim()),
            up_secs,
            users,
            avg[0],
            avg[1],
            avg[2]
        );
    } else {
        let dur = format_uptime_duration(up_secs);
        let user_word = if users == 1 { "user" } else { "users" };
        println!(
            "{clock}  up {dur}, {users} {user_word}, load averages: {:.2}, {:.2}, {:.2}",
            avg[0], avg[1], avg[2]
        );
    }

    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_durations() {
        assert_eq!(format_uptime_duration(60), "1 min");
        assert_eq!(format_uptime_duration(3600 + 300), "1:05");
        assert_eq!(format_uptime_duration(86400 + 7200 + 180), "1 day, 2:03");
        assert_eq!(format_uptime_duration(3 * 86400 + 120), "3 days, 2 mins");
    }
}
