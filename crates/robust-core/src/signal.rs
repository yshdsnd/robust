//! Common UNIX/FreeBSD signal name and number conversion utilities.

pub const SIGNALS: &[(libc::c_int, &str)] = &[
    (libc::SIGHUP, "HUP"),
    (libc::SIGINT, "INT"),
    (libc::SIGQUIT, "QUIT"),
    (libc::SIGILL, "ILL"),
    (libc::SIGTRAP, "TRAP"),
    (libc::SIGABRT, "ABRT"),
    #[cfg(any(target_os = "freebsd", target_os = "macos"))]
    (libc::SIGEMT, "EMT"),
    (libc::SIGFPE, "FPE"),
    (libc::SIGKILL, "KILL"),
    (libc::SIGBUS, "BUS"),
    (libc::SIGSEGV, "SEGV"),
    (libc::SIGSYS, "SYS"),
    (libc::SIGPIPE, "PIPE"),
    (libc::SIGALRM, "ALRM"),
    (libc::SIGTERM, "TERM"),
    (libc::SIGURG, "URG"),
    (libc::SIGSTOP, "STOP"),
    (libc::SIGTSTP, "TSTP"),
    (libc::SIGCONT, "CONT"),
    (libc::SIGCHLD, "CHLD"),
    (libc::SIGTTIN, "TTIN"),
    (libc::SIGTTOU, "TTOU"),
    (libc::SIGIO, "IO"),
    (libc::SIGXCPU, "XCPU"),
    (libc::SIGXFSZ, "XFSZ"),
    (libc::SIGVTALRM, "VTALRM"),
    (libc::SIGPROF, "PROF"),
    (libc::SIGWINCH, "WINCH"),
    #[cfg(any(target_os = "freebsd", target_os = "macos"))]
    (libc::SIGINFO, "INFO"),
    (libc::SIGUSR1, "USR1"),
    (libc::SIGUSR2, "USR2"),
];

pub const SIGNAL_NAMES: &[&str] = &[
    "HUP", "INT", "QUIT", "ILL", "TRAP", "ABRT", "EMT", "FPE", "KILL", "BUS", "SEGV", "SYS",
    "PIPE", "ALRM", "TERM", "URG", "STOP", "TSTP", "CONT", "CHLD", "TTIN", "TTOU", "IO", "XCPU",
    "XFSZ", "VTALRM", "PROF", "WINCH", "INFO", "USR1", "USR2",
];

/// Convert a signal number to its short POSIX name (without `SIG` prefix).
pub fn signal_name(num: libc::c_int) -> Option<&'static str> {
    if num == 0 {
        return Some("EXIT");
    }
    SIGNALS.iter().find(|&&(n, _)| n == num).map(|&(_, name)| name)
}

/// Parse a signal name (`HUP`, `SIGKILL`, `TERM`, `EXIT`, `IOT`, `CLD`, etc.) or signal number.
pub fn parse_signal(spec: &str) -> Option<libc::c_int> {
    if spec == "0" {
        return Some(0);
    }
    if let Ok(num) = spec.parse::<libc::c_int>() {
        if (0..=64).contains(&num) {
            return Some(num);
        }
        return None;
    }
    let upper = spec.to_ascii_uppercase();
    let trimmed = upper.strip_prefix("SIG").unwrap_or(&upper);
    match trimmed {
        "EXIT" => Some(0),
        "IOT" => Some(libc::SIGABRT),
        "CLD" => Some(libc::SIGCHLD),
        _ => SIGNALS
            .iter()
            .find(|&&(_, name)| name == trimmed)
            .map(|&(n, _)| n),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_names_and_numbers() {
        assert_eq!(parse_signal("TERM"), Some(libc::SIGTERM));
        assert_eq!(parse_signal("sigkill"), Some(libc::SIGKILL));
        assert_eq!(parse_signal("IOT"), Some(libc::SIGABRT));
        assert_eq!(parse_signal("CLD"), Some(libc::SIGCHLD));
        assert_eq!(parse_signal("0"), Some(0));
        assert_eq!(parse_signal("9"), Some(9));
        assert_eq!(parse_signal("NOPE"), None);
        assert_eq!(signal_name(0), Some("EXIT"));
        assert_eq!(signal_name(libc::SIGTERM), Some("TERM"));
    }
}
