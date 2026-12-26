use std::collections::HashSet;
use std::ffi::{CString, OsString};
use std::os::unix::ffi::OsStrExt;
use std::process::ExitCode;

use regex::RegexBuilder;
use robust_core::json_quote;
use robust_core::proc::{ProcInfo, list_processes, parse_signal};

fn usage(is_pgrep: bool) -> ExitCode {
    if is_pgrep {
        eprintln!("usage: pgrep [-Lafilnoqvx] [-d delim] [-G gid] [-g pgrp] [-j jid] [-P ppid] [-s sid] [-U uid] [-u euid] [pattern]");
    } else {
        eprintln!("usage: pkill [-signal] [-ILafinovx] [-G gid] [-g pgrp] [-j jid] [-P ppid] [-s sid] [-U uid] [-u euid] [pattern]");
    }
    ExitCode::from(2)
}

fn print_help_pgrep() {
    println!("usage: pgrep [-Lafilnoqvx] [-d delim] [-G gid] [-g pgrp] [-j jid] [-P ppid] [-s sid] [-U uid] [-u euid] [pattern]");
    println!();
    println!("ROBUST extensions:");
    println!("  --json    Output matching processes as JSON");
    println!("  --help    Display this help message");
}

fn resolve_uid_list(spec: &str) -> Result<HashSet<u32>, String> {
    let mut set = HashSet::new();
    for tok in spec.split(',') {
        if let Ok(u) = tok.parse::<u32>() {
            set.insert(u);
        } else {
            let c = CString::new(tok).map_err(|_| format!("invalid user: {tok}"))?;
            let pw = unsafe { libc::getpwnam(c.as_ptr()) };
            if pw.is_null() {
                return Err(format!("unknown user: {tok}"));
            }
            set.insert(unsafe { (*pw).pw_uid });
        }
    }
    Ok(set)
}

fn resolve_gid_list(spec: &str) -> Result<HashSet<u32>, String> {
    let mut set = HashSet::new();
    for tok in spec.split(',') {
        if let Ok(g) = tok.parse::<u32>() {
            set.insert(g);
        } else {
            let c = CString::new(tok).map_err(|_| format!("invalid group: {tok}"))?;
            let gr = unsafe { libc::getgrnam(c.as_ptr()) };
            if gr.is_null() {
                return Err(format!("unknown group: {tok}"));
            }
            set.insert(unsafe { (*gr).gr_gid });
        }
    }
    Ok(set)
}

fn parse_i32_list(spec: &str) -> Result<HashSet<i32>, String> {
    let mut set = HashSet::new();
    for tok in spec.split(',') {
        let v: i32 = tok
            .parse()
            .map_err(|_| format!("invalid numeric ID: {tok}"))?;
        set.insert(v);
    }
    Ok(set)
}

fn collect_ancestors(procs: &[ProcInfo], start_pid: i32) -> HashSet<i32> {
    let mut anc = HashSet::new();
    let mut cur = start_pid;
    for _ in 0..128 {
        if !anc.insert(cur) {
            break;
        }
        match procs.iter().find(|p| p.pid == cur) {
            Some(p) if p.ppid > 0 && p.ppid != cur => cur = p.ppid,
            _ => break,
        }
    }
    anc
}

