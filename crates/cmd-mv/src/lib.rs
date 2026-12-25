use std::ffi::{CString, OsStr, OsString};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const EX_USAGE: u8 = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OverwriteMode {
    Default,
    Force,       // -f
    Interactive, // -i
    NoClobber,   // -n
}

#[derive(Debug, Clone, Copy)]
struct Options {
    overwrite: OverwriteMode,
    no_follow_target_symlink: bool, // -h
    verbose: bool,                  // -v
}

fn usage() -> ExitCode {
    eprintln!("usage: mv [-f | -i | -n] [-hv] source target");
    eprintln!("       mv [-f | -i | -n] [-v] source ... directory");
    ExitCode::from(EX_USAGE)
}

fn c_path(p: &Path) -> io::Result<CString> {
    CString::new(p.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains NUL byte"))
}

fn strip_trailing_slashes(s: &OsStr) -> &[u8] {
    let b = s.as_bytes();
    let mut end = b.len();
    while end > 1 && b[end - 1] == b'/' {
        end -= 1;
    }
    &b[..end]
}

fn file_basename(p: &Path) -> Option<OsString> {
    let trimmed = strip_trailing_slashes(p.as_os_str());
    Path::new(OsStr::from_bytes(trimmed))
        .file_name()
        .map(OsString::from)
}

fn prompt_yes_no(prompt: &str) -> bool {
    eprint!("{prompt}");
    let _ = io::stderr().flush();
    let mut line = String::new();
    match io::stdin().read_line(&mut line) {
        Ok(0) | Err(_) => false,
        Ok(_) => matches!(line.as_bytes().first(), Some(b'y' | b'Y')),
    }
}

fn access_ok(p: &Path, mode: libc::c_int) -> bool {
    let Ok(c) = c_path(p) else {
        return false;
    };
    unsafe { libc::access(c.as_ptr(), mode) == 0 }
}

fn stdin_is_tty() -> bool {
    unsafe { libc::isatty(libc::STDIN_FILENO) != 0 }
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
fn copy_flags(dst: &Path, meta: &Metadata, is_symlink: bool) {
    use std::os::freebsd::fs::MetadataExt as FreeBsdMetadataExt;
    let flags = meta.st_flags();
    if flags == 0 {
        return;
    }
    if let Ok(c) = c_path(dst) {
        unsafe {
            if is_symlink {
                libc::lchflags(c.as_ptr(), flags as libc::c_ulong);
            } else {
                libc::chflags(c.as_ptr(), flags as libc::c_ulong);
            }
        }
    }
}

#[cfg(not(target_os = "freebsd"))]
fn copy_flags(_dst: &Path, _meta: &Metadata, _is_symlink: bool) {}

fn preserve_metadata(dst: &Path, src_meta: &Metadata, is_symlink: bool) {
    if let Ok(c) = c_path(dst) {
        let rc = unsafe {
            if is_symlink {
                libc::lchown(c.as_ptr(), src_meta.uid(), src_meta.gid())
            } else {
                libc::chown(c.as_ptr(), src_meta.uid(), src_meta.gid())
            }
        };
        if !is_symlink {
            let mut mode = src_meta.mode() & 0o7777;
            if rc != 0 {
                mode &= !0o6000;
            }
            let _ = fs::set_permissions(dst, fs::Permissions::from_mode(mode));
        }
    }
    let _ = set_times(dst, src_meta, !is_symlink);
    copy_flags(dst, src_meta, is_symlink);
}

fn cross_device_copy(src: &Path, dst: &Path) -> io::Result<()> {
    let src_meta = fs::symlink_metadata(src)?;
    let ft = src_meta.file_type();

    if ft.is_symlink() {
        let target = fs::read_link(src)?;
        let _ = fs::remove_file(dst);
        std::os::unix::fs::symlink(&target, dst)?;
        preserve_metadata(dst, &src_meta, true);
        return Ok(());
    }

    if ft.is_dir() {
        if fs::symlink_metadata(dst).is_ok() {
            fs::remove_dir_all(dst)?;
        }
        fs::create_dir(dst)?;
        let _ = fs::set_permissions(dst, fs::Permissions::from_mode(0o700));
        for entry in fs::read_dir(src)? {
            let ent = entry?;
            cross_device_copy(&ent.path(), &dst.join(ent.file_name()))?;
        }
        preserve_metadata(dst, &src_meta, false);
        return Ok(());
    }

    if ft.is_fifo() {
        let _ = fs::remove_file(dst);
        let c = c_path(dst)?;
        let rc = unsafe { libc::mkfifo(c.as_ptr(), (src_meta.mode() & 0o777) as libc::mode_t) };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        preserve_metadata(dst, &src_meta, false);
        return Ok(());
    }

    // Regular file
    let mut reader = File::open(src)?;
    let _ = fs::remove_file(dst);
    let mut writer = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(src_meta.mode() & 0o777)
        .open(dst)?;

    let mut buf = [0u8; 65536];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => writer.write_all(&buf[..n])?,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    drop(writer);
    preserve_metadata(dst, &src_meta, false);
    Ok(())
}

fn do_move(from: &Path, to: &Path, opts: Options) -> bool {
    if opts.overwrite != OverwriteMode::Force && fs::symlink_metadata(to).is_ok() {
        // Prompt only if source exists
        if let Err(e) = fs::symlink_metadata(from) {
            eprintln!("mv: {}: {}", from.display(), e);
            return false;
        }

        match opts.overwrite {
            OverwriteMode::NoClobber => {
                if opts.verbose {
                    println!("{} not overwritten", to.display());
                }
                return true;
            }
            OverwriteMode::Interactive => {
                let prompt = format!("overwrite {}? (y/n [n]) ", to.display());
                if !prompt_yes_no(&prompt) {
                    eprintln!("not overwritten");
                    return true;
                }
            }
            OverwriteMode::Default => {
                if !access_ok(to, libc::W_OK)
                    && fs::metadata(to).is_ok()
                    && stdin_is_tty()
                {
                    let prompt = format!("override permissions for {}? (y/n [n]) ", to.display());
                    if !prompt_yes_no(&prompt) {
                        eprintln!("not overwritten");
                        return true;
                    }
                }
            }
            OverwriteMode::Force => {}
        }
    }

    match fs::rename(from, to) {
        Ok(()) => {
            if opts.verbose {
                println!("{} -> {}", from.display(), to.display());
            }
            true
        }
        Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {
            if let Err(copy_err) = cross_device_copy(from, to) {
                eprintln!(
                    "mv: copy {} to {}: {}",
                    from.display(),
                    to.display(),
                    copy_err
                );
                return false;
            }
            let rm_res = match fs::symlink_metadata(from) {
                Ok(m) if m.is_dir() => fs::remove_dir_all(from),
                _ => fs::remove_file(from),
            };
            if let Err(rm_err) = rm_res {
                eprintln!("mv: remove {}: {}", from.display(), rm_err);
                return false;
            }
            if opts.verbose {
                println!("{} -> {}", from.display(), to.display());
            }
            true
        }
        Err(e) => {
            eprintln!("mv: rename {} to {}: {}", from.display(), to.display(), e);
            false
        }
    }
}

pub fn run(args: &[OsString]) -> ExitCode {
    let mut overwrite = OverwriteMode::Default;
    let mut no_follow_target_symlink = false;
    let mut verbose = false;
    let mut operands: Vec<&OsStr> = Vec::new();
    let mut parsing_opts = true;

    for arg in args {
        if parsing_opts {
            let bytes = arg.as_bytes();
            if bytes == b"--" {
                parsing_opts = false;
                continue;
            }
            if bytes.len() > 1 && bytes[0] == b'-' {
                for &ch in &bytes[1..] {
                    match ch {
                        b'f' => overwrite = OverwriteMode::Force,
                        b'i' => overwrite = OverwriteMode::Interactive,
                        b'n' => overwrite = OverwriteMode::NoClobber,
                        b'h' => no_follow_target_symlink = true,
                        b'v' => verbose = true,
                        other => {
                            eprintln!("mv: illegal option -- {}", other as char);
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

    let opts = Options {
        overwrite,
        no_follow_target_symlink,
        verbose,
    };

    let target_path = Path::new(*operands.last().unwrap());
    let sources = &operands[..operands.len() - 1];

    let target_is_dir = fs::metadata(target_path).map(|m| m.is_dir()).unwrap_or(false);

    if !target_is_dir {
        if sources.len() > 1 {
            eprintln!("mv: {} is not a directory", target_path.display());
            return ExitCode::FAILURE;
        }
        return if do_move(Path::new(sources[0]), target_path, opts) {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }

    // FreeBSD -h: if target is a symlink to a directory, replace the symlink itself
    if opts.no_follow_target_symlink {
        if sources.len() > 1 {
            return usage();
        }
        if let Ok(m) = fs::symlink_metadata(target_path) {
            if m.file_type().is_symlink() {
                return if do_move(Path::new(sources[0]), target_path, opts) {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::FAILURE
                };
            }
        }
    }

    let mut had_err = false;
    for &src_os in sources {
        let src_path = Path::new(src_os);
        let dst_path: PathBuf = match file_basename(src_path) {
            Some(base) => target_path.join(base),
            None => {
                eprintln!("mv: {}: invalid source path", src_path.display());
                had_err = true;
                continue;
            }
        };
        if !do_move(src_path, &dst_path, opts) {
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
    fn basename_trailing_slash() {
        assert_eq!(file_basename(Path::new("dir/")), Some(OsString::from("dir")));
        assert_eq!(file_basename(Path::new("a/b/c///")), Some(OsString::from("c")));
    }
}
