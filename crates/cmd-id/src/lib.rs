use std::ffi::{CStr, CString, OsString};
use std::process::ExitCode;

use robust_core::{CmdResult, json_quote};

#[derive(Clone)]
struct UserInfo {
    name: String,
    uid: libc::uid_t,
    gid: libc::gid_t,
}

fn cstr(ptr: *const libc::c_char) -> String {
    if ptr.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned()
    }
}

fn user_by_uid(uid: libc::uid_t) -> Option<UserInfo> {
    let pw = unsafe { libc::getpwuid(uid) };
    if pw.is_null() {
        return None;
    }
    unsafe {
        Some(UserInfo {
            name: cstr((*pw).pw_name),
            uid: (*pw).pw_uid,
            gid: (*pw).pw_gid,
        })
    }
}

fn user_by_spec(spec: &str) -> Option<UserInfo> {
    if let Ok(c) = CString::new(spec) {
        let pw = unsafe { libc::getpwnam(c.as_ptr()) };
        if !pw.is_null() {
            return unsafe {
                Some(UserInfo {
                    name: cstr((*pw).pw_name),
                    uid: (*pw).pw_uid,
                    gid: (*pw).pw_gid,
                })
            };
        }
    }
    if let Ok(uid) = spec.parse::<u32>() {
        return user_by_uid(uid as libc::uid_t);
    }
    None
}

fn group_name(gid: libc::gid_t) -> Option<String> {
    let gr = unsafe { libc::getgrgid(gid) };
    if gr.is_null() {
        None
    } else {
        Some(cstr(unsafe { (*gr).gr_name }))
    }
}

fn get_user_groups(user: Option<&UserInfo>) -> Vec<libc::gid_t> {
    if let Some(u) = user {
        if let Ok(c_name) = CString::new(u.name.as_str()) {
            let mut ngroups: libc::c_int = 64;
            let mut groups = vec![0 as libc::gid_t; ngroups as usize];
            let rc = unsafe {
                libc::getgrouplist(
                    c_name.as_ptr(),
                    u.gid as _,
                    groups.as_mut_ptr() as _,
                    &mut ngroups,
                )
            };
            if rc < 0 && ngroups > 0 {
                groups.resize(ngroups as usize, 0);
                unsafe {
                    libc::getgrouplist(
                        c_name.as_ptr(),
                        u.gid as _,
                        groups.as_mut_ptr() as _,
                        &mut ngroups,
                    );
                }
            }
            if ngroups > 0 {
                groups.truncate(ngroups as usize);
                let mut deduped = Vec::with_capacity(groups.len());
                for g in groups {
                    if !deduped.contains(&g) {
                        deduped.push(g);
                    }
                }
                return deduped;
            }
        }
        return vec![u.gid];
    }

    let n = unsafe { libc::getgroups(0, std::ptr::null_mut()) };
    if n <= 0 {
        return vec![unsafe { libc::getegid() }];
    }
    let mut groups = vec![0 as libc::gid_t; n as usize];
    let got = unsafe { libc::getgroups(n, groups.as_mut_ptr()) };
    if got > 0 {
        groups.truncate(got as usize);
        let mut deduped = Vec::with_capacity(groups.len());
        for g in groups {
            if !deduped.contains(&g) {
                deduped.push(g);
            }
        }
        deduped
    } else {
        vec![unsafe { libc::getegid() }]
    }
}

fn print_help() {
    println!("usage: id [user]");
    println!("       id -G [-n] [user]");
    println!("       id -g [-nr] [user]");
    println!("       id -u [-nr] [user]");
    println!();
    println!("ROBUST extensions:");
    println!("  --json    Output identity information in structured JSON format");
    println!("  --help    Display this help message");
}

