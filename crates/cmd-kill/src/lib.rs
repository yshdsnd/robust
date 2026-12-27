use std::ffi::OsString;
use std::io::{self, Write};
use std::process::ExitCode;

use robust_core::CmdResult;
use robust_core::signal::{SIGNALS, parse_signal as core_parse_signal, signal_name as sig_to_name};

fn usage() -> ExitCode {
    eprintln!("usage: kill [-s signal_name] pid ...");
    eprintln!("       kill -l [exit_status]");
    eprintln!("       kill -signal_name pid ...");
    eprintln!("       kill -signal_number pid ...");
    ExitCode::from(2)
}

fn print_signals<W: Write>(mut w: W) {
    let half = SIGNALS.len() / 2;
    for (idx, &(_, name)) in SIGNALS.iter().enumerate() {
        let _ = write!(w, "{name}");
        if idx + 1 == half || idx + 1 == SIGNALS.len() {
            let _ = writeln!(w);
        } else {
            let _ = write!(w, " ");
        }
    }
}

fn nosig(name: &str) -> ExitCode {
    eprintln!("kill: unknown signal {name}; valid signals:");
    print_signals(io::stderr());
    ExitCode::from(2)
}

fn parse_signal(spec: &str) -> Option<i32> {
    if spec == "0" {
        return Some(0);
    }
    if let Ok(n) = spec.parse::<i32>() {
        return if n > 0 && SIGNALS.iter().any(|&(s, _)| s == n) {
            Some(n)
        } else {
            None
        };
    }
    core_parse_signal(spec)
}

pub fn run(args: &[OsString]) -> CmdResult {
    if args.is_empty() {
        return usage();
    }

    let first = args[0].to_string_lossy();
    if first == "-l" {
        if args.len() > 2 {
            return usage();
        }
        if args.len() == 2 {
            let s = args[1].to_string_lossy();
            if s.bytes().next().is_some_and(|b| b.is_ascii_digit()) {
                let mut num = match s.parse::<i32>() {
                    Ok(n) => n,
                    Err(_) => {
                        eprintln!("kill: invalid signal number: {s}");
                        return ExitCode::from(2);
                    }
                };
                if num >= 128 {
                    num -= 128;
                }
                match sig_to_name(num) {
                    Some(name) => {
                        println!("{name}");
                        return ExitCode::SUCCESS;
                    }
                    None => return nosig(&s),
                }
            }
            match core_parse_signal(&s) {
                Some(num) => {
                    println!("{num}");
                    return ExitCode::SUCCESS;
                }
                None => return nosig(&s),
            }
        }
        print_signals(io::stdout());
        return ExitCode::SUCCESS;
    }

    let mut numsig = libc::SIGTERM;
    let mut i = 0;

    if first == "-s" {
        if args.len() < 2 {
            eprintln!("kill: option requires an argument -- s");
            return usage();
        }
        let s = args[1].to_string_lossy();
        match parse_signal(&s) {
            Some(n) => numsig = n,
            None => return nosig(&s),
        }
        i = 2;
    } else if first.starts_with('-') && !first.starts_with("--") {
        let s = &first[1..];
        match parse_signal(s) {
            Some(n) => numsig = n,
            None => return nosig(s),
        }
        i = 1;
    }

    if i < args.len() && args[i].to_string_lossy().starts_with("--") {
        i += 1;
    }

    if i >= args.len() {
        return usage();
    }

    let mut errors = false;
    for arg in &args[i..] {
        let s = arg.to_string_lossy();
        let pid: libc::pid_t = match s.parse::<i32>() {
            Ok(p) => p,
            Err(_) => {
                eprintln!("kill: illegal process id: {s}");
                return ExitCode::from(2);
            }
        };
        if unsafe { libc::kill(pid, numsig) } != 0 {
            let err = io::Error::last_os_error().to_string();
            let clean = err.split(" (os error ").next().unwrap_or(&err);
            eprintln!("kill: {s}: {clean}");
            errors = true;
        }
    }

    if errors {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_signals() {
        assert_eq!(parse_signal("0"), Some(0));
        assert_eq!(parse_signal("TERM"), Some(libc::SIGTERM));
        assert_eq!(parse_signal("sigterm"), Some(libc::SIGTERM));
        assert_eq!(parse_signal("9"), Some(libc::SIGKILL));
        assert_eq!(parse_signal("NOSUCH"), None);
        assert_eq!(sig_to_name(libc::SIGTERM), Some("TERM"));
    }
}
