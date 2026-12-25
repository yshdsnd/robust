use std::ffi::{CStr, CString, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::ExitCode;

use robust_core::json_quote;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UnitMode {
    Blocks(u64), // default 512, -k 1024, -m 1M, -g 1G
    Human1024,   // -h
    Human1000,   // -H
}

#[derive(Debug, Clone)]
struct FsEntry {
    filesystem: String,
    fstype: String,
    total_bytes: u64,
    used_bytes: u64,
    avail_bytes: i64,
    inodes_total: u64,
    inodes_used: u64,
    inodes_free: u64,
    mounted_on: String,
    is_local: bool,
}

fn usage() -> ExitCode {
    eprintln!("usage: df [-acgHhiklmnPT] [-t type] [file | filesystem ...]");
    ExitCode::FAILURE
}

fn print_help() {
    println!("usage: df [-acgHhiklmnPT] [-t type] [file | filesystem ...]");
    println!();
    println!("ROBUST extensions:");
    println!("  --json    Output filesystem disk usage as JSON");
    println!("  --help    Display this help message");
}

#[cfg(target_os = "freebsd")]
fn statfs_to_entry(s: &libc::statfs) -> FsEntry {
    let filesystem = unsafe { CStr::from_ptr(s.f_mntfromname.as_ptr()) }
        .to_string_lossy()
        .into_owned();
    let mounted_on = unsafe { CStr::from_ptr(s.f_mntonname.as_ptr()) }
        .to_string_lossy()
        .into_owned();
    let fstype = unsafe { CStr::from_ptr(s.f_fstypename.as_ptr()) }
        .to_string_lossy()
        .into_owned();
    let bsize = s.f_bsize;
    let total_bytes = s.f_blocks.saturating_mul(bsize);
    let used_blocks = s.f_blocks.saturating_sub(s.f_bfree);
    let used_bytes = used_blocks.saturating_mul(bsize);
    let avail_bytes = (s.f_bavail as i128 * bsize as i128).clamp(i64::MIN as i128, i64::MAX as i128) as i64;
    let inodes_total = s.f_files;
    let inodes_free = if s.f_ffree > 0 { s.f_ffree as u64 } else { 0 };
    let inodes_used = inodes_total.saturating_sub(inodes_free);
    let is_local = (s.f_flags & (libc::MNT_LOCAL as u64)) != 0;

    FsEntry {
        filesystem,
        fstype,
        total_bytes,
        used_bytes,
        avail_bytes,
        inodes_total,
        inodes_used,
        inodes_free,
        mounted_on,
        is_local,
    }
}

#[cfg(target_os = "freebsd")]
fn list_all_mounts(nowait: bool) -> Result<Vec<FsEntry>, std::io::Error> {
    let mut ptr: *mut libc::statfs = std::ptr::null_mut();
    let flags = if nowait { libc::MNT_NOWAIT } else { libc::MNT_WAIT };
    let count = unsafe { libc::getmntinfo(&mut ptr, flags) };
    if count < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let slice = unsafe { std::slice::from_raw_parts(ptr, count as usize) };
    Ok(slice.iter().map(statfs_to_entry).collect())
}

#[cfg(target_os = "freebsd")]
fn stat_path_fs(path: &Path) -> Result<FsEntry, std::io::Error> {
    let c = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid path"))?;
    let mut s: libc::statfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statfs(c.as_ptr(), &mut s) };
    if rc != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(statfs_to_entry(&s))
}