pub fn run(args: &[OsString]) -> CmdResult {
    let mut g_cap = false;
    let mut g_low = false;
    let mut u_low = false;
    let mut nflag = false;
    let mut rflag = false;
    let mut json = false;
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
        if s == "--help" {
            print_help();
            return ExitCode::SUCCESS;
        }
        if s == "--json" {
            json = true;
            i += 1;
            continue;
        }
        for ch in s[1..].chars() {
            match ch {
                'G' => g_cap = true,
                'g' => g_low = true,
                'u' => u_low = true,
                'n' => nflag = true,
                'r' => rflag = true,
                'a' => {}
                other => {
                    eprintln!("id: illegal option -- {other}");
                    eprintln!("usage: id [-Ggu] [-nr] [user]");
                    return ExitCode::FAILURE;
                }
            }
        }
        i += 1;
    }

    if args.len().saturating_sub(i) > 1 {
        eprintln!("usage: id [-Ggu] [-nr] [user]");
        return ExitCode::FAILURE;
    }

    let target_user: Option<UserInfo> = if let Some(spec) = args.get(i) {
        let s = spec.to_string_lossy();
        match user_by_spec(&s) {
            Some(u) => Some(u),
            None => {
                eprintln!("id: {s}: no such user");
                return ExitCode::FAILURE;
            }
        }
    } else {
        None
    };

    let uid = match target_user {
        Some(ref u) => u.uid,
        None => unsafe {
            if rflag {
                libc::getuid()
            } else {
                libc::geteuid()
            }
        },
    };
    let gid = match target_user {
        Some(ref u) => u.gid,
        None => unsafe {
            if rflag {
                libc::getgid()
            } else {
                libc::getegid()
            }
        },
    };
    let groups = get_user_groups(target_user.as_ref());

    if json {
        let uname = target_user
            .as_ref()
            .map(|u| u.name.clone())
            .or_else(|| user_by_uid(uid).map(|u| u.name))
            .unwrap_or_default();
        let gname = group_name(gid).unwrap_or_default();
        print!(
            "{{\"uid\":{uid},\"user\":{},\"gid\":{gid},\"group\":{},\"groups\":[",
            json_quote(&uname),
            json_quote(&gname)
        );
        for (idx, &g) in groups.iter().enumerate() {
            if idx > 0 {
                print!(",");
            }
            let gn = group_name(g).unwrap_or_default();
            print!("{{\"gid\":{g},\"name\":{}}}", json_quote(&gn));
        }
        println!("]}}");
        return ExitCode::SUCCESS;
    }

    if u_low {
        if nflag {
            if let Some(u) = target_user.or_else(|| user_by_uid(uid)) {
                println!("{}", u.name);
            } else {
                println!("{uid}");
            }
        } else {
            println!("{uid}");
        }
        return ExitCode::SUCCESS;
    }

    if g_low {
        if nflag {
            if let Some(gn) = group_name(gid) {
                println!("{gn}");
            } else {
                println!("{gid}");
            }
        } else {
            println!("{gid}");
        }
        return ExitCode::SUCCESS;
    }

    if g_cap {
        let mut parts = Vec::new();
        for g in groups {
            if nflag {
                parts.push(group_name(g).unwrap_or_else(|| g.to_string()));
            } else {
                parts.push(g.to_string());
            }
        }
        println!("{}", parts.join(" "));
        return ExitCode::SUCCESS;
    }

    // Default format: uid=N(name) gid=M(gname) groups=G1(n1),G2(n2)
    let uname = target_user
        .as_ref()
        .map(|u| u.name.clone())
        .or_else(|| user_by_uid(uid).map(|u| u.name));
    let gname = group_name(gid);

    print!("uid={uid}");
    if let Some(ref n) = uname {
        print!("({n})");
    }
    print!(" gid={gid}");
    if let Some(ref n) = gname {
        print!("({n})");
    }

    if target_user.is_none() {
        let euid = unsafe { libc::geteuid() };
        let ruid = unsafe { libc::getuid() };
        if euid != ruid {
            print!(" euid={euid}");
            if let Some(u) = user_by_uid(euid) {
                print!("({})", u.name);
            }
        }
        let egid = unsafe { libc::getegid() };
        let rgid = unsafe { libc::getgid() };
        if egid != rgid {
            print!(" egid={egid}");
            if let Some(n) = group_name(egid) {
                print!("({n})");
            }
        }
    }

    print!(" groups=");
    for (idx, &g) in groups.iter().enumerate() {
        if idx > 0 {
            print!(",");
        }
        print!("{g}");
        if let Some(n) = group_name(g) {
            print!("({n})");
        }
    }
    println!();

    ExitCode::SUCCESS
}

pub fn run_whoami(args: &[OsString]) -> CmdResult {
    if let Some(first) = args.first() {
        let s = first.to_string_lossy();
        if s.starts_with('-') && s.len() > 1 && s != "--" {
            eprintln!("whoami: illegal option -- {}", s.chars().nth(1).unwrap_or('?'));
        }
        eprintln!("usage: whoami");
        return ExitCode::FAILURE;
    }
    let euid = unsafe { libc::geteuid() };
    if let Some(u) = user_by_uid(euid) {
        println!("{}", u.name);
        ExitCode::SUCCESS
    } else {
        eprintln!("whoami: no login associated with uid {euid}");
        ExitCode::FAILURE
    }
}

pub fn run_groups(args: &[OsString]) -> CmdResult {
    let mut i = 0;
    if let Some(first) = args.first() {
        let s = first.to_string_lossy();
        if s == "--" {
            i = 1;
        } else if s.starts_with('-') && s.len() > 1 {
            eprintln!(
                "groups: illegal option -- {}",
                s.chars().nth(1).unwrap_or('?')
            );
            eprintln!("usage: groups [user]");
            return ExitCode::FAILURE;
        }
    }
    let rest = &args[i..];
    if rest.len() > 1 {
        eprintln!("usage: groups [user]");
        return ExitCode::FAILURE;
    }
    let mut id_args = vec![OsString::from("-Gn")];
    if let Some(u) = rest.first() {
        id_args.push(OsString::from("--"));
        id_args.push(u.clone());
    }
    run(&id_args)
}
