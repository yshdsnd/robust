use std::ffi::{CString, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::ExitCode;

fn usage() -> ExitCode {
    eprintln!("usage: getconf [-v spec] system_var");
    eprintln!("       getconf [-v spec] path_var pathname");
    eprintln!("       getconf -a [pathname]");
    ExitCode::FAILURE
}

const SYSCONF_VARS: &[(&str, libc::c_int)] = &[
    ("ARG_MAX", libc::_SC_ARG_MAX),
    ("CHILD_MAX", libc::_SC_CHILD_MAX),
    ("CLK_TCK", libc::_SC_CLK_TCK),
    ("NGROUPS_MAX", libc::_SC_NGROUPS_MAX),
    ("OPEN_MAX", libc::_SC_OPEN_MAX),
    ("STREAM_MAX", libc::_SC_STREAM_MAX),
    ("TZNAME_MAX", libc::_SC_TZNAME_MAX),
    ("PAGE_SIZE", libc::_SC_PAGESIZE),
    ("PAGESIZE", libc::_SC_PAGESIZE),
    ("LINE_MAX", libc::_SC_LINE_MAX),
    ("LOGIN_NAME_MAX", libc::_SC_LOGIN_NAME_MAX),
    ("HOST_NAME_MAX", libc::_SC_HOST_NAME_MAX),
    ("NPROCESSORS_CONF", libc::_SC_NPROCESSORS_CONF),
    ("_NPROCESSORS_CONF", libc::_SC_NPROCESSORS_CONF),
    ("NPROCESSORS_ONLN", libc::_SC_NPROCESSORS_ONLN),
    ("_NPROCESSORS_ONLN", libc::_SC_NPROCESSORS_ONLN),
    #[cfg(not(target_os = "macos"))]
    ("PHYS_PAGES", libc::_SC_PHYS_PAGES),
    #[cfg(not(target_os = "macos"))]
    ("_PHYS_PAGES", libc::_SC_PHYS_PAGES),
    ("SYMLOOP_MAX", libc::_SC_SYMLOOP_MAX),
    ("TTY_NAME_MAX", libc::_SC_TTY_NAME_MAX),
    ("GETGR_R_SIZE_MAX", libc::_SC_GETGR_R_SIZE_MAX),
    ("GETPW_R_SIZE_MAX", libc::_SC_GETPW_R_SIZE_MAX),
    ("IOV_MAX", libc::_SC_IOV_MAX),
    ("ATEXIT_MAX", libc::_SC_ATEXIT_MAX),
    ("POSIX_VERSION", libc::_SC_VERSION),
    ("_POSIX_VERSION", libc::_SC_VERSION),
    ("POSIX2_VERSION", libc::_SC_2_VERSION),
    ("_POSIX2_VERSION", libc::_SC_2_VERSION),
    ("BC_BASE_MAX", libc::_SC_BC_BASE_MAX),
    ("BC_DIM_MAX", libc::_SC_BC_DIM_MAX),
    ("BC_SCALE_MAX", libc::_SC_BC_SCALE_MAX),
    ("BC_STRING_MAX", libc::_SC_BC_STRING_MAX),
    ("EXPR_NEST_MAX", libc::_SC_EXPR_NEST_MAX),
    ("RE_DUP_MAX", libc::_SC_RE_DUP_MAX),
];

const PATHCONF_VARS: &[(&str, libc::c_int)] = &[
    ("LINK_MAX", libc::_PC_LINK_MAX),
    ("MAX_CANON", libc::_PC_MAX_CANON),
    ("MAX_INPUT", libc::_PC_MAX_INPUT),
    ("NAME_MAX", libc::_PC_NAME_MAX),
    ("PATH_MAX", libc::_PC_PATH_MAX),
    ("PIPE_BUF", libc::_PC_PIPE_BUF),
    ("CHOWN_RESTRICTED", libc::_PC_CHOWN_RESTRICTED),
    ("_POSIX_CHOWN_RESTRICTED", libc::_PC_CHOWN_RESTRICTED),
    ("NO_TRUNC", libc::_PC_NO_TRUNC),
    ("_POSIX_NO_TRUNC", libc::_PC_NO_TRUNC),
    ("FILESIZEBITS", libc::_PC_FILESIZEBITS),
    #[cfg(any(target_os = "freebsd", target_os = "macos"))]
    ("SYMLINK_MAX", libc::_PC_SYMLINK_MAX),
];

fn query_sysconf(key: libc::c_int) -> Option<i64> {
    let val = unsafe { libc::sysconf(key) };
    if val == -1 {
        None
    } else {
        Some(val as i64)
    }
}

fn query_pathconf(path: &Path, key: libc::c_int) -> Result<Option<i64>, std::io::Error> {
    let c = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid path"))?;
    let val = unsafe { libc::pathconf(c.as_ptr(), key) };
    if val == -1 {
        Ok(None)
    } else {
        Ok(Some(val as i64))
    }
}

fn query_confstr_path() -> Option<String> {
    let len = unsafe { libc::confstr(libc::_CS_PATH, std::ptr::null_mut(), 0) };
    if len == 0 {
        return None;
    }
    let mut buf = vec![0u8; len];
    let n = unsafe {
        libc::confstr(
            libc::_CS_PATH,
            buf.as_mut_ptr() as *mut libc::c_char,
            buf.len(),
        )
    };
    if n == 0 {
        return None;
    }
    if buf.last() == Some(&0) {
        buf.pop();
    }
    Some(String::from_utf8_lossy(&buf).into_owned())
}

fn query_const(name: &str) -> Option<i64> {
    match name {
        "LONG_BIT" => Some((std::mem::size_of::<libc::c_long>() * 8) as i64),
        "WORD_BIT" => Some((std::mem::size_of::<libc::c_int>() * 8) as i64),
        "CHAR_BIT" => Some(8),
        _ => None,
    }
}

pub fn run(args: &[OsString]) -> ExitCode {
    let mut show_all = false;
    let mut prog_env: Option<String> = None;
    let mut operands: Vec<&OsString> = Vec::new();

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
                let mut j = 1;
                while j < b.len() {
                    match b[j] {
                        b'a' => show_all = true,
                        b'v' => {
                            let val = if j + 1 < b.len() {
                                String::from_utf8_lossy(&b[j + 1..]).into_owned()
                            } else if i + 1 < args.len() {
                                i += 1;
                                args[i].to_string_lossy().into_owned()
                            } else {
                                return usage();
                            };
                            prog_env = Some(val);
                            break;
                        }
                        other => {
                            eprintln!("getconf: illegal option -- {}", other as char);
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
        operands.push(&args[i]);
        i += 1;
    }

    if let Some(ref spec) = prog_env {
        let is_64 = std::mem::size_of::<usize>() == 8;
        let supported = if is_64 {
            matches!(
                spec.as_str(),
                "POSIX_V6_LP64_OFF64"
                    | "POSIX_V7_LP64_OFF64"
                    | "XBS5_LP64_OFF64"
                    | "POSIX_V6_LPBIG_OFFBIG"
                    | "POSIX_V7_LPBIG_OFFBIG"
                    | "XBS5_LPBIG_OFFBIG"
            )
        } else {
            matches!(
                spec.as_str(),
                "POSIX_V6_ILP32_OFF32"
                    | "POSIX_V7_ILP32_OFF32"
                    | "XBS5_ILP32_OFF32"
                    | "POSIX_V6_ILP32_OFFBIG"
                    | "POSIX_V7_ILP32_OFFBIG"
                    | "XBS5_ILP32_OFFBIG"
            )
        };
        if !supported {
            eprintln!("getconf: programming environment {spec} is not supported");
            return ExitCode::from(69);
        }
    }

    if show_all {
        if let Some(p) = query_confstr_path() {
            println!("PATH: {p}");
        }
        println!("LONG_BIT: {}", std::mem::size_of::<libc::c_long>() * 8);
        println!("WORD_BIT: {}", std::mem::size_of::<libc::c_int>() * 8);
        for &(name, key) in SYSCONF_VARS {
            if name.starts_with('_') {
                continue;
            }
            match query_sysconf(key) {
                Some(v) => println!("{name}: {v}"),
                None => println!("{name}: undefined"),
            }
        }
        if let Some(path_arg) = operands.first() {
            let p = Path::new(path_arg);
            for &(name, key) in PATHCONF_VARS {
                if name.starts_with('_') {
                    continue;
                }
                match query_pathconf(p, key) {
                    Ok(Some(v)) => println!("{name}: {v}"),
                    Ok(None) => println!("{name}: undefined"),
                    Err(e) => {
                        eprintln!("getconf: {}: {e}", p.display());
                        return ExitCode::FAILURE;
                    }
                }
            }
        }
        return ExitCode::SUCCESS;
    }

    if operands.is_empty() || operands.len() > 2 {
        return usage();
    }

    let var_name = operands[0].to_string_lossy();

    if operands.len() == 2 {
        let p = Path::new(operands[1]);
        if let Some(&(_, key)) = PATHCONF_VARS.iter().find(|&&(n, _)| n == var_name.as_ref()) {
            match query_pathconf(p, key) {
                Ok(Some(v)) => {
                    println!("{v}");
                    return ExitCode::SUCCESS;
                }
                Ok(None) => {
                    println!("undefined");
                    return ExitCode::SUCCESS;
                }
                Err(e) => {
                    eprintln!("getconf: {}: {e}", p.display());
                    return ExitCode::FAILURE;
                }
            }
        }
        eprintln!("getconf: no such configuration parameter `{var_name}'");
        return ExitCode::FAILURE;
    }

    if var_name == "PATH" {
        match query_confstr_path() {
            Some(p) => {
                println!("{p}");
                return ExitCode::SUCCESS;
            }
            None => {
                println!("undefined");
                return ExitCode::SUCCESS;
            }
        }
    }

    if let Some(v) = query_const(&var_name) {
        println!("{v}");
        return ExitCode::SUCCESS;
    }

    if let Some(&(_, key)) = SYSCONF_VARS.iter().find(|&&(n, _)| n == var_name.as_ref()) {
        match query_sysconf(key) {
            Some(v) => println!("{v}"),
            None => println!("undefined"),
        }
        return ExitCode::SUCCESS;
    }

    eprintln!("getconf: no such configuration parameter `{var_name}'");
    ExitCode::FAILURE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pagesize_positive() {
        assert!(query_sysconf(libc::_SC_PAGESIZE).unwrap() >= 4096);
    }
}
