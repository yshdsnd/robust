use std::ffi::{CString, OsString};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const EX_USAGE: u8 = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LinkKind {
    None,
    Hard,
    Symbolic,
}

struct Options {
    dir_mode: bool,         // -d
    compare: bool,          // -C
    preserve_time: bool,    // -p
    backup: bool,           // -b
    backup_suffix: String,  // -B
    create_parents: bool,   // -D
    safe_copy: bool,        // -S
    strip: bool,            // -s
    unprivileged: bool,     // -U
    verbose: bool,          // -v
    link_kind: LinkKind,    // -l
    mode: u32,              // -m
    mode_explicit: bool,
    owner: Option<u32>,     // -o
    group: Option<u32>,     // -g
    flags: Option<u64>,     // -f
}

fn usage() -> ExitCode {
    eprintln!("usage: install [-bCcpSsUv] [-B suffix] [-f flags] [-g group] [-m mode] [-o owner] file1 file2");
    eprintln!("       install [-bCcpSsUv] [-B suffix] [-f flags] [-g group] [-m mode] [-o owner] file1 ... fileN directory");
    eprintln!("       install -d [-Uv] [-g group] [-m mode] [-o owner] directory ...");
    ExitCode::from(EX_USAGE)
}

fn c_path(p: &Path) -> io::Result<CString> {
    CString::new(p.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains NUL byte"))
}

fn resolve_uid(spec: &str) -> Result<u32, String> {
    if let Ok(uid) = spec.parse::<u32>() {
        return Ok(uid);
    }
    let c = CString::new(spec).map_err(|_| format!("invalid user: {spec}"))?;
    let pw = unsafe { libc::getpwnam(c.as_ptr()) };
    if pw.is_null() {
        Err(format!("unknown user: {spec}"))
    } else {
        Ok(unsafe { (*pw).pw_uid })
    }
}

fn resolve_gid(spec: &str) -> Result<u32, String> {
    if let Ok(gid) = spec.parse::<u32>() {
        return Ok(gid);
    }
    let c = CString::new(spec).map_err(|_| format!("invalid group: {spec}"))?;
    let gr = unsafe { libc::getgrnam(c.as_ptr()) };
    if gr.is_null() {
        Err(format!("unknown group: {spec}"))
    } else {
        Ok(unsafe { (*gr).gr_gid })
    }
}

fn parse_mode(spec: &str) -> Result<u32, String> {
    if spec.bytes().all(|b| matches!(b, b'0'..=b'7')) && !spec.is_empty() {
        return u32::from_str_radix(spec, 8).map_err(|_| format!("invalid file mode: {spec}"));
    }
    // Simple symbolic mode parser (u/g/o/a +/-/= r/w/x/s/t)
    let mut mode = 0u32;
    for clause in spec.split(',') {
        let mut who = 0u32;
        let bytes = clause.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'u' => who |= 0o4700,
                b'g' => who |= 0o2070,
                b'o' => who |= 0o1007,
                b'a' => who |= 0o7777,
                _ => break,
            }
            i += 1;
        }
        if who == 0 {
            who = 0o7777;
        }
        if i >= bytes.len() {
            return Err(format!("invalid file mode: {spec}"));
        }
        while i < bytes.len() {
            let op = bytes[i];
            if !matches!(op, b'+' | b'-' | b'=') {
                return Err(format!("invalid file mode: {spec}"));
            }
            i += 1;
            let mut perm = 0u32;
            while i < bytes.len() && !matches!(bytes[i], b'+' | b'-' | b'=') {
                match bytes[i] {
                    b'r' => perm |= 0o0444,
                    b'w' => perm |= 0o0222,
                    b'x' | b'X' => perm |= 0o0111,
                    b's' => perm |= 0o6000,
                    b't' => perm |= 0o1000,
                    other => {
                        eprintln!("install: illegal option -- {}", other as char);
                        return Err(format!("invalid file mode: {spec}"))
                    }
                }
                i += 1;
            }
            let masked = perm & who;
            match op {
                b'+' => mode |= masked,
                b'-' => mode &= !masked,
                b'=' => mode = (mode & !who) | masked,
                _ => unreachable!(),
            }
        }
    }
    Ok(mode)
}

