use std::ffi::{CString, OsString};
use std::os::unix::ffi::OsStrExt;
use std::process::ExitCode;

use regex::RegexBuilder;
use robust_core::proc::{SIGNAL_NAMES, list_processes, parse_signal};

fn usage() -> ExitCode {
    eprintln!("usage: killall [-delmsvI] [-u user] [-j jid] [-SIGNAL] procname ...");
    ExitCode::FAILURE
}

fn resolve_uid(spec: &str) -> Result<u32, String> {
    if let Ok(u) = spec.parse::<u32>() {
        return Ok(u);
    }
    let c = CString::new(spec).map_err(|_| format!("invalid user: {spec}"))?;
    let pw = unsafe { libc::getpwnam(c.as_ptr()) };
    if pw.is_null() {
        Err(format!("unknown user: {spec}"))
    } else {
        Ok(unsafe { (*pw).pw_uid })
    }
}

pub fn run(args: &[OsString]) -> ExitCode {
    let mut use_euid = false;
    let mut dry_run = false;
    let mut verbose = false;
    let mut regex_mode = false;
    let mut ignore_case = false;
    let mut user_filter: Option<u32> = None;
    let mut jid_filter: Option<i32> = None;
    let mut signal: libc::c_int = libc::SIGTERM;
    let mut names: Vec<String> = Vec::new();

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
                let s = args[i].to_string_lossy();
                let rest = &s[1..];
                if rest == "l" {
                    println!("{}", SIGNAL_NAMES.join(" "));
                    return ExitCode::SUCCESS;
                }
                if let Some(sig) = parse_signal(rest) {
                    signal = sig;
                    i += 1;
                    continue;
                }
                let mut j = 1;
                while j < b.len() {
                    match b[j] {
                        b'e' => use_euid = true,
                        b'd' | b's' => dry_run = true,
                        b'v' => verbose = true,
                        b'm' => regex_mode = true,
                        b'I' => ignore_case = true,
                        b'l' => {
                            println!("{}", SIGNAL_NAMES.join(" "));
                            return ExitCode::SUCCESS;
                        }
                        b'u' | b'j' => {
                            let opt = b[j];
                            let val = if j + 1 < b.len() {
                                String::from_utf8_lossy(&b[j + 1..]).into_owned()
                            } else if i + 1 < args.len() {
                                i += 1;
                                args[i].to_string_lossy().into_owned()
                            } else {
                                return usage();
                            };
                            match opt {
                                b'u' => match resolve_uid(&val) {
                                    Ok(u) => user_filter = Some(u),
                                    Err(e) => {
                                        eprintln!("killall: {e}");
                                        return ExitCode::FAILURE;
                                    }
                                },
                                b'j' => match val.parse::<i32>() {
                                    Ok(jid) => jid_filter = Some(jid),
                                    Err(_) => {
                                        eprintln!("killall: invalid jid: {val}");
                                        return ExitCode::FAILURE;
                                    }
                                },
                                _ => unreachable!(),
                            }
                            break;
                        }
                        other => {
                            eprintln!("killall: illegal option -- {}", other as char);
                            return usage()
                        }
                    }
                    j += 1;
                }
                i += 1;
                continue;
            }
            parsing_opts = false;
        }
        names.push(args[i].to_string_lossy().into_owned());
        i += 1;
    }

    if names.is_empty() && user_filter.is_none() && jid_filter.is_none() {
        return usage();
    }

    let regexes = if regex_mode {
        let mut v = Vec::new();
        for pat in &names {
            match RegexBuilder::new(pat).case_insensitive(ignore_case).build() {
                Ok(re) => v.push(re),
                Err(e) => {
                    eprintln!("killall: invalid regex `{pat}': {e}");
                    return ExitCode::FAILURE;
                }
            }
        }
        Some(v)
    } else {
        None
    };

    let procs = match list_processes(false) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("killall: {e}");
            return ExitCode::FAILURE;
        }
    };

    let my_pid = std::process::id() as i32;
    let my_uid = unsafe { libc::geteuid() };

    let mut matched_any = false;
    for p in &procs {
        if p.pid == my_pid {
            continue;
        }
        let proc_uid = if use_euid { p.uid } else { p.ruid };
        if let Some(u) = user_filter {
            if proc_uid != u {
                continue;
            }
        } else if my_uid != 0 && proc_uid != my_uid {
            continue;
        }
        if let Some(j) = jid_filter {
            if p.jid != j {
                continue;
            }
        }

        if !names.is_empty() {
            let name_ok = if let Some(ref res) = regexes {
                res.iter().any(|re| re.is_match(&p.comm))
            } else if ignore_case {
                names.iter().any(|n| n.eq_ignore_ascii_case(&p.comm))
            } else {
                names.iter().any(|n| n == &p.comm)
            };
            if !name_ok {
                continue;
            }
        }

        matched_any = true;
        if dry_run {
            println!("kill -{signal} {}", p.pid);
        } else {
            let rc = unsafe { libc::kill(p.pid as libc::pid_t, signal) };
            if rc == 0 {
                if verbose {
                    println!("kill -{signal} {} ({})", p.pid, p.comm);
                }
            } else {
                let err = std::io::Error::last_os_error();
                if err.raw_os_error() != Some(libc::ESRCH) {
                    eprintln!("killall: warning: kill -TERM {}: {err}", p.pid);
                }
            }
        }
    }

    if !matched_any {
        eprintln!("No matching processes were found");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signal_list_nonempty() {
        assert!(SIGNAL_NAMES.contains(&"TERM"));
        assert!(SIGNAL_NAMES.contains(&"KILL"));
    }
}
