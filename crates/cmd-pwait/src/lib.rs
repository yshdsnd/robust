use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io;
use std::process::ExitCode;
use std::thread;
use std::time::{Duration, Instant};

use robust_core::CmdResult;

const EX_USAGE: u8 = 64;
const EX_DATAERR: u8 = 65;
const EXIT_TIMEOUT: u8 = 124;

fn usage() -> ExitCode {
    eprintln!("usage: pwait [-oprv] [-t timeout] pid ...");
    ExitCode::from(EX_USAGE)
}

fn parse_timeout(s: &str) -> Result<Duration, &'static str> {
    if s.is_empty() {
        return Err("timeout value");
    }
    let last = s.as_bytes()[s.len() - 1];
    let (num_str, mult) = if last.is_ascii_alphabetic() {
        let m = match last {
            b's' => 1.0,
            b'm' => 60.0,
            b'h' => 3600.0,
            _ => {
                return Err("timeout unit");
            }
        };
        (&s[..s.len() - 1], m)
    } else {
        (s, 1.0)
    };
    let val: f64 = num_str.parse().map_err(|_| "timeout value")?;
    if !val.is_finite() || val < 0.0 || val * mult > 100_000_000.0 {
        return Err("timeout value");
    }
    Ok(Duration::from_secs_f64(val * mult))
}

fn pid_alive(pid: libc::pid_t) -> bool {
    let rc = unsafe { libc::kill(pid, 0) };
    if rc == 0 {
        return true;
    }
    let err = io::Error::last_os_error();
    err.raw_os_error() == Some(libc::EPERM)
}