#[cfg(target_os = "freebsd")]
fn parse_flags(spec: &str) -> Result<u64, String> {
    if let Ok(oct) = u64::from_str_radix(spec, 8) {
        return Ok(oct);
    }
    let mut flags = 0u64;
    for tok in spec.split(',') {
        let bit: u64 = match tok {
            "nodump" => libc::UF_NODUMP as u64,
            "uimmutable" | "uchg" | "uchange" => libc::UF_IMMUTABLE as u64,
            "uappend" | "uappnd" => libc::UF_APPEND as u64,
            "opaque" => libc::UF_OPAQUE as u64,
            "nounlink" | "uunlnk" => libc::UF_NOUNLINK as u64,
            "simmutable" | "schg" | "schange" => libc::SF_IMMUTABLE as u64,
            "sappend" | "sappnd" => libc::SF_APPEND as u64,
            "arch" | "archived" => libc::SF_ARCHIVED as u64,
            "sunlink" | "sunlnk" => libc::SF_NOUNLINK as u64,
            "" => 0,
            _ => return Err(format!("invalid flag: {tok}")),
        };
        flags |= bit;
    }
    Ok(flags)
}

#[cfg(not(target_os = "freebsd"))]
fn parse_flags(_spec: &str) -> Result<u64, String> {
    Ok(0)
}

#[cfg(target_os = "freebsd")]
fn apply_flags(dst: &Path, flags: u64) -> io::Result<()> {
    let c = c_path(dst)?;
    let rc = unsafe { libc::chflags(c.as_ptr(), flags as libc::c_ulong) };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(target_os = "freebsd"))]
fn apply_flags(_dst: &Path, _flags: u64) -> io::Result<()> {
    Ok(())
}

fn files_identical(a: &Path, b: &Path) -> bool {
    let (Ok(ma), Ok(mb)) = (fs::metadata(a), fs::metadata(b)) else {
        return false;
    };
    if ma.len() != mb.len() {
        return false;
    }
    let (Ok(mut fa), Ok(mut fb)) = (File::open(a), File::open(b)) else {
        return false;
    };
    let mut ba = [0u8; 32768];
    let mut bb = [0u8; 32768];
    loop {
        let na = match fa.read(&mut ba) {
            Ok(n) => n,
            Err(_) => return false,
        };
        let nb = match fb.read(&mut bb) {
            Ok(n) => n,
            Err(_) => return false,
        };
        if na != nb {
            return false;
        }
        if na == 0 {
            return true;
        }
        if ba[..na] != bb[..nb] {
            return false;
        }
    }
}

