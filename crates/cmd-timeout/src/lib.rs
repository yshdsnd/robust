use std::ffi::OsString;
use std::io;
use std::os::unix::process::CommandExt;
use std::process::{Command, ExitCode};
use std::sync::atomic::{AtomicI32, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use robust_core::CmdResult;

const EXIT_TIMEOUT: u8 = 124;
const EXIT_INVALID: u8 = 125;
const EXIT_CMD_ERROR: u8 = 126;
const EXIT_CMD_NOENT: u8 = 127;

static RECEIVED_SIG: AtomicI32 = AtomicI32::new(0);

extern "C" fn handle_signal(sig: libc::c_int) {
    RECEIVED_SIG.store(sig, Ordering::SeqCst);
}

const SIGNALS: &[(i32, &str)] = &[
    (libc::SIGHUP, "HUP"),
    (libc::SIGINT, "INT"),
    (libc::SIGQUIT, "QUIT"),
    (libc::SIGILL, "ILL"),
    (libc::SIGTRAP, "TRAP"),
    (libc::SIGABRT, "ABRT"),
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
    (libc::SIGUSR1, "USR1"),
    (libc::SIGUSR2, "USR2"),
];

fn usage() -> ExitCode {
    eprintln!(
        "Usage: timeout [-f | --foreground] [-k time | --kill-after time] \
[-p | --preserve-status] [-s signal | --signal signal] [-v | --verbose] \
<duration> <command> [arg ...]"
    );
    ExitCode::FAILURE
}

fn parse_duration(s: &str) -> Result<Duration, String> {
    if s.is_empty() {
        return Err("duration is not a number".to_string());
    }
    let last = s.as_bytes()[s.len() - 1];
    let (num_str, mult) = if last.is_ascii_alphabetic() {
        let m = match last {
            b's' => 1.0,
            b'm' => 60.0,
            b'h' => 3600.0,
            b'd' => 86400.0,
            other => {
                eprintln!("timeout: illegal option -- {}", other as char);
                return Err("duration unit suffix invalid".to_string())
            }
        };
        (&s[..s.len() - 1], m)
    } else {
        (s, 1.0)
    };

    let val: f64 = num_str
        .parse()
        .map_err(|_| "duration is not a number".to_string())?;
    if !val.is_finite() || val < 0.0 || val * mult >= 100_000_000.0 {
        return Err("duration out of range".to_string());
    }
    Ok(Duration::from_secs_f64(val * mult))
}

fn parse_signal(spec: &str) -> Option<i32> {
    if let Ok(n) = spec.parse::<i32>() {
        if n > 0 && SIGNALS.iter().any(|&(s, _)| s == n) {
            return Some(n);
        }
        return None;
    }
    let upper = spec.to_ascii_uppercase();
    let trimmed = upper.strip_prefix("SIG").unwrap_or(&upper);
    SIGNALS
        .iter()
        .find(|&&(_, name)| name == trimmed)
        .map(|&(n, _)| n)
}

fn sig_name(sig: i32) -> &'static str {
    SIGNALS
        .iter()
        .find(|&&(n, _)| n == sig)
        .map(|&(_, name)| name)
        .unwrap_or("UNKNOWN")
}

struct Options {
    foreground: bool,
    preserve: bool,
    verbose: bool,
    killsig: i32,
    kill_after: Option<Duration>,
    duration: Duration,
    command: Vec<OsString>,
}

