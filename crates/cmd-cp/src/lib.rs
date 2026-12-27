use std::collections::HashSet;
use std::ffi::{CString, OsStr, OsString};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::io::AsRawFd;
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;

const EX_USAGE: u8 = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SymlinkMode {
    Physical,    // -P (never follow)
    CommandLine, // -H (follow command-line symlinks only)
    Logical,     // -L (always follow)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OverwriteMode {
    Default,
    Force,       // -f
    Interactive, // -i
    NoClobber,   // -n
}

#[derive(Debug, Clone)]
struct Options {
    recursive: bool,
    symlink_mode: SymlinkMode,
    overwrite: OverwriteMode,
    preserve: bool,
    no_flags: bool,
    hard_link: bool,
    sym_link: bool,
    verbose: bool,
    one_fs: bool,
    sort_entries: bool,
    umask: u32,
}

fn usage() -> ExitCode {
    eprintln!(
        "usage: cp [-R [-H | -L | -P]] [-f | -i | -n] [-alpsvx] source_file target_file"
    );
    eprintln!(
        "       cp [-R [-H | -L | -P]] [-f | -i | -n] [-alpsvx] source_file ... target_directory"
    );
    ExitCode::from(EX_USAGE)
}

fn c_path(p: &Path) -> io::Result<CString> {
    CString::new(p.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains NUL byte"))
}

fn prompt_overwrite(dst: &Path) -> bool {
    eprint!("overwrite {}? (y/n [n]) ", dst.display());
    let _ = io::stderr().flush();
    let mut line = String::new();
    match io::stdin().read_line(&mut line) {
        Ok(0) | Err(_) => false,
        Ok(_) => matches!(line.as_bytes().first(), Some(b'y' | b'Y')),
    }
}

fn set_times(dst: &Path, meta: &Metadata, follow: bool) -> io::Result<()> {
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
    let flag = if follow { 0 } else { libc::AT_SYMLINK_NOFOLLOW };
    let rc = unsafe { libc::utimensat(libc::AT_FDCWD, c.as_ptr(), times.as_ptr(), flag) };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn copy_flags(dst: &Path, meta: &Metadata, is_symlink: bool) -> io::Result<()> {
    robust_core::flags::copy_file_flags(dst, meta, is_symlink)
}

#[cfg(target_os = "freebsd")]
fn preserve_acl(src: &Path, dst: &Path, is_symlink: bool) {
    type AclT = *mut libc::c_void;
    const ACL_TYPE_ACCESS: libc::c_int = 0x0000_0002;
    const ACL_TYPE_NFS4: libc::c_int = 0x0000_0004;

    unsafe extern "C" {
        fn acl_get_file(path: *const libc::c_char, acl_type: libc::c_int) -> AclT;
        fn acl_get_link_np(path: *const libc::c_char, acl_type: libc::c_int) -> AclT;
        fn acl_set_file(path: *const libc::c_char, acl_type: libc::c_int, acl: AclT) -> libc::c_int;
        fn acl_set_link_np(
            path: *const libc::c_char,
            acl_type: libc::c_int,
            acl: AclT,
        ) -> libc::c_int;
        fn acl_is_trivial_np(acl: AclT, trivialp: *mut libc::c_int) -> libc::c_int;
        fn acl_free(obj_p: *mut libc::c_void) -> libc::c_int;
    }

    let (Ok(c_src), Ok(c_dst)) = (c_path(src), c_path(dst)) else {
        return;
    };

    for acl_type in [ACL_TYPE_NFS4, ACL_TYPE_ACCESS] {
        let acl = unsafe {
            if is_symlink {
                acl_get_link_np(c_src.as_ptr(), acl_type)
            } else {
                acl_get_file(c_src.as_ptr(), acl_type)
            }
        };
        if acl.is_null() {
            continue;
        }
        let mut trivial: libc::c_int = 0;
        let check = unsafe { acl_is_trivial_np(acl, &mut trivial) };
        if check == 0 && trivial == 0 {
            let rc = unsafe {
                if is_symlink {
                    acl_set_link_np(c_dst.as_ptr(), acl_type, acl)
                } else {
                    acl_set_file(c_dst.as_ptr(), acl_type, acl)
                }
            };
            if rc != 0 {
                let err = io::Error::last_os_error();
                let errno = err.raw_os_error().unwrap_or(0);
                if errno != libc::EOPNOTSUPP && errno != libc::EINVAL {
                    eprintln!("cp: acl_set_file: {}: {}", dst.display(), err);
                }
            }
        }
        unsafe {
            acl_free(acl);
        }
        break;
    }
}

#[cfg(not(target_os = "freebsd"))]
fn preserve_acl(_src: &Path, _dst: &Path, _is_symlink: bool) {}

fn preserve_metadata(
    src: &Path,
    dst: &Path,
    src_meta: &Metadata,
    is_symlink: bool,
    no_flags: bool,
) {
    let c = match c_path(dst) {
        Ok(c) => c,
        Err(_) => return,
    };

    // 1. Ownership (ignore EPERM when non-root)
    let mut chown_ok = true;
    let rc = unsafe {
        if is_symlink {
            libc::lchown(c.as_ptr(), src_meta.uid(), src_meta.gid())
        } else {
            libc::chown(c.as_ptr(), src_meta.uid(), src_meta.gid())
        }
    };
    if rc != 0 {
        let err = io::Error::last_os_error();
        if err.raw_os_error() != Some(libc::EPERM) {
            eprintln!("cp: chown: {}: {}", dst.display(), err);
        }
        chown_ok = false;
    }

    // 2. Mode (clear SUID/SGID if chown failed)
    if !is_symlink {
        let mut mode = src_meta.mode() & 0o7777;
        if !chown_ok {
            mode &= !0o6000;
        }
        if let Err(e) = fs::set_permissions(dst, fs::Permissions::from_mode(mode)) {
            eprintln!("cp: chmod: {}: {}", dst.display(), e);
        }
    }

    // 3. Timestamps
    if let Err(e) = set_times(dst, src_meta, !is_symlink) {
        eprintln!("cp: utimensat: {}: {}", dst.display(), e);
    }

    // 4. File flags (FreeBSD)
    if !no_flags {
        if let Err(e) = copy_flags(dst, src_meta, is_symlink) {
            if e.raw_os_error() != Some(libc::EPERM) && e.raw_os_error() != Some(libc::EOPNOTSUPP) {
                eprintln!("cp: chflags: {}: {}", dst.display(), e);
            }
        }
    }

    // 5. ACLs (FreeBSD, applied after chmod so NFSv4 ACLs are not overwritten)
    preserve_acl(src, dst, is_symlink);
}

fn same_file(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev() && a.ino() == b.ino()
}

fn strip_trailing_slashes(s: &OsStr) -> (&[u8], bool) {
    let b = s.as_bytes();
    if b.is_empty() {
        return (b".", false);
    }
    let has_trailing = b.last() == Some(&b'/');
    let mut end = b.len();
    while end > 1 && b[end - 1] == b'/' {
        end -= 1;
    }
    (&b[..end], has_trailing)
}

fn file_basename(p: &Path) -> Option<OsString> {
    let (trimmed, _) = strip_trailing_slashes(p.as_os_str());
    let trimmed_path = Path::new(OsStr::from_bytes(trimmed));
    trimmed_path.file_name().map(OsString::from)
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(comp.as_os_str());
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Reject destination symlinks that escape the recursive destination root.
fn check_dst_beneath(dst: &Path, dst_root: Option<&Path>) -> Result<(), ()> {
    let Some(root) = dst_root else {
        return Ok(());
    };
    let Ok(meta) = fs::symlink_metadata(dst) else {
        return Ok(());
    };
    if !meta.file_type().is_symlink() {
        return Ok(());
    }
    let Ok(target) = fs::read_link(dst) else {
        return Ok(());
    };
    let parent_real = dst
        .parent()
        .and_then(|p| fs::canonicalize(p).ok())
        .unwrap_or_else(|| root.to_path_buf());
    let resolved = if target.is_absolute() {
        normalize_lexical(&target)
    } else {
        normalize_lexical(&parent_real.join(&target))
    };
    if !resolved.starts_with(root) {
        eprintln!("cp: {}: Permission denied", dst.display());
        return Err(());
    }
    Ok(())
}

fn check_existing_dst(
    src: &Path,
    src_meta: &Metadata,
    dst: &Path,
    opts: &Options,
    follow_dst: bool,
) -> Result<bool, ()> {
    let dst_meta = match if follow_dst {
        fs::metadata(dst).or_else(|_| fs::symlink_metadata(dst))
    } else {
        fs::symlink_metadata(dst)
    } {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(true),
        Err(e) => {
            eprintln!("cp: {}: {}", dst.display(), e);
            return Err(());
        }
    };

    if same_file(src_meta, &dst_meta) {
        eprintln!(
            "cp: {} and {} are identical (not copied).",
            dst.display(),
            src.display()
        );
        return Err(());
    }

    match opts.overwrite {
        OverwriteMode::NoClobber => {
            if opts.verbose {
                println!("{} not overwritten", dst.display());
            }
            Ok(false)
        }
        OverwriteMode::Interactive => {
            if !prompt_overwrite(dst) {
                eprintln!("not overwritten");
                return Ok(false);
            }
            Ok(true)
        }
        OverwriteMode::Force | OverwriteMode::Default => Ok(true),
    }
}

fn copy_sparse_if_supported(
    reader: &mut File,
    writer: &mut File,
    src_len: u64,
) -> io::Result<bool> {
    let dst_is_reg = writer.metadata().map(|m| m.is_file()).unwrap_or(false);
    if !dst_is_reg || src_len == 0 {
        return Ok(false);
    }

    let src_fd = reader.as_raw_fd();
    let first_hole = unsafe { libc::lseek(src_fd, 0, libc::SEEK_HOLE) };
    if first_hole < 0 {
        // Filesystem does not support SEEK_HOLE/SEEK_DATA; fall back.
        let _ = reader.seek(SeekFrom::Start(0));
        return Ok(false);
    }
    if first_hole as u64 >= src_len {
        // No holes in source file; use normal sequential copy.
        let _ = reader.seek(SeekFrom::Start(0));
        return Ok(false);
    }

    let mut pos: i64 = 0;
    let end = src_len as i64;
    let mut buf = [0u8; 65536];

    while pos < end {
        let data_start = unsafe { libc::lseek(src_fd, pos as libc::off_t, libc::SEEK_DATA) } as i64;
        if data_start < 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::ENXIO) {
                // Rest of file is a trailing hole.
                break;
            }
            return Err(err);
        }
        if data_start >= end {
            break;
        }
        let hole_start =
            unsafe { libc::lseek(src_fd, data_start as libc::off_t, libc::SEEK_HOLE) } as i64;
        let data_end = if hole_start < 0 || hole_start > end {
            end
        } else {
            hole_start
        };

        reader.seek(SeekFrom::Start(data_start as u64))?;
        writer.seek(SeekFrom::Start(data_start as u64))?;
        let mut remaining = (data_end - data_start) as u64;
        while remaining > 0 {
            let to_read = remaining.min(buf.len() as u64) as usize;
            match reader.read(&mut buf[..to_read]) {
                Ok(0) => break,
                Ok(n) => {
                    writer.write_all(&buf[..n])?;
                    remaining -= n as u64;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        pos = data_end;
    }

    writer.set_len(src_len)?;
    Ok(true)
}

fn copy_regular_file(
    src: &Path,
    src_meta: &Metadata,
    dst: &Path,
    opts: &Options,
    dst_root: Option<&Path>,
) -> Result<(), ()> {
    check_dst_beneath(dst, dst_root)?;
    if !check_existing_dst(src, src_meta, dst, opts, true)? {
        return Ok(());
    }

    if opts.hard_link {
        if opts.overwrite == OverwriteMode::Force && fs::symlink_metadata(dst).is_ok() {
            if let Err(e) = fs::remove_file(dst) {
                eprintln!("cp: {}: {}", dst.display(), e);
                return Err(());
            }
        }
        if let Err(e) = fs::hard_link(src, dst) {
            eprintln!("cp: {}: {}", dst.display(), e);
            return Err(());
        }
        if opts.verbose {
            println!("{} -> {}", src.display(), dst.display());
        }
        return Ok(());
    }

    if opts.sym_link {
        if opts.overwrite == OverwriteMode::Force && fs::symlink_metadata(dst).is_ok() {
            if let Err(e) = fs::remove_file(dst) {
                eprintln!("cp: {}: {}", dst.display(), e);
                return Err(());
            }
        }
        if let Err(e) = std::os::unix::fs::symlink(src, dst) {
            eprintln!("cp: {}: {}", dst.display(), e);
            return Err(());
        }
        if opts.verbose {
            println!("{} -> {}", src.display(), dst.display());
        }
        return Ok(());
    }

    let mut reader = match File::open(src) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("cp: {}: {}", src.display(), e);
            return Err(());
        }
    };

    let dst_exists = fs::symlink_metadata(dst).is_ok();
    let mode = src_meta.mode() & 0o777;

    let open_dst = |path: &Path| {
        OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(mode)
            .open(path)
    };

    let mut writer = match open_dst(dst) {
        Ok(f) => f,
        Err(_) if opts.overwrite == OverwriteMode::Force && dst_exists => {
            if let Err(rm_err) = fs::remove_file(dst) {
                eprintln!("cp: {}: {}", dst.display(), rm_err);
                return Err(());
            }
            match open_dst(dst) {
                Ok(f) => f,
                Err(e2) => {
                    eprintln!("cp: {}: {}", dst.display(), e2);
                    return Err(());
                }
            }
        }
        Err(e) => {
            eprintln!("cp: {}: {}", dst.display(), e);
            return Err(());
        }
    };

    let did_sparse = if src_meta.is_file() {
        match copy_sparse_if_supported(&mut reader, &mut writer, src_meta.size()) {
            Ok(done) => done,
            Err(e) => {
                eprintln!("cp: {}: {}", dst.display(), e);
                return Err(());
            }
        }
    } else {
        false
    };

    if !did_sparse {
        let mut buf = [0u8; 65536];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if let Err(e) = writer.write_all(&buf[..n]) {
                        eprintln!("cp: {}: {}", dst.display(), e);
                        return Err(());
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    eprintln!("cp: {}: {}", src.display(), e);
                    return Err(());
                }
            }
        }
    }

    drop(writer);

    if opts.preserve {
        preserve_metadata(src, dst, src_meta, false, opts.no_flags);
    }

    if opts.verbose {
        println!("{} -> {}", src.display(), dst.display());
    }
    Ok(())
}

