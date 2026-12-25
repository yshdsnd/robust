use std::ffi::{CStr, CString, OsString};
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::io::RawFd;
use std::path::PathBuf;
use std::process::ExitCode;

fn usage() -> ExitCode {
    eprintln!("usage: script [-adfkqr] [-t time] [file [command ...]]");
    ExitCode::FAILURE
}

fn open_pty_pair() -> io::Result<(RawFd, RawFd)> {
    let master = unsafe { libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY) };
    if master < 0 {
        return Err(io::Error::last_os_error());
    }
    if unsafe { libc::grantpt(master) } != 0 || unsafe { libc::unlockpt(master) } != 0 {
        let err = io::Error::last_os_error();
        unsafe { libc::close(master) };
        return Err(err);
    }
    let name_ptr = unsafe { libc::ptsname(master) };
    if name_ptr.is_null() {
        let err = io::Error::last_os_error();
        unsafe { libc::close(master) };
        return Err(err);
    }
    let slave = unsafe { libc::open(name_ptr, libc::O_RDWR) };
    if slave < 0 {
        let err = io::Error::last_os_error();
        unsafe { libc::close(master) };
        return Err(err);
    }
    Ok((master, slave))
}

struct TermRestorer {
    orig: Option<libc::termios>,
}

impl Drop for TermRestorer {
    fn drop(&mut self) {
        if let Some(ref t) = self.orig {
            unsafe {
                libc::tcsetattr(libc::STDIN_FILENO, libc::TCSAFLUSH, t);
            }
        }
    }
}

