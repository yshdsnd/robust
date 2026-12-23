use std::ffi::OsString;
use std::process::ExitCode;

use robust_core::CmdResult;

const MESSAGE: &str = "This account is currently not available.";

#[cfg(unix)]
fn log_attempt() {
    use std::ffi::CStr;
    let ident = c"nologin";
    let unknown = c"UNKNOWN";
    let fmt = c"Attempted login by %s on %s";

    unsafe {
        let tt_ptr = libc::ttyname(libc::STDIN_FILENO);
        let tt = if tt_ptr.is_null() {
            unknown.as_ptr()
        } else {
            CStr::from_ptr(tt_ptr).as_ptr()
        };
        let user_ptr = libc::getlogin();
        let user = if user_ptr.is_null() {
            unknown.as_ptr()
        } else {
            CStr::from_ptr(user_ptr).as_ptr()
        };
        libc::openlog(ident.as_ptr(), libc::LOG_CONS, libc::LOG_AUTH);
        libc::syslog(libc::LOG_CRIT, fmt.as_ptr(), user, tt);
        libc::closelog();
    }
}

#[cfg(not(unix))]
fn log_attempt() {}

pub fn run(_args: &[OsString]) -> CmdResult {
    log_attempt();
    println!("{MESSAGE}");
    ExitCode::FAILURE
}
