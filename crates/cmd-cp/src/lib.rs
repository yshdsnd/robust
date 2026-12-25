use std::collections::HashSet;
use std::ffi::{CString, OsStr, OsString};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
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

#[cfg(target_os = "freebsd")]
fn copy_flags(dst: &Path, meta: &Metadata, is_symlink: bool) -> io::Result<()> {
    use std::os::freebsd::fs::MetadataExt as FreeBsdMetadataExt;
    let flags = meta.st_flags();
    if flags == 0 {
        return Ok(());
    }
    let c = c_path(dst)?;
    let rc = unsafe {
        if is_symlink {
            libc::lchflags(c.as_ptr(), flags as libc::c_ulong)
        } else {
            libc::chflags(c.as_ptr(), flags as libc::c_ulong)
        }
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(target_os = "freebsd"))]
fn copy_flags(_dst: &Path, _meta: &Metadata, _is_symlink: bool) -> io::Result<()> {
    Ok(())
}

fn preserve_metadata(dst: &Path, src_meta: &Metadata, is_symlink: bool, no_flags: bool) {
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

fn check_existing_dst(src: &Path, src_meta: &Metadata, dst: &Path, opts: &Options) -> Result<bool, ()> {
    let dst_meta = match fs::symlink_metadata(dst) {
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
            src.display(),
            dst.display()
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

fn copy_regular_file(src: &Path, src_meta: &Metadata, dst: &Path, opts: &Options) -> Result<(), ()> {
    if !check_existing_dst(src, src_meta, dst, opts)? {
        return Ok(());
    }

    if opts.hard_link {
        if fs::symlink_metadata(dst).is_ok() {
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
        if fs::symlink_metadata(dst).is_ok() {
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

    drop(writer);

    if opts.preserve {
        preserve_metadata(dst, src_meta, false, opts.no_flags);
    }

    if opts.verbose {
        println!("{} -> {}", src.display(), dst.display());
    }
    Ok(())
}

fn copy_symlink(src: &Path, src_meta: &Metadata, dst: &Path, opts: &Options) -> Result<(), ()> {
    if !check_existing_dst(src, src_meta, dst, opts)? {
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
        preserve_metadata(dst, src_meta, true, opts.no_flags);
    }

    if opts.verbose {
        println!("{} -> {}", src.display(), dst.display());
    }
    Ok(())
}

fn copy_fifo(src: &Path, src_meta: &Metadata, dst: &Path, opts: &Options) -> Result<(), ()> {
    if !check_existing_dst(src, src_meta, dst, opts)? {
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
        preserve_metadata(dst, src_meta, false, opts.no_flags);
    }

    if opts.verbose {
        println!("{} -> {}", src.display(), dst.display());
    }
    Ok(())
}

fn copy_entry(
    src: &Path,
    dst: &Path,
    opts: &Options,
    is_cmdline: bool,
    root_dev: Option<u64>,
    ancestors: &mut HashSet<(u64, u64)>,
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
        if ancestors.contains(&dir_key) {
            eprintln!("cp: {}: directory cycle detected", src.display());
            return Err(());
        }

        let created = match fs::symlink_metadata(dst) {
            Ok(dst_meta) => {
                if !dst_meta.is_dir() {
                    eprintln!("cp: {}: not a directory", dst.display());
                    return Err(());
                }
                if same_file(&src_meta, &dst_meta) {
                    eprintln!(
                        "cp: {} and {} are identical (not copied).",
                        src.display(),
                        dst.display()
                    );
                    return Err(());
                }
                false
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let mode = (src_meta.mode() & 0o777) | 0o700;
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

        // Also record dst dir in ancestors to prevent copying dir into itself
        let dst_key = fs::metadata(dst).ok().map(|m| (m.dev(), m.ino()));
        ancestors.insert(dir_key);
        if let Some(dk) = dst_key {
            ancestors.insert(dk);
        }

        let mut had_err = false;
        match fs::read_dir(src) {
            Ok(entries) => {
                for entry in entries {
                    match entry {
                        Ok(ent) => {
                            let child_src = ent.path();
                            let child_dst = dst.join(ent.file_name());
                            if copy_entry(
                                &child_src,
                                &child_dst,
                                opts,
                                false,
                                Some(dev),
                                ancestors,
                            )
                            .is_err()
                            {
                                had_err = true;
                            }
                        }
                        Err(e) => {
                            eprintln!("cp: {}: {}", src.display(), e);
                            had_err = true;
                        }
                    }
                }
            }
            Err(e) => {
                eprintln!("cp: {}: {}", src.display(), e);
                had_err = true;
            }
        }

        ancestors.remove(&dir_key);
        if let Some(dk) = dst_key {
            ancestors.remove(&dk);
        }

        if opts.preserve {
            preserve_metadata(dst, &src_meta, false, opts.no_flags);
        } else if created {
            let mode = src_meta.mode() & 0o777;
            let _ = fs::set_permissions(dst, fs::Permissions::from_mode(mode));
        }

        return if had_err { Err(()) } else { Ok(()) };
    }

    if ft.is_fifo() {
        return copy_fifo(src, &src_meta, dst, opts);
    }

    copy_regular_file(src, &src_meta, dst, opts)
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
        return if copy_entry(src_path, target_path, &opts, true, None, &mut ancestors).is_ok() {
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

        let dst_path: PathBuf = if src_trailing_slash && src_is_dir && opts.recursive {
            target_path.to_path_buf()
        } else if let Some(base) = file_basename(src_path) {
            target_path.join(base)
        } else {
            target_path.to_path_buf()
        };

        let mut ancestors = HashSet::new();
        if copy_entry(src_path, &dst_path, &opts, true, None, &mut ancestors).is_err() {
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