pub fn run(args: &[OsString]) -> CmdResult {
    let mut oflag = false;
    let mut pflag = false;
    let mut rflag = false;
    let mut verbose = false;
    let mut timeout: Option<Duration> = None;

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
        let chars: Vec<char> = s[1..].chars().collect();
        let mut idx = 0;
        while idx < chars.len() {
            match chars[idx] {
                'o' => oflag = true,
                'p' => pflag = true,
                'r' => rflag = true,
                'v' => verbose = true,
                't' => {
                    let rest: String = chars[idx + 1..].iter().collect();
                    let val = if !rest.is_empty() {
                        rest
                    } else {
                        i += 1;
                        if i >= args.len() {
                            return usage();
                        }
                        args[i].to_string_lossy().into_owned()
                    };
                    match parse_timeout(&val) {
                        Ok(d) => timeout = if d.is_zero() { None } else { Some(d) },
                        Err(msg) => {
                            eprintln!("pwait: {msg}");
                            return ExitCode::from(EX_DATAERR);
                        }
                    }
                    break;
                }
                other => {
                    eprintln!("pwait: illegal option -- {other}");
                    return usage()
                }
            }
            idx += 1;
        }
        i += 1;
    }

    if i >= args.len() {
        return usage();
    }

    let mypid = unsafe { libc::getpid() };
    let mut active = BTreeSet::new();
    let mut ndone = 0usize;

    for arg in &args[i..] {
        let raw = arg.to_string_lossy();
        let s = raw.strip_prefix("/proc/").unwrap_or(&raw);
        let pid: libc::pid_t = match s.parse::<i32>() {
            Ok(p) if p >= 0 => p,
            _ => {
                eprintln!("pwait: {s}: bad process id");
                continue;
            }
        };
        if pid == mypid {
            eprintln!("pwait: {s}: skipping my own pid");
            continue;
        }
        if active.contains(&pid) {
            continue;
        }
        if !pid_alive(pid) {
            eprintln!("pwait: {pid}: No such process");
            ndone += 1;
        } else {
            active.insert(pid);
        }
    }

    if (oflag && ndone > 0) || active.is_empty() {
        return ExitCode::SUCCESS;
    }

    let deadline = timeout.map(|d| Instant::now() + d);

    #[cfg(any(target_os = "freebsd", target_os = "macos"))]
    {
        let kq = unsafe { libc::kqueue() };
        if kq >= 0 {
            // Register SIGINFO so `kill -INFO <pwait>` reports active PIDs to stderr
            unsafe {
                libc::signal(libc::SIGINFO, libc::SIG_IGN);
                let mut sig_ev: libc::kevent = std::mem::zeroed();
                sig_ev.ident = libc::SIGINFO as usize;
                sig_ev.filter = libc::EVFILT_SIGNAL;
                sig_ev.flags = libc::EV_ADD;
                libc::kevent(kq, &sig_ev, 1, std::ptr::null_mut(), 0, std::ptr::null());
            }

            let mut reg_count = 0usize;
            let pids_vec: Vec<libc::pid_t> = active.iter().copied().collect();
            for &pid in &pids_vec {
                let mut ev: libc::kevent = unsafe { std::mem::zeroed() };
                ev.ident = pid as usize;
                ev.filter = libc::EVFILT_PROC;
                ev.flags = libc::EV_ADD;
                #[cfg(target_os = "macos")]
                {
                    ev.fflags = libc::NOTE_EXIT | libc::NOTE_EXITSTATUS;
                }
                #[cfg(target_os = "freebsd")]
                {
                    ev.fflags = libc::NOTE_EXIT;
                }
                #[allow(unused_mut)]
                let mut rc = unsafe {
                    libc::kevent(kq, &ev, 1, std::ptr::null_mut(), 0, std::ptr::null())
                };
                #[cfg(target_os = "macos")]
                if rc == -1 && io::Error::last_os_error().raw_os_error() == Some(libc::EPERM) {
                    ev.fflags = libc::NOTE_EXIT;
                    rc = unsafe {
                        libc::kevent(kq, &ev, 1, std::ptr::null_mut(), 0, std::ptr::null())
                    };
                }
                if rc == -1 {
                    let err = io::Error::last_os_error();
                    if err.raw_os_error() == Some(libc::ESRCH) {
                        active.remove(&pid);
                        ndone += 1;
                    }
                } else {
                    reg_count += 1;
                }
            }

            if (oflag && ndone > 0) || reg_count == 0 {
                unsafe { libc::close(kq) };
                return ExitCode::SUCCESS;
            }

            let zero_ev: libc::kevent = unsafe { std::mem::zeroed() };
            let mut out = vec![zero_ev; (reg_count + 1).max(2)];
            let mut exited_unreaped: Vec<(libc::pid_t, Option<libc::c_int>)> = Vec::new();

            while (!oflag || ndone == 0) && (!active.is_empty() || !exited_unreaped.is_empty()) {
                // If -r is set, check if any exited processes have been reaped yet
                if rflag && !exited_unreaped.is_empty() {
                    let mut still_zombie = Vec::new();
                    for (pid, st_opt) in exited_unreaped.drain(..) {
                        if !pid_alive(pid) {
                            ndone += 1;
                            if verbose {
                                if let Some(status) = st_opt {
                                    if libc::WIFEXITED(status) {
                                        println!("{pid}: exited with status {}.", libc::WEXITSTATUS(status));
                                    } else if libc::WIFSIGNALED(status) {
                                        println!("{pid}: killed by signal {}.", libc::WTERMSIG(status));
                                    } else {
                                        println!("{pid}: terminated.");
                                    }
                                } else {
                                    println!("{pid}: terminated.");
                                }
                            }
                        } else {
                            still_zombie.push((pid, st_opt));
                        }
                    }
                    exited_unreaped = still_zombie;
                    if (oflag && ndone > 0) || (active.is_empty() && exited_unreaped.is_empty()) {
                        break;
                    }
                }

                let poll_wait = if rflag && !exited_unreaped.is_empty() {
                    Some(Duration::from_millis(10))
                } else {
                    deadline.map(|dl| dl.saturating_duration_since(Instant::now()))
                };
                let ts_opt = poll_wait.map(|rem| libc::timespec {
                    tv_sec: rem.as_secs() as libc::time_t,
                    tv_nsec: rem.subsec_nanos() as libc::c_long,
                });
                let ts_ptr = match ts_opt.as_ref() {
                    Some(ts) => ts as *const libc::timespec,
                    None => std::ptr::null(),
                };
                let n = unsafe {
                    libc::kevent(
                        kq,
                        std::ptr::null(),
                        0,
                        out.as_mut_ptr(),
                        out.len() as libc::c_int,
                        ts_ptr,
                    )
                };
                if n == 0 {
                    if let Some(dl) = deadline {
                        if Instant::now() >= dl {
                            if pflag {
                                for &pid in active
                                    .iter()
                                    .chain(exited_unreaped.iter().map(|(p, _)| p))
                                {
                                    println!("{pid}");
                                }
                            }
                            unsafe { libc::close(kq) };
                            return ExitCode::from(EXIT_TIMEOUT);
                        }
                    }
                    continue;
                }
                if n < 0 {
                    let err = io::Error::last_os_error();
                    if err.kind() == io::ErrorKind::Interrupted {
                        continue;
                    }
                    break;
                }
                for ev in &out[..n as usize] {
                    if ev.filter == libc::EVFILT_SIGNAL {
                        let pids: Vec<String> = active
                            .iter()
                            .copied()
                            .chain(exited_unreaped.iter().map(|&(p, _)| p))
                            .map(|p| p.to_string())
                            .collect();
                        eprintln!("{}", pids.join(" "));
                        continue;
                    }
                    let pid = ev.ident as libc::pid_t;
                    active.remove(&pid);
                    #[cfg(target_os = "macos")]
                    let has_status = (ev.fflags & libc::NOTE_EXITSTATUS) != 0;
                    #[cfg(target_os = "freebsd")]
                    let has_status = true;
                    let st_opt = if has_status {
                        Some(ev.data as libc::c_int)
                    } else {
                        None
                    };
                    if rflag {
                        exited_unreaped.push((pid, st_opt));
                    } else {
                        ndone += 1;
                        if verbose {
                            if let Some(status) = st_opt {
                                if libc::WIFEXITED(status) {
                                    println!("{pid}: exited with status {}.", libc::WEXITSTATUS(status));
                                } else if libc::WIFSIGNALED(status) {
                                    println!("{pid}: killed by signal {}.", libc::WTERMSIG(status));
                                } else {
                                    println!("{pid}: terminated.");
                                }
                            } else {
                                println!("{pid}: terminated.");
                            }
                        }
                    }
                }
            }
            unsafe { libc::close(kq) };
            return ExitCode::SUCCESS;
        }
    }

    // Portable polling fallback (Linux, etc.)
    while (!oflag || ndone == 0) && !active.is_empty() {
        let mut finished = Vec::new();
        for &pid in &active {
            if !pid_alive(pid) {
                finished.push(pid);
            }
        }
        for pid in finished {
            active.remove(&pid);
            ndone += 1;
            if verbose {
                println!("{pid}: terminated.");
            }
        }
        if (oflag && ndone > 0) || active.is_empty() {
            return ExitCode::SUCCESS;
        }
        if let Some(dl) = deadline {
            if Instant::now() >= dl {
                return ExitCode::from(EXIT_TIMEOUT);
            }
        }
        thread::sleep(Duration::from_millis(10));
    }

    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_timeouts() {
        assert_eq!(parse_timeout("1.5s").unwrap(), Duration::from_millis(1500));
        assert_eq!(parse_timeout("2m").unwrap(), Duration::from_secs(120));
        assert_eq!(parse_timeout("1h").unwrap(), Duration::from_secs(3600));
        assert!(parse_timeout("bad").is_err());
        assert!(parse_timeout("10x").is_err());
    }
}
