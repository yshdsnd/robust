use std::ffi::OsString;
use std::io::{self, Write};
use std::process::ExitCode;

use robust_core::CmdResult;

#[cfg(unix)]
fn get_login_name() -> Option<Vec<u8>> {
    let ptr = unsafe { libc::getlogin() };
    if ptr.is_null() {
        return None;
    }
    let cstr = unsafe { std::ffi::CStr::from_ptr(ptr) };
    Some(cstr.to_bytes().to_vec())
}

#[cfg(not(unix))]
fn get_login_name() -> Option<Vec<u8>> {
    std::env::var_os("USER").map(|s| robust_core::os_str_bytes(&s).into_owned())
}

pub fn run(args: &[OsString]) -> CmdResult {
    if let Err(e) = robust_core::enter_sandbox() {
        eprintln!("logname: capsicum: {e}");
        return ExitCode::FAILURE;
    }

    if let Some(first) = args.first() {
        let s = first.to_string_lossy();
        if s.starts_with('-') && s.len() > 1 && s != "--" {
            eprintln!("logname: illegal option -- {}", s.chars().nth(1).unwrap_or('?'));
        }
        eprintln!("usage: logname");
        return ExitCode::FAILURE;
    }

    let Some(name) = get_login_name() else {
        eprintln!("logname: {}", io::Error::last_os_error());
        return ExitCode::FAILURE;
    };

    let stdout = io::stdout();
    let mut out = stdout.lock();
    if let Err(e) = out
        .write_all(&name)
        .and_then(|()| out.write_all(b"\n"))
        .and_then(|()| out.flush())
    {
        eprintln!("logname: stdout: {e}");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}