fn copy_symlink(src: &Path, src_meta: &Metadata, dst: &Path, opts: &Options) -> Result<(), ()> {
    if !check_existing_dst(src, src_meta, dst, opts, false)? {
        return Ok(());
    }

    let target = match fs::read_link(src) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("cp: readlink: {}: {}", src.display(), e);
            return Err(());
        }
    };

    if fs::symlink_metadata(dst).is_ok() {
        if let Err(e) = fs::remove_file(dst) {
            eprintln!("cp: {}: {}", dst.display(), e);
            return Err(());
        }
    }

    if let Err(e) = std::os::unix::fs::symlink(&target, dst) {
        eprintln!("cp: symlink: {}: {}", dst.display(), e);
        return Err(());
    }

    if opts.preserve {
        preserve_metadata(src, dst, src_meta, true, opts.no_flags);
    }

    if opts.verbose {
        println!("{} -> {}", src.display(), dst.display());
    }
    Ok(())
}

fn copy_fifo(src: &Path, src_meta: &Metadata, dst: &Path, opts: &Options) -> Result<(), ()> {
    if !check_existing_dst(src, src_meta, dst, opts, false)? {
        return Ok(());
    }

    if fs::symlink_metadata(dst).is_ok() {
        if let Err(e) = fs::remove_file(dst) {
            eprintln!("cp: {}: {}", dst.display(), e);
            return Err(());
        }
    }

    let c = match c_path(dst) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("cp: {}: {}", dst.display(), e);
            return Err(());
        }
    };
    let rc = unsafe { libc::mkfifo(c.as_ptr(), (src_meta.mode() & 0o777) as libc::mode_t) };
    if rc != 0 {
        eprintln!("cp: mkfifo: {}: {}", dst.display(), io::Error::last_os_error());
        return Err(());
    }

    if opts.preserve {
        preserve_metadata(src, dst, src_meta, false, opts.no_flags);
    }

    if opts.verbose {
        println!("{} -> {}", src.display(), dst.display());
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn copy_entry(
    src: &Path,
    dst: &Path,
    opts: &Options,
    is_cmdline: bool,
    follow_dst_dir: bool,
    root_dev: Option<u64>,
    ancestors: &mut HashSet<(u64, u64)>,
    created_dst_root: &mut Option<(u64, u64)>,
    dst_root: Option<&Path>,
) -> Result<(), ()> {
    let follow = match opts.symlink_mode {
        SymlinkMode::Logical => true,
        SymlinkMode::CommandLine => is_cmdline,
        SymlinkMode::Physical => false,
    };

    let src_meta = if follow {
        fs::metadata(src)
    } else {
        fs::symlink_metadata(src)
    };
    let src_meta = match src_meta {
        Ok(m) => m,
        Err(e) => {
            eprintln!("cp: {}: {}", src.display(), e);
            return Err(());
        }
    };

    let dev = root_dev.unwrap_or_else(|| src_meta.dev());
    if opts.one_fs && src_meta.dev() != dev {
        return Ok(());
    }

    let ft = src_meta.file_type();

    if ft.is_symlink() {
        return copy_symlink(src, &src_meta, dst, opts);
    }

    if ft.is_dir() {
        if !opts.recursive {
            eprintln!("cp: {} is a directory (not copied).", src.display());
            return Err(());
        }

        let dir_key = (src_meta.dev(), src_meta.ino());
        // Skip the newly created top-level destination directory if encountered
        // while recursing (e.g. `cp -R foo foo` or `cp -R foo foo/moo`).
        if !is_cmdline && *created_dst_root == Some(dir_key) {
            return Ok(());
        }
        if ancestors.contains(&dir_key) {
            eprintln!("cp: {}: directory causes a cycle", src.display());
            return Err(());
        }

        let dst_meta_res = if follow_dst_dir {
            fs::metadata(dst)
        } else {
            fs::symlink_metadata(dst)
        };
        let created = match dst_meta_res {
            Ok(dst_meta) => {
                if !dst_meta.is_dir() {
                    eprintln!("cp: {}: Not a directory", dst.display());
                    return Err(());
                }
                if same_file(&src_meta, &dst_meta) {
                    eprintln!(
                        "cp: {} and {} are identical (not copied).",
                        dst.display(),
                        src.display()
                    );
                    return Err(());
                }
                false
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let mode = ((src_meta.mode() & 0o777) & !opts.umask) | 0o700;
                if let Err(mk_err) = fs::create_dir(dst) {
                    eprintln!("cp: {}: {}", dst.display(), mk_err);
                    return Err(());
                }
                let _ = fs::set_permissions(dst, fs::Permissions::from_mode(mode));
                if opts.verbose {
                    println!("{} -> {}", src.display(), dst.display());
                }
                true
            }
            Err(e) => {
                eprintln!("cp: {}: {}", dst.display(), e);
                return Err(());
            }
        };

        if created && is_cmdline && created_dst_root.is_none() {
            *created_dst_root = fs::metadata(dst).ok().map(|m| (m.dev(), m.ino()));
        }

        let owned_dst_root: Option<PathBuf> = if dst_root.is_none() {
            fs::canonicalize(dst).ok()
        } else {
            None
        };
        let cur_dst_root = dst_root.or(owned_dst_root.as_deref());

        ancestors.insert(dir_key);

        let mut had_err = false;
        match fs::read_dir(src) {
            Ok(entries) => {
                let mut children: Vec<(OsString, PathBuf)> = Vec::new();
                for entry in entries {
                    match entry {
                        Ok(ent) => children.push((ent.file_name(), ent.path())),
                        Err(e) => {
                            eprintln!("cp: {}: {}", src.display(), e);
                            had_err = true;
                        }
                    }
                }
                if opts.sort_entries {
                    children.sort_by(|a, b| a.0.cmp(&b.0));
                }
                for (name, child_src) in children {
                    let child_dst = dst.join(name);
                    if copy_entry(
                        &child_src,
                        &child_dst,
                        opts,
                        false,
                        false,
                        Some(dev),
                        ancestors,
                        created_dst_root,
                        cur_dst_root,
                    )
                    .is_err()
                    {
                        had_err = true;
                    }
                }
            }
            Err(e) => {
                eprintln!("cp: {}: {}", src.display(), e);
                had_err = true;
            }
        }

        ancestors.remove(&dir_key);

        if opts.preserve {
            preserve_metadata(src, dst, &src_meta, false, opts.no_flags);
        } else if created {
            let mode = (src_meta.mode() & 0o777) & !opts.umask;
            let _ = fs::set_permissions(dst, fs::Permissions::from_mode(mode));
        }

        return if had_err { Err(()) } else { Ok(()) };
    }

    if ft.is_fifo() {
        return copy_fifo(src, &src_meta, dst, opts);
    }

    copy_regular_file(src, &src_meta, dst, opts, dst_root)
}

pub fn run(args: &[OsString]) -> ExitCode {
    let mut r_upper = false;
    let mut r_lower = false;
    let mut h_flag = false;
    let mut l_upper = false;
    let mut p_upper = false;
    let mut overwrite = OverwriteMode::Default;
    let mut preserve = false;
    let mut no_flags = false;
    let mut hard_link = false;
    let mut sym_link = false;
    let mut verbose = false;
    let mut one_fs = false;
    let mut sort_entries = false;

    let mut operands: Vec<&OsStr> = Vec::new();
    let mut parsing_opts = true;

    for arg in args {
        if parsing_opts {
            let bytes = arg.as_bytes();
            if bytes == b"--" {
                parsing_opts = false;
                continue;
            }
            if bytes.starts_with(b"--") {
                match arg.to_str() {
                    Some("--archive") => {
                        preserve = true;
                        r_upper = true;
                        p_upper = true;
                        h_flag = false;
                        l_upper = false;
                    }
                    Some("--force") => overwrite = OverwriteMode::Force,
                    Some("--interactive") => overwrite = OverwriteMode::Interactive,
                    Some("--dereference") => {
                        l_upper = true;
                        h_flag = false;
                        p_upper = false;
                    }
                    Some("--link") => hard_link = true,
                    Some("--no-clobber") => overwrite = OverwriteMode::NoClobber,
                    Some("--no-dereference") => {
                        p_upper = true;
                        h_flag = false;
                        l_upper = false;
                    }
                    Some("--recursive") => r_upper = true,
                    Some("--symbolic-link") => sym_link = true,
                    Some("--verbose") => verbose = true,
                    Some("--one-file-system") => one_fs = true,
                    Some("--sort") => sort_entries = true,
                    _ => return usage(),
                }
                continue;
            }
            if bytes.len() > 1 && bytes[0] == b'-' {
                for &ch in &bytes[1..] {
                    match ch {
                        b'H' => {
                            h_flag = true;
                            l_upper = false;
                            p_upper = false;
                        }
                        b'L' => {
                            l_upper = true;
                            h_flag = false;
                            p_upper = false;
                        }
                        b'P' => {
                            p_upper = true;
                            h_flag = false;
                            l_upper = false;
                        }
                        b'R' => r_upper = true,
                        b'r' => {
                            r_lower = true;
                            l_upper = true;
                            h_flag = false;
                            p_upper = false;
                        }
                        b'a' => {
                            preserve = true;
                            r_upper = true;
                            p_upper = true;
                            h_flag = false;
                            l_upper = false;
                        }
                        b'f' => overwrite = OverwriteMode::Force,
                        b'i' => overwrite = OverwriteMode::Interactive,
                        b'n' => overwrite = OverwriteMode::NoClobber,
                        b'l' => hard_link = true,
                        b'N' => no_flags = true,
                        b'p' => preserve = true,
                        b's' => sym_link = true,
                        b'v' => verbose = true,
                        b'x' => one_fs = true,
                        other => {
                            eprintln!("cp: illegal option -- {}", other as char);
                            return usage()
                        }
                    }
                }
                continue;
            }
            parsing_opts = false;
        }
        operands.push(arg.as_os_str());
    }

    if operands.len() < 2 {
        return usage();
    }

    if r_upper && r_lower {
        eprintln!("cp: the -R and -r options may not be specified together");
        return ExitCode::FAILURE;
    }
    if hard_link && sym_link {
        eprintln!("cp: the -l and -s options may not be specified together");
        return ExitCode::FAILURE;
    }

    let recursive = r_upper || r_lower;
    let symlink_mode = if recursive {
        if l_upper {
            SymlinkMode::Logical
        } else if h_flag {
            SymlinkMode::CommandLine
        } else {
            SymlinkMode::Physical
        }
    } else if p_upper {
        SymlinkMode::Physical
    } else {
        SymlinkMode::Logical
    };

    let cur_umask = unsafe {
        let m = libc::umask(0);
        libc::umask(m);
        m as u32
    };

    let opts = Options {
        recursive,
        symlink_mode,
        overwrite,
        preserve,
        no_flags,
        hard_link,
        sym_link,
        verbose,
        one_fs,
        sort_entries,
        umask: cur_umask,
    };

    let target_os = *operands.last().unwrap();
    let sources = &operands[..operands.len() - 1];
    let (target_trimmed_bytes, target_has_trailing_slash) = strip_trailing_slashes(target_os);
    let target_path = Path::new(OsStr::from_bytes(target_trimmed_bytes));

    let target_meta = fs::metadata(target_path);
    let target_is_dir = match &target_meta {
        Ok(m) => m.is_dir(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(e) => {
            eprintln!("cp: {}: {}", target_path.display(), e);
            return ExitCode::FAILURE;
        }
    };

    if !target_is_dir {
        if sources.len() > 1 {
            eprintln!("cp: {}: Not a directory", target_path.display());
            return ExitCode::FAILURE;
        }
        let src_os = sources[0];
        let (src_trimmed, src_trailing_slash) = strip_trailing_slashes(src_os);
        let src_path = Path::new(OsStr::from_bytes(src_trimmed));

        if target_has_trailing_slash {
            // Target ended with '/' and does not exist: only valid if copying a directory
            let src_is_dir = fs::metadata(src_path).map(|m| m.is_dir()).unwrap_or(false);
            if !src_is_dir || !opts.recursive {
                eprintln!("cp: {}: Not a directory", target_path.display());
                return ExitCode::FAILURE;
            }
        }

        let _ = src_trailing_slash;
        let mut ancestors = HashSet::new();
        let mut created_dst_root = None;
        return if copy_entry(
            src_path,
            target_path,
            &opts,
            true,
            false,
            None,
            &mut ancestors,
            &mut created_dst_root,
            None,
        )
        .is_ok()
        {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }

    // Target is an existing directory
    let mut had_err = false;
    for &src_os in sources {
        let (src_trimmed, src_trailing_slash) = strip_trailing_slashes(src_os);
        let src_path = Path::new(OsStr::from_bytes(src_trimmed));

        // FreeBSD cp semantics: `cp -R dir/ target_dir` copies contents of `dir` into `target_dir`
        let src_is_dir = match opts.symlink_mode {
            SymlinkMode::Physical => fs::symlink_metadata(src_path),
            SymlinkMode::CommandLine | SymlinkMode::Logical => fs::metadata(src_path),
        }
        .map(|m| m.is_dir())
        .unwrap_or(false);

        let follow_dst_dir = src_trailing_slash && src_is_dir && opts.recursive;
        let dst_path: PathBuf = if follow_dst_dir {
            target_path.to_path_buf()
        } else if let Some(base) = file_basename(src_path) {
            target_path.join(base)
        } else {
            target_path.to_path_buf()
        };

        let mut ancestors = HashSet::new();
        let mut created_dst_root = None;
        if copy_entry(
            src_path,
            &dst_path,
            &opts,
            true,
            follow_dst_dir,
            None,
            &mut ancestors,
            &mut created_dst_root,
            None,
        )
        .is_err()
        {
            had_err = true;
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
    fn strip_slashes_behavior() {
        assert_eq!(strip_trailing_slashes(OsStr::new("foo/")), (b"foo".as_slice(), true));
        assert_eq!(strip_trailing_slashes(OsStr::new("foo///")), (b"foo".as_slice(), true));
        assert_eq!(strip_trailing_slashes(OsStr::new("foo")), (b"foo".as_slice(), false));
        assert_eq!(strip_trailing_slashes(OsStr::new("/")), (b"/".as_slice(), true));
    }
}
