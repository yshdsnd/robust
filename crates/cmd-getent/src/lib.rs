use std::ffi::{CStr, CString, OsString};
use std::fs;
use std::net::IpAddr;
use std::process::ExitCode;

fn usage() -> ExitCode {
    eprintln!("usage: getent database [key ...]");
    ExitCode::FAILURE
}

fn cstr(ptr: *const libc::c_char) -> String {
    if ptr.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned()
    }
}

fn print_passwd_entry(pw: &libc::passwd) {
    println!(
        "{}:{}:{}:{}:{}:{}:{}",
        cstr(pw.pw_name),
        cstr(pw.pw_passwd),
        pw.pw_uid,
        pw.pw_gid,
        cstr(pw.pw_gecos),
        cstr(pw.pw_dir),
        cstr(pw.pw_shell),
    );
}

fn db_passwd(keys: &[String]) -> u8 {
    if keys.is_empty() {
        unsafe {
            libc::setpwent();
            loop {
                let pw = libc::getpwent();
                if pw.is_null() {
                    break;
                }
                print_passwd_entry(&*pw);
            }
            libc::endpwent();
        }
        return 0;
    }
    let mut rc = 0u8;
    for k in keys {
        let pw = if let Ok(uid) = k.parse::<u32>() {
            unsafe { libc::getpwuid(uid as libc::uid_t) }
        } else if let Ok(c) = CString::new(k.as_str()) {
            unsafe { libc::getpwnam(c.as_ptr()) }
        } else {
            std::ptr::null_mut()
        };
        if pw.is_null() {
            rc = 2;
        } else {
            print_passwd_entry(unsafe { &*pw });
        }
    }
    rc
}

fn print_group_entry(gr: &libc::group) {
    let mut members = Vec::new();
    if !gr.gr_mem.is_null() {
        let mut p = gr.gr_mem;
        unsafe {
            while !(*p).is_null() {
                members.push(cstr(*p));
                p = p.add(1);
            }
        }
    }
    println!(
        "{}:{}:{}:{}",
        cstr(gr.gr_name),
        cstr(gr.gr_passwd),
        gr.gr_gid,
        members.join(",")
    );
}

fn db_group(keys: &[String]) -> u8 {
    if keys.is_empty() {
        unsafe {
            libc::setgrent();
            loop {
                let gr = libc::getgrent();
                if gr.is_null() {
                    break;
                }
                print_group_entry(&*gr);
            }
            libc::endgrent();
        }
        return 0;
    }
    let mut rc = 0u8;
    for k in keys {
        let gr = if let Ok(gid) = k.parse::<u32>() {
            unsafe { libc::getgrgid(gid as libc::gid_t) }
        } else if let Ok(c) = CString::new(k.as_str()) {
            unsafe { libc::getgrnam(c.as_ptr()) }
        } else {
            std::ptr::null_mut()
        };
        if gr.is_null() {
            rc = 2;
        } else {
            print_group_entry(unsafe { &*gr });
        }
    }
    rc
}