#[cfg(not(target_os = "freebsd"))]
fn statvfs_entry(filesystem: String, fstype: String, mounted_on: String) -> Result<FsEntry, std::io::Error> {
    let c = CString::new(mounted_on.as_bytes())
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid path"))?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statvfs(c.as_ptr(), &mut s) };
    if rc != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let frsize = if s.f_frsize > 0 { s.f_frsize as u64 } else { s.f_bsize as u64 };
    let total_bytes = (s.f_blocks as u64).saturating_mul(frsize);
    let used_bytes = (s.f_blocks as u64).saturating_sub(s.f_bfree as u64).saturating_mul(frsize);
    let avail_bytes = (s.f_bavail as u64).saturating_mul(frsize) as i64;
    let inodes_total = s.f_files as u64;
    let inodes_free = s.f_ffree as u64;
    let inodes_used = inodes_total.saturating_sub(inodes_free);
    Ok(FsEntry {
        filesystem,
        fstype,
        total_bytes,
        used_bytes,
        avail_bytes,
        inodes_total,
        inodes_used,
        inodes_free,
        mounted_on,
        is_local: true,
    })
}

#[cfg(not(target_os = "freebsd"))]
fn list_all_mounts(_nowait: bool) -> Result<Vec<FsEntry>, std::io::Error> {
    let content = std::fs::read_to_string("/proc/mounts")?;
    let mut out = Vec::new();
    for line in content.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() >= 3 {
            if let Ok(e) = statvfs_entry(parts[0].to_string(), parts[2].to_string(), parts[1].to_string()) {
                out.push(e);
            }
        }
    }
    Ok(out)
}

#[cfg(not(target_os = "freebsd"))]
fn stat_path_fs(path: &Path) -> Result<FsEntry, std::io::Error> {
    statvfs_entry(
        path.to_string_lossy().into_owned(),
        "unknown".to_string(),
        path.to_string_lossy().into_owned(),
    )
}

fn format_human(bytes: i64, base: u64) -> String {
    const UNITS: &[&str] = &["B", "K", "M", "G", "T", "P", "E"];
    let neg = bytes < 0;
    let abs = bytes.unsigned_abs();
    let mut val = abs as f64;
    let mut idx = 0;
    while val >= base as f64 && idx + 1 < UNITS.len() {
        val /= base as f64;
        idx += 1;
    }
    let sign = if neg { "-" } else { "" };
    if idx == 0 {
        format!("{sign}{abs}B")
    } else if val < 10.0 {
        format!("{sign}{:.1}{}", val, UNITS[idx])
    } else {
        format!("{sign}{:.0}{}", val, UNITS[idx])
    }
}

fn format_blocks(bytes: i64, unit: UnitMode) -> String {
    match unit {
        UnitMode::Human1024 => format_human(bytes, 1024),
        UnitMode::Human1000 => format_human(bytes, 1000),
        UnitMode::Blocks(bs) => {
            if bytes >= 0 {
                (bytes as u64 / bs).to_string()
            } else {
                format!("-{}", bytes.unsigned_abs() / bs)
            }
        }
    }
}

fn capacity_pct(used: u64, avail: i64) -> i64 {
    let denom = used as i128 + avail as i128;
    if denom <= 0 {
        100
    } else {
        let pct = (used as f64 * 100.0) / (denom as f64);
        pct.round() as i64
    }
}

fn matches_fstype_filter(fstype: &str, filter: &str) -> bool {
    if let Some(rest) = filter.strip_prefix("no") {
        !rest.split(',').any(|t| t == fstype)
    } else {
        filter.split(',').any(|t| t == fstype)
    }
}

