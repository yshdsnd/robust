use std::env;
use std::ffi::{CStr, OsString};
use std::process::ExitCode;

use robust_core::{CmdResult, json_quote};

#[derive(Default)]
struct Options {
    sflag: bool,
    nflag: bool,
    rflag: bool,
    vflag: bool,
    mflag: bool,
    pflag: bool,
    iflag: bool,
    kflag: bool,
    uflag: bool,
    bflag: bool,
    json: bool,
    help: bool,
}

fn print_help() {
    println!("usage: uname [-abiKmnoprsUv]");
    println!();
    println!("ROBUST extensions:");
    println!("  --json    Output system information in structured JSON format");
    println!("  --help    Display this help message");
}

fn cstr_from_buf(buf: &[libc::c_char]) -> String {
    unsafe { CStr::from_ptr(buf.as_ptr()) }
        .to_string_lossy()
        .into_owned()
}

#[cfg(target_os = "freebsd")]
fn sysctl_string(name: &str) -> Option<String> {
    let c_name = std::ffi::CString::new(name).ok()?;
    let mut len: libc::size_t = 0;
    if unsafe {
        libc::sysctlbyname(
            c_name.as_ptr(),
            std::ptr::null_mut(),
            &mut len,
            std::ptr::null(),
            0,
        )
    } != 0
        || len == 0
    {
        return None;
    }
    let mut buf = vec![0u8; len];
    if unsafe {
        libc::sysctlbyname(
            c_name.as_ptr(),
            buf.as_mut_ptr() as *mut libc::c_void,
            &mut len,
            std::ptr::null(),
            0,
        )
    } != 0
    {
        return None;
    }
    while buf.last() == Some(&0) {
        buf.pop();
    }
    Some(String::from_utf8_lossy(&buf).into_owned())
}

#[cfg(target_os = "freebsd")]
fn sysctl_int(name: &str) -> Option<i32> {
    let c_name = std::ffi::CString::new(name).ok()?;
    let mut val: libc::c_int = 0;
    let mut len: libc::size_t = std::mem::size_of::<libc::c_int>();
    if unsafe {
        libc::sysctlbyname(
            c_name.as_ptr(),
            &mut val as *mut libc::c_int as *mut libc::c_void,
            &mut len,
            std::ptr::null(),
            0,
        )
    } == 0
    {
        Some(val)
    } else {
        None
    }
}