fn set_times(dst: &Path, meta: &Metadata) -> io::Result<()> {
    let c = c_path(dst)?;
    let times = [
        libc::timespec {
            tv_sec: meta.atime() as libc::time_t,
            tv_nsec: meta.atime_nsec() as libc::c_long,
        },
        libc::timespec {
            tv_sec: meta.mtime() as libc::time_t,
            tv_nsec: meta.mtime_nsec() as libc::c_long,
        },
    ];
    let rc = unsafe { libc::utimensat(libc::AT_FDCWD, c.as_ptr(), times.as_ptr(), 0) };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn apply_attrs(dst: &Path, src_meta: Option<&Metadata>, opts: &Options) -> Result<(), String> {
    if !opts.unprivileged && (opts.owner.is_some() || opts.group.is_some()) {
        let c = c_path(dst).map_err(|e| e.to_string())?;
        let uid = opts.owner.map(|u| u as libc::uid_t).unwrap_or(u32::MAX as libc::uid_t);
        let gid = opts.group.map(|g| g as libc::gid_t).unwrap_or(u32::MAX as libc::gid_t);
        let rc = unsafe { libc::chown(c.as_ptr(), uid, gid) };
        if rc != 0 {
            return Err(format!("chown {}: {}", dst.display(), io::Error::last_os_error()));
        }
    }

    fs::set_permissions(dst, fs::Permissions::from_mode(opts.mode))
        .map_err(|e| format!("chmod {}: {e}", dst.display()))?;

    if opts.preserve_time {
        if let Some(m) = src_meta {
            set_times(dst, m).map_err(|e| format!("utimensat {}: {e}", dst.display()))?;
        }
    }

    if let Some(fl) = opts.flags {
        apply_flags(dst, fl).map_err(|e| format!("chflags {}: {e}", dst.display()))?;
    }
    Ok(())
}

fn install_file(src: &Path, dst: &Path, opts: &Options) -> Result<(), String> {
    if opts.create_parents {
        if let Some(parent) = dst.parent() {
            if !parent.as_os_str().is_empty() && !parent.exists() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("{}: {e}", parent.display()))?;
            }
        }
    }

    if opts.link_kind != LinkKind::None {
        if fs::symlink_metadata(dst).is_ok() {
            let _ = fs::remove_file(dst);
        }
        match opts.link_kind {
            LinkKind::Hard => fs::hard_link(src, dst)
                .map_err(|e| format!("link {} -> {}: {e}", src.display(), dst.display()))?,
            LinkKind::Symbolic => std::os::unix::fs::symlink(src, dst)
                .map_err(|e| format!("symlink {} -> {}: {e}", src.display(), dst.display()))?,
            LinkKind::None => {}
        }
        if opts.verbose {
            println!("install: {} -> {}", src.display(), dst.display());
        }
        return Ok(());
    }

    let src_meta = fs::metadata(src).map_err(|e| format!("{}: {e}", src.display()))?;

    // -C: compare target with source and skip if identical
    if opts.compare {
        if let Ok(dst_meta) = fs::metadata(dst) {
            let mode_matches = (dst_meta.mode() & 0o7777) == opts.mode;
            let owner_matches = opts.owner.is_none_or(|u| dst_meta.uid() == u);
            let group_matches = opts.group.is_none_or(|g| dst_meta.gid() == g);
            if mode_matches && owner_matches && group_matches && files_identical(src, dst) {
                return Ok(());
            }
        }
    }

    // -b: backup existing file
    if opts.backup && fs::symlink_metadata(dst).is_ok() {
        let mut bak = dst.as_os_str().to_os_string();
        bak.push(&opts.backup_suffix);
        fs::rename(dst, &bak).map_err(|e| format!("backup {}: {e}", dst.display()))?;
    }

    let write_target: PathBuf = if opts.safe_copy {
        let pid = std::process::id();
        let file_name = dst
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "tmp".to_string());
        let parent = dst.parent().unwrap_or_else(|| Path::new("."));
        parent.join(format!(".{file_name}.inst.{pid}"))
    } else {
        dst.to_path_buf()
    };

    if !opts.safe_copy && fs::symlink_metadata(&write_target).is_ok() {
        let _ = fs::remove_file(&write_target);
    }

    let mut reader = File::open(src).map_err(|e| format!("{}: {e}", src.display()))?;
    let mut writer = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(opts.mode & 0o777)
        .open(&write_target)
        .map_err(|e| format!("{}: {e}", write_target.display()))?;

    let mut buf = [0u8; 65536];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => writer
                .write_all(&buf[..n])
                .map_err(|e| format!("{}: {e}", write_target.display()))?,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("{}: {e}", src.display())),
        }
    }
    drop(writer);

    if opts.strip {
        let status = Command::new("strip").arg(&write_target).status();
        if let Ok(st) = status {
            if !st.success() {
                return Err(format!("strip failed on {}", write_target.display()));
            }
        }
    }

    apply_attrs(&write_target, Some(&src_meta), opts)?;

    if opts.safe_copy {
        fs::rename(&write_target, dst)
            .map_err(|e| format!("rename {} -> {}: {e}", write_target.display(), dst.display()))?;
    }

    if opts.verbose {
        println!("install: {} -> {}", src.display(), dst.display());
    }
    Ok(())
}