pub fn run(args: &[OsString]) -> ExitCode {
    let mut all = false;
    let mut grand_total = false;
    let mut inodes = false;
    let mut local_only = false;
    let mut nowait = false;
    let mut posix = false;
    let mut show_type = false;
    let mut json = false;
    let mut unit = UnitMode::Blocks(512);
    let mut type_filter: Option<String> = None;
    let mut paths: Vec<&Path> = Vec::new();

    if let Ok(bs_str) = std::env::var("BLOCKSIZE") {
        if let Ok(bs) = bs_str.parse::<u64>() {
            if bs > 0 {
                unit = UnitMode::Blocks(bs);
            }
        }
    }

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
            if b == b"--help" {
                print_help();
                return ExitCode::SUCCESS;
            }
            if b == b"--json" {
                json = true;
                i += 1;
                continue;
            }
            if b.len() > 1 && b[0] == b'-' {
                let mut j = 1;
                while j < b.len() {
                    match b[j] {
                        b'a' => all = true,
                        b'c' => grand_total = true,
                        b'g' => unit = UnitMode::Blocks(1024 * 1024 * 1024),
                        b'h' => unit = UnitMode::Human1024,
                        b'H' => unit = UnitMode::Human1000,
                        b'i' => inodes = true,
                        b'k' => unit = UnitMode::Blocks(1024),
                        b'l' => local_only = true,
                        b'm' => unit = UnitMode::Blocks(1024 * 1024),
                        b'n' => nowait = true,
                        b'P' => posix = true,
                        b'T' => show_type = true,
                        b't' => {
                            let val = if j + 1 < b.len() {
                                String::from_utf8_lossy(&b[j + 1..]).into_owned()
                            } else if i + 1 < args.len() {
                                i += 1;
                                args[i].to_string_lossy().into_owned()
                            } else {
                                return usage();
                            };
                            type_filter = Some(val);
                            break;
                        }
                        other => {
                            eprintln!("df: illegal option -- {}", other as char);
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
        paths.push(Path::new(&args[i]));
        i += 1;
    }

    if posix && matches!(unit, UnitMode::Human1024 | UnitMode::Human1000) {
        unit = UnitMode::Blocks(512);
    }

    let mut had_err = false;
    let mut entries: Vec<FsEntry> = if paths.is_empty() {
        match list_all_mounts(nowait) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("df: {e}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        let mut v = Vec::new();
        for p in paths {
            match stat_path_fs(p) {
                Ok(e) => v.push(e),
                Err(e) => {
                    eprintln!("df: {}: {e}", p.display());
                    had_err = true;
                }
            }
        }
        v
    };

    // Filter
    entries.retain(|e| {
        if local_only && !e.is_local {
            return false;
        }
        if let Some(ref f) = type_filter {
            if !matches_fstype_filter(&e.fstype, f) {
                return false;
            }
        }
        if !all && e.total_bytes == 0 && e.inodes_total == 0 {
            return false;
        }
        true
    });

    if grand_total && !entries.is_empty() {
        let tot = FsEntry {
            filesystem: "total".to_string(),
            fstype: String::new(),
            total_bytes: entries.iter().map(|e| e.total_bytes).sum(),
            used_bytes: entries.iter().map(|e| e.used_bytes).sum(),
            avail_bytes: entries.iter().map(|e| e.avail_bytes).sum(),
            inodes_total: entries.iter().map(|e| e.inodes_total).sum(),
            inodes_used: entries.iter().map(|e| e.inodes_used).sum(),
            inodes_free: entries.iter().map(|e| e.inodes_free).sum(),
            mounted_on: String::new(),
            is_local: true,
        };
        entries.push(tot);
    }

    if json {
        println!("[");
        for (idx, e) in entries.iter().enumerate() {
            let pct = capacity_pct(e.used_bytes, e.avail_bytes);
            let comma = if idx + 1 < entries.len() { "," } else { "" };
            println!(
                "  {{\"filesystem\":{},\"type\":{},\"total_bytes\":{},\"used_bytes\":{},\"available_bytes\":{},\"capacity_percent\":{},\"inodes_total\":{},\"inodes_used\":{},\"inodes_free\":{},\"mounted_on\":{}}}{}",
                json_quote(&e.filesystem),
                json_quote(&e.fstype),
                e.total_bytes,
                e.used_bytes,
                e.avail_bytes,
                pct,
                e.inodes_total,
                e.inodes_used,
                e.inodes_free,
                json_quote(&e.mounted_on),
                comma
            );
        }
        println!("]");
        return if had_err {
            ExitCode::FAILURE
        } else {
            ExitCode::SUCCESS
        };
    }

    let size_hdr = match unit {
        UnitMode::Human1024 | UnitMode::Human1000 => "Size".to_string(),
        UnitMode::Blocks(512) => "512-blocks".to_string(),
        UnitMode::Blocks(1024) => "1K-blocks".to_string(),
        UnitMode::Blocks(1048576) => "1M-blocks".to_string(),
        UnitMode::Blocks(1073741824) => "1G-blocks".to_string(),
        UnitMode::Blocks(bs) => format!("{bs}-blocks"),
    };

    let fs_w = entries
        .iter()
        .map(|e| e.filesystem.len())
        .max()
        .unwrap_or(10)
        .max(10);
    let type_w = entries
        .iter()
        .map(|e| e.fstype.len())
        .max()
        .unwrap_or(4)
        .max(4);

    if show_type {
        if inodes {
            println!(
                "{:<fs_w$}  {:<type_w$}  {:>10}  {:>10}  {:>10} {:>5}  {:>8}  {:>8} {:>5}  Mounted on",
                "Filesystem", "Type", size_hdr, "Used", "Avail", "Cap%", "iused", "ifree", "%iused"
            );
        } else {
            println!(
                "{:<fs_w$}  {:<type_w$}  {:>10}  {:>10}  {:>10} {:>5}  Mounted on",
                "Filesystem", "Type", size_hdr, "Used", "Avail", "Cap%"
            );
        }
    } else if inodes {
        println!(
            "{:<fs_w$}  {:>10}  {:>10}  {:>10} {:>5}  {:>8}  {:>8} {:>5}  Mounted on",
            "Filesystem", size_hdr, "Used", "Avail", "Cap%", "iused", "ifree", "%iused"
        );
    } else {
        println!(
            "{:<fs_w$}  {:>10}  {:>10}  {:>10} {:>5}  Mounted on",
            "Filesystem", size_hdr, "Used", "Avail", "Cap%"
        );
    }

    for e in &entries {
        let tot_s = format_blocks(e.total_bytes as i64, unit);
        let used_s = format_blocks(e.used_bytes as i64, unit);
        let avail_s = format_blocks(e.avail_bytes, unit);
        let pct = capacity_pct(e.used_bytes, e.avail_bytes);
        let ipct = if e.inodes_total == 0 {
            0
        } else {
            ((e.inodes_used as f64 * 100.0) / (e.inodes_total as f64)).round() as u64
        };

        if show_type {
            if inodes {
                println!(
                    "{:<fs_w$}  {:<type_w$}  {:>10}  {:>10}  {:>10} {:>4}%  {:>8}  {:>8} {:>4}%  {}",
                    e.filesystem, e.fstype, tot_s, used_s, avail_s, pct, e.inodes_used, e.inodes_free, ipct, e.mounted_on
                );
            } else {
                println!(
                    "{:<fs_w$}  {:<type_w$}  {:>10}  {:>10}  {:>10} {:>4}%  {}",
                    e.filesystem, e.fstype, tot_s, used_s, avail_s, pct, e.mounted_on
                );
            }
        } else if inodes {
            println!(
                "{:<fs_w$}  {:>10}  {:>10}  {:>10} {:>4}%  {:>8}  {:>8} {:>4}%  {}",
                e.filesystem, tot_s, used_s, avail_s, pct, e.inodes_used, e.inodes_free, ipct, e.mounted_on
            );
        } else {
            println!(
                "{:<fs_w$}  {:>10}  {:>10}  {:>10} {:>4}%  {}",
                e.filesystem, tot_s, used_s, avail_s, pct, e.mounted_on
            );
        }
    }

    if had_err {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fstype_filter() {
        assert!(matches_fstype_filter("zfs", "zfs,ufs"));
        assert!(!matches_fstype_filter("tmpfs", "zfs,ufs"));
        assert!(!matches_fstype_filter("devfs", "nodevfs,tmpfs"));
        assert!(matches_fstype_filter("zfs", "nodevfs,tmpfs"));
    }
}