pub fn run(args: &[OsString]) -> CmdResult {
    let mut opts = Options::default();
    let mut i = 0;
    while i < args.len() {
        let s = args[i].to_string_lossy();
        if s == "--" {
            i += 1;
            break;
        }
        if !s.starts_with('-') || s == "-" {
            eprintln!("usage: uname [-abiKmnoprsUv]");
            return ExitCode::FAILURE;
        }
        if s == "--help" {
            opts.help = true;
            break;
        }
        if s == "--json" {
            opts.json = true;
            i += 1;
            continue;
        }
        for ch in s[1..].chars() {
            match ch {
                'a' => {
                    opts.sflag = true;
                    opts.nflag = true;
                    opts.rflag = true;
                    opts.vflag = true;
                    opts.mflag = true;
                }
                'b' => opts.bflag = true,
                'i' => opts.iflag = true,
                'K' => opts.kflag = true,
                'm' => opts.mflag = true,
                'n' => opts.nflag = true,
                'o' | 's' => opts.sflag = true,
                'p' => opts.pflag = true,
                'r' => opts.rflag = true,
                'U' => opts.uflag = true,
                'v' => opts.vflag = true,
                other => {
                    eprintln!("uname: illegal option -- {other}");
                    eprintln!("usage: uname [-abiKmnoprsUv]");
                    return ExitCode::FAILURE;
                }
            }
        }
        i += 1;
    }

    if opts.help {
        print_help();
        return ExitCode::SUCCESS;
    }

    if i < args.len() {
        eprintln!("usage: uname [-abiKmnoprsUv]");
        return ExitCode::FAILURE;
    }

    let any = opts.sflag
        || opts.nflag
        || opts.rflag
        || opts.vflag
        || opts.mflag
        || opts.pflag
        || opts.iflag
        || opts.kflag
        || opts.uflag
        || opts.bflag;
    if !any {
        if opts.json {
            opts.sflag = true;
            opts.nflag = true;
            opts.rflag = true;
            opts.vflag = true;
            opts.mflag = true;
        } else {
            opts.sflag = true;
        }
    }

    let mut uts: libc::utsname = unsafe { std::mem::zeroed() };
    if unsafe { libc::uname(&mut uts) } != 0 {
        eprintln!("uname: {}", std::io::Error::last_os_error());
        return ExitCode::FAILURE;
    }

    let sysname = env::var("UNAME_s").unwrap_or_else(|_| cstr_from_buf(&uts.sysname));
    let nodename = env::var("UNAME_n").unwrap_or_else(|_| cstr_from_buf(&uts.nodename));
    let release = env::var("UNAME_r").unwrap_or_else(|_| cstr_from_buf(&uts.release));
    let version = env::var("UNAME_v").unwrap_or_else(|_| cstr_from_buf(&uts.version));
    let machine = env::var("UNAME_m").unwrap_or_else(|_| cstr_from_buf(&uts.machine));

    #[cfg(target_os = "freebsd")]
    let arch = env::var("UNAME_p")
        .ok()
        .or_else(|| sysctl_string("hw.machine_arch"))
        .unwrap_or_else(|| machine.clone());
    #[cfg(not(target_os = "freebsd"))]
    let arch = env::var("UNAME_p").unwrap_or_else(|_| machine.clone());

    #[cfg(target_os = "freebsd")]
    let ident = env::var("UNAME_i")
        .ok()
        .or_else(|| sysctl_string("kern.ident"))
        .unwrap_or_default();
    #[cfg(not(target_os = "freebsd"))]
    let ident = env::var("UNAME_i").unwrap_or_default();

    #[cfg(target_os = "freebsd")]
    let kernvers = env::var("UNAME_K")
        .ok()
        .or_else(|| sysctl_int("kern.osreldate").map(|v| v.to_string()))
        .unwrap_or_default();
    #[cfg(not(target_os = "freebsd"))]
    let kernvers = env::var("UNAME_K").unwrap_or_default();

    let uservers = env::var("UNAME_U").unwrap_or_else(|_| kernvers.clone());

    #[cfg(target_os = "freebsd")]
    let buildid = env::var("UNAME_b")
        .ok()
        .or_else(|| sysctl_string("kern.build_id"))
        .unwrap_or_default();
    #[cfg(not(target_os = "freebsd"))]
    let buildid = env::var("UNAME_b").unwrap_or_default();

    if opts.json {
        let mut fields: Vec<(&str, &str)> = Vec::new();
        if opts.sflag {
            fields.push(("sysname", &sysname));
        }
        if opts.nflag {
            fields.push(("nodename", &nodename));
        }
        if opts.rflag {
            fields.push(("release", &release));
        }
        if opts.vflag {
            fields.push(("version", &version));
        }
        if opts.mflag {
            fields.push(("machine", &machine));
        }
        if opts.pflag {
            fields.push(("processor", &arch));
        }
        if opts.iflag {
            fields.push(("ident", &ident));
        }
        if opts.kflag {
            fields.push(("kernvers", &kernvers));
        }
        if opts.uflag {
            fields.push(("uservers", &uservers));
        }
        if opts.bflag {
            fields.push(("buildid", &buildid));
        }
        print!("{{");
        for (idx, (k, v)) in fields.iter().enumerate() {
            if idx > 0 {
                print!(",");
            }
            print!("\"{k}\":{}", json_quote(v));
        }
        println!("}}");
        return ExitCode::SUCCESS;
    }

    let mut parts: Vec<&str> = Vec::new();
    if opts.sflag {
        parts.push(&sysname);
    }
    if opts.nflag {
        parts.push(&nodename);
    }
    if opts.rflag {
        parts.push(&release);
    }
    if opts.vflag {
        parts.push(&version);
    }
    if opts.mflag {
        parts.push(&machine);
    }
    if opts.pflag {
        parts.push(&arch);
    }
    if opts.iflag {
        parts.push(&ident);
    }
    if opts.kflag {
        parts.push(&kernvers);
    }
    if opts.uflag {
        parts.push(&uservers);
    }
    if opts.bflag {
        parts.push(&buildid);
    }

    println!("{}", parts.join(" "));
    ExitCode::SUCCESS
}
