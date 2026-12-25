use std::env;
use std::ffi::{CString, OsString};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, ExitCode};

use robust_core::CmdResult;

const FILENAME: &str = "nohup.out";
const EXIT_NOEXEC: u8 = 126;
const EXIT_NOTFOUND: u8 = 127;
const EXIT_MISC: u8 = 127;

fn usage() -> ExitCode {
    eprintln!("usage: nohup [--] utility [arguments]");
    ExitCode::from(EXIT_MISC)
}

fn open_nohup_out() -> Result<(), ExitCode> {
    let flags = libc::O_RDWR | libc::O_CREAT | libc::O_APPEND;
    let mode = (libc::S_IRUSR | libc::S_IWUSR) as libc::c_uint;

    let local = CString::new(FILENAME).unwrap();
    let mut fd = unsafe { libc::open(local.as_ptr(), flags, mode) };
    let mut chosen = FILENAME.to_string();

    if fd == -1 {
        if let Some(home) = env::var_os("HOME") {
            if !home.is_empty() {
                let mut p = PathBuf::from(home);
                p.push(FILENAME);
                if let Ok(c) = CString::new(p.as_os_str().as_bytes()) {
                    fd = unsafe { libc::open(c.as_ptr(), flags, mode) };
                    if fd != -1 {
                        chosen = p.display().to_string();
                    }
                }
            }
        }
    }

    if fd == -1 {
        eprintln!("nohup: can't open a nohup.out file");
        return Err(ExitCode::from(EXIT_MISC));
    }

    if unsafe { libc::dup2(fd, libc::STDOUT_FILENO) } == -1 {
        let err = io::Error::last_os_error();
        unsafe { libc::close(fd) };
        eprintln!("nohup: {err}");
        return Err(ExitCode::from(EXIT_MISC));
    }
    if fd != libc::STDOUT_FILENO {
        unsafe { libc::close(fd) };
    }
    eprintln!("appending output to {chosen}");
    Ok(())
}

pub fn run(args: &[OsString]) -> CmdResult {
    let mut i = 0;
    if let Some(first) = args.first() {
        let s = first.to_string_lossy();
        if s == "--" {
            i = 1;
        } else if s.starts_with('-') && s != "-" {
            eprintln!("nohup: illegal option -- {}", s.chars().nth(1).unwrap_or('?'));
            return usage();
        }
    }

    if i >= args.len() {
        return usage();
    }

    if unsafe { libc::isatty(libc::STDOUT_FILENO) } != 0 {
        if let Err(code) = open_nohup_out() {
            return code;
        }
    }

    if unsafe { libc::isatty(libc::STDERR_FILENO) } != 0
        && unsafe { libc::dup2(libc::STDOUT_FILENO, libc::STDERR_FILENO) } == -1
    {
        let err = io::Error::last_os_error();
        eprintln!("nohup: {}: {err}", args[i].to_string_lossy());
        return ExitCode::from(EXIT_MISC);
    }

    unsafe {
        libc::signal(libc::SIGHUP, libc::SIG_IGN);
    }

    let err = Command::new(&args[i]).args(&args[i + 1..]).exec();
    let code = if err.kind() == io::ErrorKind::NotFound {
        EXIT_NOTFOUND
    } else {
        EXIT_NOEXEC
    };
    eprintln!("nohup: {}: {err}", args[i].to_string_lossy());
    ExitCode::from(code)
}