fn run_common(args: &[OsString], is_pgrep: bool) -> ExitCode {
    let prog = if is_pgrep { "pgrep" } else { "pkill" };
    let mut full_args = false;
    let mut ignore_case = false;
    let mut exact = false;
    let mut invert = false;
    let mut newest = false;
    let mut oldest = false;
    let mut long_fmt = false;
    let mut quiet = false;
    let mut count_only = false;
    let mut include_ancestors = false;
    let mut json = false;
    let mut delim = "\n".to_string();
    let mut signal: libc::c_int = libc::SIGTERM;

    let mut euids: Option<HashSet<u32>> = None;
    let mut ruids: Option<HashSet<u32>> = None;
    let mut rgids: Option<HashSet<u32>> = None;
    let mut ppids: Option<HashSet<i32>> = None;
    let mut pgrps: Option<HashSet<i32>> = None;
    let mut sids: Option<HashSet<i32>> = None;
    let mut jids: Option<HashSet<i32>> = None;

    let mut patterns: Vec<String> = Vec::new();
    let mut i = 0;
    let mut parsing_opts = true;

    // pkill accepts -SIGNAL as first argument (e.g. pkill -9 foo, pkill -HUP foo)
    if !is_pgrep && !args.is_empty() {
        if let Some(s) = args[0].to_str() {
            if let Some(sig_str) = s.strip_prefix('-') {
                if !sig_str.is_empty() && !sig_str.starts_with('-') {
                    if let Some(sig) = parse_signal(sig_str) {
                        signal = sig;
                        i = 1;
                    }
                }
            }
        }
    }

    while i < args.len() {
        if parsing_opts {
            let b = args[i].as_bytes();
            if b == b"--" {
                parsing_opts = false;
                i += 1;
                continue;
            }
            if is_pgrep && b == b"--help" {
                print_help_pgrep();
                return ExitCode::SUCCESS;
            }
            if is_pgrep && b == b"--json" {
                json = true;
                i += 1;
                continue;
            }
            if b.len() > 1 && b[0] == b'-' {
                let mut j = 1;
                while j < b.len() {
                    match b[j] {
                        b'a' => include_ancestors = true,
                        b'f' => full_args = true,
                        b'i' => ignore_case = true,
                        b'x' => exact = true,
                        b'v' => invert = true,
                        b'n' => {
                            newest = true;
                            oldest = false;
                        }
                        b'o' => {
                            oldest = true;
                            newest = false;
                        }
                        b'l' => long_fmt = true,
                        b'q' => quiet = true,
                        b'c' => count_only = true,
                        b'L' => {} // ignore long-opt compat
                        b'd' | b'u' | b'U' | b'G' | b'P' | b'g' | b's' | b'j' => {
                            let opt = b[j];
                            let val = if j + 1 < b.len() {
                                String::from_utf8_lossy(&b[j + 1..]).into_owned()
                            } else if i + 1 < args.len() {
                                i += 1;
                                args[i].to_string_lossy().into_owned()
                            } else {
                                return usage(is_pgrep);
                            };
                            match opt {
                                b'd' => delim = val,
                                b'u' => match resolve_uid_list(&val) {
                                    Ok(s) => euids = Some(s),
                                    Err(e) => {
                                        eprintln!("{prog}: {e}");
                                        return ExitCode::from(2);
                                    }
                                },
                                b'U' => match resolve_uid_list(&val) {
                                    Ok(s) => ruids = Some(s),
                                    Err(e) => {
                                        eprintln!("{prog}: {e}");
                                        return ExitCode::from(2);
                                    }
                                },
                                b'G' => match resolve_gid_list(&val) {
                                    Ok(s) => rgids = Some(s),
                                    Err(e) => {
                                        eprintln!("{prog}: {e}");
                                        return ExitCode::from(2);
                                    }
                                },
                                b'P' => match parse_i32_list(&val) {
                                    Ok(s) => ppids = Some(s),
                                    Err(e) => {
                                        eprintln!("{prog}: {e}");
                                        return ExitCode::from(2);
                                    }
                                },
                                b'g' => match parse_i32_list(&val) {
                                    Ok(s) => pgrps = Some(s),
                                    Err(e) => {
                                        eprintln!("{prog}: {e}");
                                        return ExitCode::from(2);
                                    }
                                },
                                b's' => match parse_i32_list(&val) {
                                    Ok(s) => sids = Some(s),
                                    Err(e) => {
                                        eprintln!("{prog}: {e}");
                                        return ExitCode::from(2);
                                    }
                                },
                                b'j' => match parse_i32_list(&val) {
                                    Ok(s) => jids = Some(s),
                                    Err(e) => {
                                        eprintln!("{prog}: {e}");
                                        return ExitCode::from(2);
                                    }
                                },
                                _ => unreachable!(),
                            }
                            break;
                        }
                        other => {
                            eprintln!("{prog}: illegal option -- {}", other as char);
                            return usage(is_pgrep);
                        }
                    }
                    j += 1;
                }
                i += 1;
                continue;
            }
            parsing_opts = false;
        }
        patterns.push(args[i].to_string_lossy().into_owned());
        i += 1;
    }

    let has_filter = euids.is_some()
        || ruids.is_some()
        || rgids.is_some()
        || ppids.is_some()
        || pgrps.is_some()
        || sids.is_some()
        || jids.is_some();

    if patterns.is_empty() && !has_filter {
        return usage(is_pgrep);
    }

    let regex = if !patterns.is_empty() {
        let pat = if exact {
            format!("^(?:{})$", patterns[0])
        } else {
            patterns[0].clone()
        };
        match RegexBuilder::new(&pat).case_insensitive(ignore_case).build() {
            Ok(re) => Some(re),
            Err(e) => {
                eprintln!("{prog}: invalid pattern: {e}");
                return ExitCode::from(2);
            }
        }
    } else {
        None
    };

    let procs = match list_processes(full_args || long_fmt || json) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{prog}: {e}");
            return ExitCode::from(2);
        }
    };

    let my_pid = std::process::id() as i32;
    let ancestors = if include_ancestors {
        let mut s = HashSet::new();
        s.insert(my_pid);
        s
    } else {
        collect_ancestors(&procs, my_pid)
    };

    let mut matched: Vec<&ProcInfo> = procs
        .iter()
        .filter(|p| {
            if ancestors.contains(&p.pid) {
                return false;
            }
            let mut ok = true;
            if let Some(ref s) = euids {
                ok &= s.contains(&p.uid);
            }
            if let Some(ref s) = ruids {
                ok &= s.contains(&p.ruid);
            }
            if let Some(ref s) = rgids {
                ok &= s.contains(&p.gid);
            }
            if let Some(ref s) = ppids {
                ok &= s.contains(&p.ppid);
            }
            if let Some(ref s) = pgrps {
                ok &= s.contains(&p.pgid);
            }
            if let Some(ref s) = sids {
                ok &= s.contains(&p.sid);
            }
            if let Some(ref s) = jids {
                ok &= s.contains(&p.jid);
            }
            if let Some(ref re) = regex {
                let hay = if full_args { &p.args } else { &p.comm };
                ok &= re.is_match(hay);
            }
            if invert { !ok } else { ok }
        })
        .collect();

    if newest && !matched.is_empty() {
        matched.sort_by_key(|p| (p.start_sec, p.start_usec, p.pid));
        let last = *matched.last().unwrap();
        matched = vec![last];
    } else if oldest && !matched.is_empty() {
        matched.sort_by_key(|p| (p.start_sec, p.start_usec, p.pid));
        let first = matched[0];
        matched = vec![first];
    }

    if matched.is_empty() {
        if is_pgrep && count_only {
            println!("0");
        } else if is_pgrep && json {
            println!("[]");
        }
        return ExitCode::FAILURE;
    }

    if is_pgrep {
        if json {
            println!("[");
            for (idx, p) in matched.iter().enumerate() {
                let comma = if idx + 1 < matched.len() { "," } else { "" };
                println!(
                    "  {{\"pid\":{},\"ppid\":{},\"uid\":{},\"comm\":{},\"args\":{}}}{}",
                    p.pid,
                    p.ppid,
                    p.uid,
                    json_quote(&p.comm),
                    json_quote(&p.args),
                    comma
                );
            }
            println!("]");
        } else if count_only {
            println!("{}", matched.len());
        } else if !quiet {
            let parts: Vec<String> = matched
                .iter()
                .map(|p| {
                    if long_fmt {
                        let label = if full_args { &p.args } else { &p.comm };
                        format!("{} {}", p.pid, label)
                    } else {
                        p.pid.to_string()
                    }
                })
                .collect();
            if delim == "\n" {
                for line in parts {
                    println!("{line}");
                }
            } else {
                println!("{}", parts.join(&delim));
            }
        }
        return ExitCode::SUCCESS;
    }

    // pkill: send signal
    let mut sent_any = false;
    for p in matched {
        let rc = unsafe { libc::kill(p.pid as libc::pid_t, signal) };
        if rc == 0 {
            sent_any = true;
        } else {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() != Some(libc::ESRCH) {
                eprintln!("pkill: signalling pid {}: {err}", p.pid);
            }
        }
    }

    if sent_any {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

pub fn run_pgrep(args: &[OsString]) -> ExitCode {
    run_common(args, true)
}

pub fn run_pkill(args: &[OsString]) -> ExitCode {
    run_common(args, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_procs_includes_self() {
        let procs = list_processes(false).unwrap();
        let my_pid = std::process::id() as i32;
        assert!(procs.iter().any(|p| p.pid == my_pid));
    }
}
