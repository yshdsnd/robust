use std::collections::HashSet;
use std::ffi::{CString, OsString};
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::ExitCode;

use robust_core::CmdResult;

#[derive(Clone, Copy, PartialEq, Eq)]
enum SymlinkMode {
    Physical,
    CommandLine,
    Logical,
}

struct Options {
    symlink_mode: SymlinkMode,
    recursive: bool,
    force: bool,
    verbose: u32,
    same_dev: bool,
    spec: String,
    files: Vec<OsString>,
}

fn usage(is_chown: bool) {
    if is_chown {
        eprintln!("usage: chown [-fhvx] [-R [-H | -L | -P]] owner[:group] file ...");
        eprintln!("       chown [-fhvx] [-R [-H | -L | -P]] :group file ...");
    } else {
        eprintln!("usage: chgrp [-fhvx] [-R [-H | -L | -P]] group file ...");
    }
}

fn parse_args(args: &[OsString], is_chown: bool) -> Result<Options, Option<String>> {
    let mut h_cap = false;
    let mut l_cap = false;
    let mut recursive = false;
    let mut force = false;
    let mut no_follow_self = false;
    let mut verbose = 0u32;
    let mut same_dev = false;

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
        for ch in s[1..].chars() {
            match ch {
                'H' => {
                    h_cap = true;
                    l_cap = false;
                }
                'L' => {
                    l_cap = true;
                    h_cap = false;
                }
                'P' => {
                    h_cap = false;
                    l_cap = false;
                }
                'R' => recursive = true,
                'f' => force = true,
                'h' => no_follow_self = true,
                'v' => verbose += 1,
                'x' => same_dev = true,
                other => {
                    eprintln!("chown: illegal option -- {other}");
                    return Err(None)
                }
            }
        }
        i += 1;
    }

    if args.len().saturating_sub(i) < 2 {
        return Err(None);
    }

    if recursive && no_follow_self && (h_cap || l_cap) {
        let flag = if h_cap { 'H' } else { 'L' };
        let prog = if is_chown { "chown" } else { "chgrp" };
        return Err(Some(format!(
            "{prog}: the -R{flag} and -h options may not be specified together"
        )));
    }

    let symlink_mode = if recursive {
        if l_cap {
            SymlinkMode::Logical
        } else if h_cap {
            SymlinkMode::CommandLine
        } else {
            SymlinkMode::Physical
        }
    } else if no_follow_self {
        SymlinkMode::Physical
    } else {
        SymlinkMode::Logical
    };

    Ok(Options {
        symlink_mode,
        recursive,
        force,
        verbose,
        same_dev,
        spec: args[i].to_string_lossy().into_owned(),
        files: args[i + 1..].to_vec(),
    })
}

fn resolve_uid(name: &str) -> Result<libc::uid_t, String> {
    if let Ok(c) = CString::new(name) {
        let pw = unsafe { libc::getpwnam(c.as_ptr()) };
        if !pw.is_null() {
            return Ok(unsafe { (*pw).pw_uid });
        }
    }
    name.parse::<u32>()
        .map(|v| v as libc::uid_t)
        .map_err(|_| format!("{name}: illegal user name"))
}

fn resolve_gid(name: &str) -> Result<libc::gid_t, String> {
    if let Ok(c) = CString::new(name) {
        let gr = unsafe { libc::getgrnam(c.as_ptr()) };
        if !gr.is_null() {
            return Ok(unsafe { (*gr).gr_gid });
        }
    }
    name.parse::<u32>()
        .map(|v| v as libc::gid_t)
        .map_err(|_| format!("{name}: illegal group name"))
}

fn parse_owner_group(
    spec: &str,
    is_chown: bool,
) -> Result<(Option<libc::uid_t>, Option<libc::gid_t>), String> {
    if !is_chown {
        if spec.is_empty() {
            return Err(": illegal group name".to_string());
        }
        return Ok((None, Some(resolve_gid(spec)?)));
    }

    let (u_part, g_part) = if let Some((u, g)) = spec.split_once(':') {
        (u, Some(g))
    } else if let Some((u, g)) = spec.split_once('.') {
        (u, Some(g))
    } else {
        (spec, None)
    };

    let uid = if u_part.is_empty() {
        None
    } else {
        Some(resolve_uid(u_part)?)
    };
    let gid = match g_part {
        Some(g) if !g.is_empty() => Some(resolve_gid(g)?),
        _ => None,
    };
    Ok((uid, gid))
}

