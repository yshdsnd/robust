//! Safe `localtime_r` / `gmtime_r` / `strftime` time formatting helpers.

use std::ffi::CString;

/// Format a broken-down `libc::tm` with a `strftime(3)` format string.
#[cfg(unix)]
pub fn format_tm(tm: &libc::tm, fmt: &str) -> Option<String> {
    let c_fmt = CString::new(fmt).ok()?;
    let mut buf = [0u8; 256];
    let n = unsafe {
        libc::strftime(
            buf.as_mut_ptr() as *mut libc::c_char,
            buf.len(),
            c_fmt.as_ptr(),
            tm,
        )
    };
    Some(String::from_utf8_lossy(&buf[..n]).into_owned())
}

/// Format a UNIX epoch timestamp (seconds) in local time using `strftime(3)`.
#[cfg(unix)]
pub fn format_local(epoch_sec: i64, fmt: &str) -> Option<String> {
    let t = epoch_sec as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
        return None;
    }
    format_tm(&tm, fmt)
}

/// Format a UNIX epoch timestamp (seconds) in UTC using `strftime(3)`.
#[cfg(unix)]
pub fn format_utc(epoch_sec: i64, fmt: &str) -> Option<String> {
    let t = epoch_sec as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::gmtime_r(&t, &mut tm) }.is_null() {
        return None;
    }
    format_tm(&tm, fmt)
}

/// Return current UNIX epoch timestamp in seconds.
#[cfg(unix)]
pub fn now_epoch_secs() -> i64 {
    unsafe { libc::time(std::ptr::null_mut()) as i64 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_utc_epoch() {
        assert_eq!(
            format_utc(0, "%Y-%m-%d %H:%M:%S").as_deref(),
            Some("1970-01-01 00:00:00")
        );
    }
}