fn db_hosts(keys: &[String]) -> u8 {
    if keys.is_empty() {
        if let Ok(text) = fs::read_to_string("/etc/hosts") {
            for line in text.lines() {
                let trimmed = line.split('#').next().unwrap_or("").trim();
                if !trimmed.is_empty() {
                    println!("{trimmed}");
                }
            }
            return 0;
        }
        return 2;
    }

    let mut rc = 0u8;
    for k in keys {
        // First check /etc/hosts directly (works offline / in minimal Jails)
        let mut found = false;
        if let Ok(text) = fs::read_to_string("/etc/hosts") {
            for line in text.lines() {
                let trimmed = line.split('#').next().unwrap_or("").trim();
                let parts: Vec<&str> = trimmed.split_whitespace().collect();
                if parts.len() >= 2 && (parts[0] == k || parts[1..].iter().any(|&h| h.eq_ignore_ascii_case(k))) {
                    println!("{:<16}{}", parts[0], parts[1..].join(" "));
                    found = true;
                    break;
                }
            }
        }
        if found {
            continue;
        }

        // Fallback to getaddrinfo
        if k.parse::<IpAddr>().is_ok() {
            rc = 2;
            continue;
        }
        let Ok(c_host) = CString::new(k.as_str()) else {
            rc = 2;
            continue;
        };
        let mut res: *mut libc::addrinfo = std::ptr::null_mut();
        let err = unsafe { libc::getaddrinfo(c_host.as_ptr(), std::ptr::null(), std::ptr::null(), &mut res) };
        if err != 0 || res.is_null() {
            rc = 2;
            continue;
        }
        let mut cur = res;
        let mut printed = false;
        while !cur.is_null() {
            let ai = unsafe { &*cur };
            let mut hostbuf = [0u8; 128];
            let gni = unsafe {
                libc::getnameinfo(
                    ai.ai_addr,
                    ai.ai_addrlen,
                    hostbuf.as_mut_ptr() as *mut libc::c_char,
                    hostbuf.len() as _,
                    std::ptr::null_mut(),
                    0,
                    libc::NI_NUMERICHOST,
                )
            };
            if gni == 0 {
                let ip = cstr(hostbuf.as_ptr() as *const libc::c_char);
                println!("{ip:<16}{k}");
                printed = true;
                break;
            }
            cur = ai.ai_next;
        }
        unsafe { libc::freeaddrinfo(res) };
        if !printed {
            rc = 2;
        }
    }
    rc
}

fn db_file_table(path: &str, keys: &[String], col_match: fn(&[&str], &str) -> bool) -> u8 {
    let Ok(text) = fs::read_to_string(path) else {
        return 2;
    };
    let mut rows: Vec<Vec<&str>> = Vec::new();
    for line in text.lines() {
        let trimmed = line.split('#').next().unwrap_or("").trim();
        if trimmed.is_empty() {
            continue;
        }
        let parts: Vec<&str> = trimmed.split_whitespace().collect();
        if !parts.is_empty() {
            rows.push(parts);
        }
    }
    if keys.is_empty() {
        for r in rows {
            println!("{}", r.join(" "));
        }
        return 0;
    }
    let mut rc = 0u8;
    for k in keys {
        if let Some(r) = rows.iter().find(|r| col_match(r, k)) {
            println!("{}", r.join(" "));
        } else {
            rc = 2;
        }
    }
    rc
}

fn match_service(row: &[&str], key: &str) -> bool {
    if row.len() < 2 {
        return false;
    }
    if row[0] == key || row[1] == key || row[2..].contains(&key) {
        return true;
    }
    if let Some((port, _proto)) = row[1].split_once('/') {
        if port == key {
            return true;
        }
    }
    false
}

fn match_name_or_num(row: &[&str], key: &str) -> bool {
    row.iter().any(|&c| c == key)
}

pub fn run(args: &[OsString]) -> ExitCode {
    if args.is_empty() {
        return usage();
    }
    let db = args[0].to_string_lossy();
    let keys: Vec<String> = args[1..]
        .iter()
        .map(|s| s.to_string_lossy().into_owned())
        .collect();

    let code = match db.as_ref() {
        "passwd" => db_passwd(&keys),
        "group" => db_group(&keys),
        "hosts" => db_hosts(&keys),
        "services" => db_file_table("/etc/services", &keys, match_service),
        "protocols" => db_file_table("/etc/protocols", &keys, match_name_or_num),
        "networks" => db_file_table("/etc/networks", &keys, match_name_or_num),
        "shells" => db_file_table("/etc/shells", &keys, match_name_or_num),
        _ => {
            eprintln!("getent: Unknown database: {db}");
            return ExitCode::FAILURE;
        }
    };

    ExitCode::from(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwd_root_exists() {
        assert_eq!(db_passwd(&["root".to_string()]), 0);
        assert_eq!(db_passwd(&["nonexistent_user_xyz_99999".to_string()]), 2);
    }
}