pub fn run(args: &[OsString]) -> ExitCode {
    let mut opts = Options {
        dir_mode: false,
        compare: false,
        preserve_time: false,
        backup: false,
        backup_suffix: ".old".to_string(),
        create_parents: false,
        safe_copy: false,
        strip: false,
        unprivileged: false,
        verbose: false,
        link_kind: LinkKind::None,
        mode: 0o755,
        mode_explicit: false,
        owner: None,
        group: None,
        flags: None,
    };

    let mut operands: Vec<PathBuf> = Vec::new();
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
                        b'b' => opts.backup = true,
                        b'C' => opts.compare = true,
                        b'c' => {} // default copy mode
                        b'd' => opts.dir_mode = true,
                        b'p' => opts.preserve_time = true,
                        b'S' => opts.safe_copy = true,
                        b's' => opts.strip = true,
                        b'U' => opts.unprivileged = true,
                        b'v' => opts.verbose = true,
                        b'D' => opts.create_parents = true,
                        b'B' | b'f' | b'g' | b'l' | b'm' | b'o' => {
                            let opt = b[j];
                            let val = if j + 1 < b.len() {
                                String::from_utf8_lossy(&b[j + 1..]).into_owned()
                            } else if i + 1 < args.len() {
                                i += 1;
                                args[i].to_string_lossy().into_owned()
                            } else {
                                return usage();
                            };
                            match opt {
                                b'B' => {
                                    opts.backup = true;
                                    opts.backup_suffix = val;
                                }
                                b'm' => match parse_mode(&val) {
                                    Ok(m) => {
                                        opts.mode = m;
                                        opts.mode_explicit = true;
                                    }
                                    Err(e) => {
                                        eprintln!("install: {e}");
                                        return ExitCode::FAILURE;
                                    }
                                },
                                b'o' => match resolve_uid(&val) {
                                    Ok(u) => opts.owner = Some(u),
                                    Err(e) => {
                                        eprintln!("install: {e}");
                                        return ExitCode::FAILURE;
                                    }
                                },
                                b'g' => match resolve_gid(&val) {
                                    Ok(g) => opts.group = Some(g),
                                    Err(e) => {
                                        eprintln!("install: {e}");
                                        return ExitCode::FAILURE;
                                    }
                                },
                                b'f' => match parse_flags(&val) {
                                    Ok(fl) => opts.flags = Some(fl),
                                    Err(e) => {
                                        eprintln!("install: {e}");
                                        return ExitCode::FAILURE;
                                    }
                                },
                                b'l' => {
                                    if val.contains('h') {
                                        opts.link_kind = LinkKind::Hard;
                                    } else if val.contains('s') {
                                        opts.link_kind = LinkKind::Symbolic;
                                    } else {
                                        eprintln!("install: invalid link type: {val}");
                                        return ExitCode::FAILURE;
                                    }
                                }
                                _ => unreachable!(),
                            }
                            break;
                        }
                        other => {
                            eprintln!("install: illegal option -- {}", other as char);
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
        operands.push(PathBuf::from(&args[i]));
        i += 1;
    }

    if opts.dir_mode {
        if operands.is_empty() {
            return usage();
        }
        let mut rc = ExitCode::SUCCESS;
        for dir in &operands {
            if let Err(e) = fs::create_dir_all(dir) {
                eprintln!("install: {}: {e}", dir.display());
                rc = ExitCode::FAILURE;
                continue;
            }
            if opts.mode_explicit || opts.owner.is_some() || opts.group.is_some() {
                if let Err(e) = apply_attrs(dir, None, &opts) {
                    eprintln!("install: {e}");
                    rc = ExitCode::FAILURE;
                }
            }
            if opts.verbose {
                println!("install: mkdir {}", dir.display());
            }
        }
        return rc;
    }

    if operands.len() < 2 {
        return usage();
    }

    let target = operands.last().unwrap();
    let sources = &operands[..operands.len() - 1];
    let target_is_dir = fs::metadata(target).map(|m| m.is_dir()).unwrap_or(false);

    if !target_is_dir {
        if sources.len() > 1 {
            eprintln!("install: {}: Not a directory", target.display());
            return ExitCode::FAILURE;
        }
        return match install_file(&sources[0], target, &opts) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("install: {e}");
                ExitCode::FAILURE
            }
        };
    }

    let mut rc = ExitCode::SUCCESS;
    for src in sources {
        let Some(base) = src.file_name() else {
            eprintln!("install: {}: invalid source", src.display());
            rc = ExitCode::FAILURE;
            continue;
        };
        let dst = target.join(base);
        if let Err(e) = install_file(src, &dst, &opts) {
            eprintln!("install: {e}");
            rc = ExitCode::FAILURE;
        }
    }
    rc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_parsing() {
        assert_eq!(parse_mode("0755").unwrap(), 0o755);
        assert_eq!(parse_mode("644").unwrap(), 0o644);
        assert_eq!(parse_mode("u=rwx,go=rx").unwrap(), 0o755);
        assert_eq!(parse_mode("a=r,u+w").unwrap(), 0o644);
    }
}