fn parse_args(args: &[OsString]) -> Result<Options, ExitCode> {
    let mut foreground = false;
    let mut preserve = false;
    let mut verbose = false;
    let mut killsig = libc::SIGTERM;
    let mut kill_after: Option<Duration> = None;

    let mut i = 0;
    while i < args.len() {
        let s = args[i].to_string_lossy();
        if s == "--" {
            i += 1;
            break;
        }
        if !s.starts_with('-') || s == "-" {
            break;
        }
        if s.starts_with("--") {
            if s == "--foreground" {
                foreground = true;
            } else if s == "--preserve-status" {
                preserve = true;
            } else if s == "--verbose" {
                verbose = true;
            } else if s == "--help" {
                return Err(usage());
            } else if let Some(val) = s.strip_prefix("--kill-after=") {
                kill_after = Some(parse_duration(val).map_err(|e| {
                    eprintln!("timeout: {e}");
                    ExitCode::from(EXIT_INVALID)
                })?);
            } else if s == "--kill-after" {
                i += 1;
                if i >= args.len() {
                    return Err(usage());
                }
                let val = args[i].to_string_lossy();
                kill_after = Some(parse_duration(&val).map_err(|e| {
                    eprintln!("timeout: {e}");
                    ExitCode::from(EXIT_INVALID)
                })?);
            } else if let Some(val) = s.strip_prefix("--signal=") {
                killsig = parse_signal(val).ok_or_else(|| {
                    eprintln!("timeout: invalid signal");
                    ExitCode::from(EXIT_INVALID)
                })?;
            } else if s == "--signal" {
                i += 1;
                if i >= args.len() {
                    return Err(usage());
                }
                let val = args[i].to_string_lossy();
                killsig = parse_signal(&val).ok_or_else(|| {
                    eprintln!("timeout: invalid signal");
                    ExitCode::from(EXIT_INVALID)
                })?;
            } else {
                return Err(usage());
            }
            i += 1;
            continue;
        }

        let chars: Vec<char> = s[1..].chars().collect();
        let mut idx = 0;
        while idx < chars.len() {
            match chars[idx] {
                'f' => foreground = true,
                'p' => preserve = true,
                'v' => verbose = true,
                'h' => return Err(usage()),
                'k' => {
                    let rest: String = chars[idx + 1..].iter().collect();
                    let val = if !rest.is_empty() {
                        rest
                    } else {
                        i += 1;
                        if i >= args.len() {
                            return Err(usage());
                        }
                        args[i].to_string_lossy().into_owned()
                    };
                    kill_after = Some(parse_duration(&val).map_err(|e| {
                        eprintln!("timeout: {e}");
                        ExitCode::from(EXIT_INVALID)
                    })?);
                    break;
                }
                's' => {
                    let rest: String = chars[idx + 1..].iter().collect();
                    let val = if !rest.is_empty() {
                        rest
                    } else {
                        i += 1;
                        if i >= args.len() {
                            return Err(usage());
                        }
                        args[i].to_string_lossy().into_owned()
                    };
                    killsig = parse_signal(&val).ok_or_else(|| {
                        eprintln!("timeout: invalid signal");
                        ExitCode::from(EXIT_INVALID)
                    })?;
                    break;
                }
                other => {
                    eprintln!("timeout: illegal option -- {other}");
                    return Err(usage())
                }
            }
            idx += 1;
        }
        i += 1;
    }

    if args.len().saturating_sub(i) < 2 {
        return Err(usage());
    }

    let dur_str = args[i].to_string_lossy();
    let duration = parse_duration(&dur_str).map_err(|e| {
        eprintln!("timeout: {e}");
        ExitCode::from(EXIT_INVALID)
    })?;

    Ok(Options {
        foreground,
        preserve,
        verbose,
        killsig,
        kill_after,
        duration,
        command: args[i + 1..].to_vec(),
    })
}

fn send_signal(pid: libc::pid_t, sig: i32, foreground: bool, verbose: bool, cmd_name: &str) {
    if verbose {
        eprintln!(
            "timeout: sending signal {}({sig}) to command '{cmd_name}'",
            sig_name(sig)
        );
    }
    let target = if foreground { pid } else { -pid };
    unsafe {
        libc::kill(target, sig);
        if sig != libc::SIGKILL && sig != libc::SIGSTOP && sig != libc::SIGCONT {
            libc::kill(target, libc::SIGCONT);
        }
    }
}

