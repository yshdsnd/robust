use std::ffi::{CString, OsString};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, ExitCode};
use std::thread;
use std::time::{Duration, Instant};

use robust_core::CmdResult;

const EX_USAGE: u8 = 64;
const EX_OSERR: u8 = 71;
const EX_CANTCREAT: u8 = 73;
const EX_TEMPFAIL: u8 = 75;

fn usage() -> ExitCode {
    eprintln!("usage: lockf [-knpsTw] [-t seconds] file command [arguments]");
    eprintln!("       lockf [-s] [-t seconds] fd");
    ExitCode::from(EX_USAGE)
}

struct Options {
    keep: bool,
    no_create: bool,
    write_pid: bool,
    silent: bool,
    write_mode: bool,
    timeout: Option<u64>,
    lockname: OsString,
    command: Vec<OsString>,
}

fn parse_args(args: &[OsString]) -> Result<Options, ExitCode> {
    let mut keep = false;
    let mut no_create = false;
    let mut write_pid = false;
    let mut silent = false;
    let mut write_mode = false;
    let mut timeout: Option<u64> = None;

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
                'k' => keep = true,
                'n' => no_create = true,
                's' => silent = true,
                'T' => {}
                'p' => {
                    write_pid = true;
                    write_mode = true;
                }
                'w' => write_mode = true,
                't' => {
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
                    match val.parse::<u64>() {
                        Ok(secs) => timeout = Some(secs),
                        Err(_) => {
                            eprintln!("lockf: invalid timeout \"{val}\"");
                            return Err(ExitCode::from(EX_USAGE));
                        }
                    }
                    break;
                }
                other => {
                    eprintln!("lockf: illegal option -- {other}");
                    return Err(usage())
                }
            }
            idx += 1;
        }
        i += 1;
    }

    if i >= args.len() {
        return Err(usage());
    }

    let lockname = args[i].clone();
    let command = args[i + 1..].to_vec();
    Ok(Options {
        keep,
        no_create,
        write_pid,
        silent,
        write_mode,
        timeout,
        lockname,
        command,
    })
}

fn try_lock_path(path: &CString, flags: libc::c_int) -> Result<Option<libc::c_int>, io::Error> {
    let fd = unsafe { libc::open(path.as_ptr(), flags | libc::O_CLOEXEC, 0o666) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    if unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        Ok(Some(fd))
    } else {
        let err = io::Error::last_os_error();
        unsafe { libc::close(fd) };
        if err.raw_os_error() == Some(libc::EWOULDBLOCK) || err.raw_os_error() == Some(libc::EAGAIN)
        {
            Ok(None)
        } else {
            Err(err)
        }
    }
}

pub fn run(args: &[OsString]) -> CmdResult {
    let opts = match parse_args(args) {
        Ok(o) => o,
        Err(code) => return code,
    };

    if opts.command.is_empty() {
        // FD lock mode
        let s = opts.lockname.to_string_lossy();
        let fd_str = s.strip_prefix("/dev/fd/").unwrap_or(&s);
        let fd: libc::c_int = match fd_str.parse() {
            Ok(v) if v >= 0 => v,
            _ => {
                eprintln!("Expected fd, got '{s}'");
                return usage();
            }
        };
        let deadline = opts.timeout.map(|t| Instant::now() + Duration::from_secs(t));
        loop {
            if unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                return ExitCode::SUCCESS;
            }
            let err = io::Error::last_os_error();
            if err.raw_os_error() != Some(libc::EWOULDBLOCK)
                && err.raw_os_error() != Some(libc::EAGAIN)
            {
                if !opts.silent {
                    eprintln!("lockf: {s}: {err}");
                }
                return ExitCode::from(EX_CANTCREAT);
            }
            if let Some(dl) = deadline {
                if Instant::now() >= dl {
                    if !opts.silent {
                        eprintln!("lockf: {s}: already locked");
                    }
                    return ExitCode::from(EX_TEMPFAIL);
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    let c_path = match CString::new(opts.lockname.as_bytes()) {
        Ok(c) => c,
        Err(_) => {
            eprintln!("lockf: invalid path");
            return ExitCode::from(EX_USAGE);
        }
    };

    let mut flags = if opts.write_mode {
        libc::O_WRONLY
    } else {
        libc::O_RDONLY
    };
    if !opts.no_create {
        flags |= libc::O_CREAT;
    }

    let deadline = opts.timeout.map(|t| Instant::now() + Duration::from_secs(t));
    let lockfd = loop {
        match try_lock_path(&c_path, flags) {
            Ok(Some(fd)) => break fd,
            Ok(None) => {
                if let Some(dl) = deadline {
                    if Instant::now() >= dl {
                        if !opts.silent {
                            eprintln!("lockf: {}: already locked", opts.lockname.to_string_lossy());
                        }
                        return ExitCode::from(EX_TEMPFAIL);
                    }
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(e) => {
                if !opts.silent {
                    eprintln!("lockf: cannot open {}: {e}", opts.lockname.to_string_lossy());
                }
                return ExitCode::from(EX_CANTCREAT);
            }
        }
    };

    let mut child = match Command::new(&opts.command[0]).args(&opts.command[1..]).spawn() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("lockf: {}: {e}", opts.command[0].to_string_lossy());
            if !opts.keep {
                unsafe { libc::unlink(c_path.as_ptr()) };
            }
            unsafe { libc::close(lockfd) };
            return ExitCode::from(EX_OSERR);
        }
    };

    if opts.write_pid {
        let pid_str = format!("{}\n", child.id());
        unsafe {
            libc::ftruncate(lockfd, 0);
            libc::lseek(lockfd, 0, libc::SEEK_SET);
            libc::write(
                lockfd,
                pid_str.as_ptr() as *const libc::c_void,
                pid_str.len(),
            );
        }
    }

    let status = child.wait();
    if !opts.keep {
        unsafe { libc::unlink(c_path.as_ptr()) };
    }
    unsafe { libc::close(lockfd) };

    match status {
        Ok(st) => {
            if let Some(code) = st.code() {
                ExitCode::from(code as u8)
            } else if let Some(sig) = st.signal() {
                ExitCode::from((128 + sig) as u8)
            } else {
                ExitCode::FAILURE
            }
        }
        Err(e) => {
            eprintln!("lockf: wait: {e}");
            ExitCode::from(EX_OSERR)
        }
    }
}