fn do_chown(
    path: &Path,
    uid: Option<libc::uid_t>,
    gid: Option<libc::gid_t>,
    opts: &Options,
    is_chown: bool,
    is_root: bool,
    root_dev: Option<u64>,
    visited: &mut HashSet<(u64, u64)>,
) -> bool {
    let prog = if is_chown { "chown" } else { "chgrp" };
    let follow = match opts.symlink_mode {
        SymlinkMode::Logical => true,
        SymlinkMode::CommandLine => is_root,
        SymlinkMode::Physical => false,
    };

    let meta = if follow {
        fs::metadata(path)
    } else {
        fs::symlink_metadata(path)
    };

    let meta = match meta {
        Ok(m) => m,
        Err(e) => {
            if !opts.force {
                eprintln!("{prog}: {}: {e}", path.display());
            }
            return false;
        }
    };

    let cur_dev = meta.dev();
    if opts.same_dev {
        if let Some(rd) = root_dev {
            if cur_dev != rd {
                return true;
            }
        }
    }
    let next_root_dev = root_dev.or(Some(cur_dev));

    let mut ok = true;

    if opts.recursive && meta.is_dir() {
        let key = (cur_dev, meta.ino());
        if visited.insert(key) {
            match fs::read_dir(path) {
                Ok(entries) => {
                    for entry in entries {
                        match entry {
                            Ok(ent) => {
                                if !do_chown(
                                    &ent.path(),
                                    uid,
                                    gid,
                                    opts,
                                    is_chown,
                                    false,
                                    next_root_dev,
                                    visited,
                                ) {
                                    ok = false;
                                }
                            }
                            Err(e) => {
                                if !opts.force {
                                    eprintln!("{prog}: {}: {e}", path.display());
                                    ok = false;
                                }
                            }
                        }
                    }
                }
                Err(e) => {
                    if !opts.force {
                        eprintln!("{prog}: {}: {e}", path.display());
                        ok = false;
                    }
                }
            }
        }
    }

    let old_uid = meta.uid();
    let old_gid = meta.gid();
    let needs_change =
        uid.is_some_and(|u| u != old_uid) || gid.is_some_and(|g| g != old_gid);

    if needs_change {
        let c_path = match CString::new(path.as_os_str().as_bytes()) {
            Ok(c) => c,
            Err(_) => {
                if !opts.force {
                    eprintln!("{prog}: {}: Invalid argument", path.display());
                }
                return false;
            }
        };
        let raw_uid = uid.unwrap_or(u32::MAX);
        let raw_gid = gid.unwrap_or(u32::MAX);
        let atflag = if follow { 0 } else { libc::AT_SYMLINK_NOFOLLOW };
        let rc = unsafe {
            libc::fchownat(libc::AT_FDCWD, c_path.as_ptr(), raw_uid, raw_gid, atflag)
        };
        if rc != 0 {
            let err = io::Error::last_os_error();
            if !opts.force {
                eprintln!("{prog}: {}: {err}", path.display());
                ok = false;
            }
        } else if opts.verbose > 0 {
            if opts.verbose > 1 {
                if is_chown {
                    println!(
                        "{}: {}:{} -> {}:{}",
                        path.display(),
                        old_uid,
                        old_gid,
                        uid.unwrap_or(old_uid),
                        gid.unwrap_or(old_gid)
                    );
                } else {
                    println!(
                        "{}: {} -> {}",
                        path.display(),
                        old_gid,
                        gid.unwrap_or(old_gid)
                    );
                }
            } else {
                println!("{}", path.display());
            }
        }
    }

    ok
}

fn run_impl(args: &[OsString], is_chown: bool) -> CmdResult {
    let prog = if is_chown { "chown" } else { "chgrp" };
    let opts = match parse_args(args, is_chown) {
        Ok(o) => o,
        Err(Some(msg)) => {
            eprintln!("{msg}");
            return ExitCode::FAILURE;
        }
        Err(None) => {
            usage(is_chown);
            return ExitCode::FAILURE;
        }
    };

    let (uid, gid) = match parse_owner_group(&opts.spec, is_chown) {
        Ok(v) => v,
        Err(msg) => {
            eprintln!("{prog}: {msg}");
            return ExitCode::FAILURE;
        }
    };

    let mut visited = HashSet::new();
    let mut ok = true;
    for f in &opts.files {
        if !do_chown(
            Path::new(f),
            uid,
            gid,
            &opts,
            is_chown,
            true,
            None,
            &mut visited,
        ) {
            ok = false;
        }
    }

    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

pub fn run(args: &[OsString]) -> CmdResult {
    run_impl(args, true)
}

pub fn run_chgrp(args: &[OsString]) -> CmdResult {
    run_impl(args, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_numeric_owner_and_group() {
        assert_eq!(parse_owner_group("1000:1000", true), Ok((Some(1000), Some(1000))));
        assert_eq!(parse_owner_group(":1000", true), Ok((None, Some(1000))));
        assert_eq!(parse_owner_group("1000:", true), Ok((Some(1000), None)));
        assert_eq!(parse_owner_group("1000", false), Ok((None, Some(1000))));
    }
}