pub fn run(args: &[OsString]) -> CmdResult {
    let opts = match parse_args(args) {
        Ok(o) => o,
        Err(code) => return code,
    };

    RECEIVED_SIG.store(0, Ordering::SeqCst);

    unsafe {
        for &sig in &[libc::SIGTERM, libc::SIGINT, libc::SIGHUP, libc::SIGQUIT] {
            libc::signal(sig, handle_signal as *const () as libc::sighandler_t);
        }
        libc::signal(libc::SIGTTIN, libc::SIG_IGN);
        libc::signal(libc::SIGTTOU, libc::SIG_IGN);
    }

    let mut cmd = Command::new(&opts.command[0]);
    cmd.args(&opts.command[1..]);
    let foreground = opts.foreground;
    let killsig = opts.killsig;
    unsafe {
        cmd.pre_exec(move || {
            if !foreground {
                libc::setpgid(0, 0);
            }
            libc::signal(killsig, libc::SIG_DFL);
            libc::signal(libc::SIGTTIN, libc::SIG_DFL);
            libc::signal(libc::SIGTTOU, libc::SIG_DFL);
            Ok(())
        });
    }

    let child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let code = if e.kind() == io::ErrorKind::NotFound {
                EXIT_CMD_NOENT
            } else {
                EXIT_CMD_ERROR
            };
            eprintln!("timeout: exec({}): {e}", opts.command[0].to_string_lossy());
            return ExitCode::from(code);
        }
    };

    let pid = child.id() as libc::pid_t;
    let cmd_name = opts.command[0].to_string_lossy().into_owned();
    let start = Instant::now();
    let has_timeout = !opts.duration.is_zero();

    let mut timedout = false;
    let mut second_kill_at: Option<Instant> = None;
    let mut second_kill_sent = false;
    let mut status: libc::c_int = 0;

    loop {
        let wp = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
        if wp == pid {
            break;
        }
        if wp < 0 {
            let err = io::Error::last_os_error();
            if err.kind() != io::ErrorKind::Interrupted {
                break;
            }
        }

        let ext_sig = RECEIVED_SIG.swap(0, Ordering::SeqCst);
        if ext_sig != 0 {
            send_signal(pid, ext_sig, opts.foreground, opts.verbose, &cmd_name);
            if let Some(ka) = opts.kill_after {
                if second_kill_at.is_none() && !ka.is_zero() {
                    second_kill_at = Some(Instant::now() + ka);
                }
            }
        }

        let now = Instant::now();
        if has_timeout && !timedout && now.duration_since(start) >= opts.duration {
            timedout = true;
            send_signal(pid, opts.killsig, opts.foreground, opts.verbose, &cmd_name);
            if let Some(ka) = opts.kill_after {
                if !ka.is_zero() {
                    second_kill_at = Some(now + ka);
                } else {
                    second_kill_sent = true;
                    send_signal(pid, libc::SIGKILL, opts.foreground, opts.verbose, &cmd_name);
                }
            }
        }

        if let Some(deadline) = second_kill_at {
            if !second_kill_sent && now >= deadline {
                second_kill_sent = true;
                send_signal(pid, libc::SIGKILL, opts.foreground, opts.verbose, &cmd_name);
            }
        }

        thread::sleep(Duration::from_millis(5));
    }

    if timedout && !opts.preserve {
        return ExitCode::from(EXIT_TIMEOUT);
    }

    if libc::WIFEXITED(status) {
        ExitCode::from(libc::WEXITSTATUS(status) as u8)
    } else if libc::WIFSIGNALED(status) {
        let sig = libc::WTERMSIG(status);
        ExitCode::from((128 + sig) as u8)
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_durations_and_signals() {
        assert_eq!(parse_duration("5").unwrap(), Duration::from_secs(5));
        assert_eq!(parse_duration("0.5s").unwrap(), Duration::from_millis(500));
        assert_eq!(parse_duration("2m").unwrap(), Duration::from_secs(120));
        assert_eq!(parse_duration("1h").unwrap(), Duration::from_secs(3600));
        assert_eq!(parse_duration("1d").unwrap(), Duration::from_secs(86400));
        assert!(parse_duration("abc").is_err());
        assert_eq!(parse_signal("KILL"), Some(libc::SIGKILL));
        assert_eq!(parse_signal("9"), Some(libc::SIGKILL));
    }
}