pub fn run(args: &[OsString]) -> ExitCode {
    let mut append = false;    // -a
    let mut flush_each = false; // -f
    let mut log_keys = false;  // -k
    let mut quiet = false;     // -q
    let mut positional: Vec<OsString> = Vec::new();

    let mut i = 0;
    let mut parsing = true;
    while i < args.len() {
        if parsing {
            let b = args[i].as_bytes();
            if b == b"--" {
                parsing = false;
                i += 1;
                continue;
            }
            if b.len() > 1 && b[0] == b'-' {
                let mut j = 1;
                while j < b.len() {
                    match b[j] {
                        b'a' => append = true,
                        b'f' => flush_each = true,
                        b'k' => log_keys = true,
                        b'q' => quiet = true,
                        b'd' | b'r' => {}
                        b't' => {
                            if j + 1 >= b.len() {
                                if i + 1 < args.len() {
                                    i += 1;
                                } else {
                                    return usage();
                                }
                            }
                            break;
                        }
                        other => {
                            eprintln!("script: illegal option -- {}", other as char);
                            return usage()
                        }
                    }
                    j += 1;
                }
                i += 1;
                continue;
            }
            parsing = false;
        }
        positional.push(args[i].clone());
        i += 1;
    }

    let log_path = positional
        .first()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("typescript"));
    let cmd_args: Vec<OsString> = if positional.len() > 1 {
        positional[1..].to_vec()
    } else {
        Vec::new()
    };

    let mut log_file = match OpenOptions::new()
        .write(true)
        .create(true)
        .append(append)
        .truncate(!append)
        .open(&log_path)
    {
        Ok(f) => f,
        Err(e) => {
            eprintln!("script: {}: {e}", log_path.display());
            return ExitCode::FAILURE;
        }
    };

    let (master, slave) = match open_pty_pair() {
        Ok(pair) => pair,
        Err(e) => {
            eprintln!("script: openpty: {e}");
            return ExitCode::FAILURE;
        }
    };

    // Copy terminal size and attributes if stdin is a TTY
    let stdin_is_tty = unsafe { libc::isatty(libc::STDIN_FILENO) != 0 };
    let mut orig_termios: libc::termios = unsafe { std::mem::zeroed() };
    let _restorer = if stdin_is_tty && unsafe { libc::tcgetattr(libc::STDIN_FILENO, &mut orig_termios) } == 0 {
        let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
        if unsafe { libc::ioctl(libc::STDIN_FILENO, libc::TIOCGWINSZ as _, &mut ws) } == 0 {
            unsafe { libc::ioctl(slave, libc::TIOCSWINSZ as _, &ws) };
        }
        unsafe { libc::tcsetattr(slave, libc::TCSANOW, &orig_termios) };
        let mut raw = orig_termios;
        unsafe { libc::cfmakeraw(&mut raw) };
        unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSAFLUSH, &raw) };
        TermRestorer {
            orig: Some(orig_termios),
        }
    } else {
        TermRestorer { orig: None }
    };

    if !quiet {
        let msg = format!("Script started, output file is {}\n", log_path.display());
        let _ = io::stdout().write_all(msg.as_bytes());
        let _ = log_file.write_all(msg.as_bytes());
    }

    let pid = unsafe { libc::fork() };
    if pid < 0 {
        eprintln!("script: fork: {}", io::Error::last_os_error());
        unsafe {
            libc::close(master);
            libc::close(slave);
        }
        return ExitCode::FAILURE;
    }

    if pid == 0 {
        // Child process
        unsafe {
            libc::close(master);
            libc::setsid();
            libc::ioctl(slave, libc::TIOCSCTTY as _, 0);
            libc::dup2(slave, libc::STDIN_FILENO);
            libc::dup2(slave, libc::STDOUT_FILENO);
            libc::dup2(slave, libc::STDERR_FILENO);
            if slave > 2 {
                libc::close(slave);
            }
        }

        let exec_vec: Vec<CString> = if cmd_args.is_empty() {
            let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_string());
            vec![
                CString::new(shell).unwrap_or_else(|_| CString::new("/bin/sh").unwrap()),
                CString::new("-i").unwrap(),
            ]
        } else {
            cmd_args
                .iter()
                .filter_map(|a| CString::new(a.as_bytes()).ok())
                .collect()
        };

        let mut ptrs: Vec<*const libc::c_char> = exec_vec.iter().map(|s| s.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        unsafe {
            libc::execvp(ptrs[0], ptrs.as_ptr());
            libc::_exit(127);
        }
    }

    // Parent process: close slave and relay I/O
    unsafe { libc::close(slave) };

    let mut buf = [0u8; 4096];
    let mut stdin_open = stdin_is_tty;
    loop {
        let mut fds = [
            libc::pollfd {
                fd: master,
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: if stdin_open { libc::STDIN_FILENO } else { -1 },
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let rc = unsafe { libc::poll(fds.as_mut_ptr(), 2, 100) };
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }
        if (fds[0].revents & libc::POLLIN) != 0 {
            let n = unsafe { libc::read(master, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
            if n <= 0 {
                break;
            }
            let slice = &buf[..n as usize];
            let _ = io::stdout().write_all(slice);
            let _ = io::stdout().flush();
            let _ = log_file.write_all(slice);
            if flush_each {
                let _ = log_file.flush();
            }
        }
        if (fds[0].revents & (libc::POLLHUP | libc::POLLERR)) != 0 && (fds[0].revents & libc::POLLIN) == 0 {
            break;
        }
        if stdin_open && (fds[1].revents & libc::POLLIN) != 0 {
            let n = unsafe { libc::read(libc::STDIN_FILENO, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
            if n <= 0 {
                stdin_open = false;
            } else {
                let slice = &buf[..n as usize];
                unsafe {
                    libc::write(master, slice.as_ptr() as *const libc::c_void, slice.len());
                }
                if log_keys {
                    let _ = log_file.write_all(slice);
                }
            }
        }
    }

    unsafe { libc::close(master) };

    let mut status: libc::c_int = 0;
    unsafe { libc::waitpid(pid, &mut status, 0) };

    drop(_restorer);

    if !quiet {
        let msg = format!("\nScript done, output file is {}\n", log_path.display());
        let _ = io::stdout().write_all(msg.as_bytes());
        let _ = log_file.write_all(msg.as_bytes());
    }
    let _ = log_file.flush();
    let _ = CStr::from_bytes_with_nul;

    if libc::WIFEXITED(status) {
        ExitCode::from(libc::WEXITSTATUS(status) as u8)
    } else {
        ExitCode::FAILURE
    }
}
