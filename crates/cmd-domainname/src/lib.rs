use std::ffi::OsString;
use std::io::{self, Write};
use std::process::ExitCode;

use robust_core::{CmdResult, os_str_bytes};

fn parse_args(args: &[OsString]) -> Result<Option<Vec<u8>>, ()> {
    let mut i = 0;
    while i < args.len() {
        let bytes = os_str_bytes(&args[i]);
        if bytes.as_ref() == b"--" {
            i += 1;
            break;
        }
        if bytes.len() > 1 && bytes[0] == b'-' {
            eprintln!("domainname: illegal option -- {}", bytes[1] as char);
            return Err(());
        }
        break;
    }

    match args.len() - i {
        0 => Ok(None),
        1 => Ok(Some(os_str_bytes(&args[i]).into_owned())),
        _ => Err(()),
    }
}

#[cfg(unix)]
fn get_domainname() -> io::Result<Vec<u8>> {
    let mut buf = vec![0u8; 256];
    let ret = unsafe { libc::getdomainname(buf.as_mut_ptr() as *mut libc::c_char, buf.len() as _) };
    if ret != 0 {
        return Err(io::Error::last_os_error());
    }
    let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    buf.truncate(len);
    Ok(buf)
}

#[cfg(unix)]
fn set_domainname(name: &[u8]) -> io::Result<()> {
    let ret = unsafe {
        libc::setdomainname(name.as_ptr() as *const libc::c_char, name.len() as _)
    };
    if ret != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(unix))]
fn get_domainname() -> io::Result<Vec<u8>> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "unsupported OS"))
}

#[cfg(not(unix))]
fn set_domainname(_name: &[u8]) -> io::Result<()> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "unsupported OS"))
}

pub fn run(args: &[OsString]) -> CmdResult {
    let name = match parse_args(args) {
        Ok(n) => n,
        Err(()) => {
            eprintln!("usage: domainname [ypdomain]");
            return ExitCode::FAILURE;
        }
    };

    if let Some(name) = name {
        if let Err(e) = set_domainname(&name) {
            eprintln!("domainname: setdomainname: {e}");
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }

    let raw = match get_domainname() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("domainname: getdomainname: {e}");
            return ExitCode::FAILURE;
        }
    };

    let stdout = io::stdout();
    let mut out = stdout.lock();
    if let Err(e) = out
        .write_all(&raw)
        .and_then(|()| out.write_all(b"\n"))
        .and_then(|()| out.flush())
    {
        eprintln!("domainname: stdout: {e}");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}
