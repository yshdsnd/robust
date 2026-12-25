use std::ffi::OsString;
use std::io::{self, Write};
use std::process::ExitCode;

use robust_core::{CmdResult, json_quote, os_str_bytes};

#[derive(Debug, Default, PartialEq, Eq)]
struct Options {
    sflag: bool,
    dflag: bool,
    json: bool,
    help: bool,
    name: Option<Vec<u8>>,
}

fn print_help() {
    println!("usage: hostname [-f] [-s | -d] [name-of-host]");
    println!();
    println!("ROBUST extensions:");
    println!("  --json    Output hostname in structured JSON format");
    println!("  --help    Display this help message");
}

fn parse_args(args: &[OsString]) -> Result<Options, ()> {
    let mut opts = Options::default();
    let mut i = 0;

    while i < args.len() {
        let bytes = os_str_bytes(&args[i]);
        if bytes.as_ref() == b"--" {
            i += 1;
            break;
        }
        if bytes.starts_with(b"--") {
            match bytes.as_ref() {
                b"--help" => {
                    opts.help = true;
                    return Ok(opts);
                }
                b"--json" => opts.json = true,
                _ => return Err(()),
            }
            i += 1;
            continue;
        }
        if bytes.len() > 1 && bytes[0] == b'-' {
            for &ch in &bytes[1..] {
                match ch {
                    b'f' => {} // BSD always prints FQDN by default; accept & ignore -f
                    b's' => opts.sflag = true,
                    b'd' => opts.dflag = true,
                    other => {
                        eprintln!("hostname: illegal option -- {}", other as char);
                        return Err(())
                    }
                }
            }
            i += 1;
        } else {
            break;
        }
    }

    let remaining = args.len() - i;
    if remaining > 1 || (opts.sflag && opts.dflag) {
        return Err(());
    }
    if remaining == 1 {
        opts.name = Some(os_str_bytes(&args[i]).into_owned());
    }

    Ok(opts)
}

pub fn format_hostname<'a>(name: &'a [u8], sflag: bool, dflag: bool) -> &'a [u8] {
    if sflag {
        match name.iter().position(|&b| b == b'.') {
            Some(pos) => &name[..pos],
            None => name,
        }
    } else if dflag {
        match name.iter().position(|&b| b == b'.') {
            Some(pos) => &name[pos + 1..],
            None => name,
        }
    } else {
        name
    }
}

#[cfg(unix)]
fn get_hostname() -> io::Result<Vec<u8>> {
    let mut buf = vec![0u8; 256];
    let ret = unsafe { libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len()) };
    if ret != 0 {
        return Err(io::Error::last_os_error());
    }
    let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    buf.truncate(len);
    Ok(buf)
}

#[cfg(unix)]
fn set_hostname(name: &[u8]) -> io::Result<()> {
    let ret = unsafe {
        libc::sethostname(name.as_ptr() as *const libc::c_char, name.len() as _)
    };
    if ret != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(unix))]
fn get_hostname() -> io::Result<Vec<u8>> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "unsupported OS"))
}

#[cfg(not(unix))]
fn set_hostname(_name: &[u8]) -> io::Result<()> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "unsupported OS"))
}

pub fn run(args: &[OsString]) -> CmdResult {
    let opts = match parse_args(args) {
        Ok(o) => o,
        Err(()) => {
            eprintln!("usage: hostname [-f] [-s | -d] [name-of-host]");
            return ExitCode::FAILURE;
        }
    };

    if opts.help {
        print_help();
        return ExitCode::SUCCESS;
    }

    if let Some(name) = opts.name {
        if let Err(e) = set_hostname(&name) {
            eprintln!("hostname: sethostname: {e}");
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }

    let raw = match get_hostname() {
        Ok(h) => h,
        Err(e) => {
            eprintln!("hostname: gethostname: {e}");
            return ExitCode::FAILURE;
        }
    };

    let display = format_hostname(&raw, opts.sflag, opts.dflag);
    let stdout = io::stdout();
    let mut out = stdout.lock();
    let res = if opts.json {
        writeln!(
            out,
            "{{\"hostname\":{}}}",
            json_quote(&String::from_utf8_lossy(display))
        )
        .and_then(|()| out.flush())
    } else {
        out.write_all(display)
            .and_then(|()| out.write_all(b"\n"))
            .and_then(|()| out.flush())
    };
    if let Err(e) = res {
        eprintln!("hostname: stdout: {e}");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_variants() {
        assert_eq!(format_hostname(b"host.example.org", false, false), b"host.example.org");
        assert_eq!(format_hostname(b"host.example.org", true, false), b"host");
        assert_eq!(format_hostname(b"host.example.org", false, true), b"example.org");
        assert_eq!(format_hostname(b"localhost", true, false), b"localhost");
        assert_eq!(format_hostname(b"localhost", false, true), b"localhost");
    }

    #[test]
    fn mutually_exclusive_s_and_d() {
        assert!(parse_args(&[OsString::from("-s"), OsString::from("-d")]).is_err());
        assert!(parse_args(&[OsString::from("-f")]).is_ok());
    }
}
