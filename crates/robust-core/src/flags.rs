//! FreeBSD file flags (`chflags` / `lchflags`) cross-platform abstraction.

use std::io;
use std::path::Path;

/// Set BSD file flags on `path`. On non-FreeBSD platforms this is a no-op returning `Ok(())`.
#[cfg(target_os = "freebsd")]
pub fn set_file_flags(path: &Path, flags: u32, follow_symlink: bool) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let c_path = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "Invalid argument"))?;
    let rc = unsafe {
        if follow_symlink {
            libc::chflags(c_path.as_ptr(), flags as libc::c_ulong)
        } else {
            libc::lchflags(c_path.as_ptr(), flags as libc::c_ulong)
        }
    };
    if rc != 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(target_os = "freebsd"))]
pub fn set_file_flags(_path: &Path, _flags: u32, _follow_symlink: bool) -> io::Result<()> {
    Ok(())
}

/// Copy FreeBSD `st_flags` from `meta` to `dst` if non-zero. No-op on non-FreeBSD platforms.
#[cfg(target_os = "freebsd")]
pub fn copy_file_flags(dst: &Path, meta: &std::fs::Metadata, is_symlink: bool) -> io::Result<()> {
    use std::os::freebsd::fs::MetadataExt as FreeBsdMetadataExt;
    let flags = meta.st_flags();
    if flags == 0 {
        return Ok(());
    }
    set_file_flags(dst, flags, !is_symlink)
}

#[cfg(not(target_os = "freebsd"))]
pub fn copy_file_flags(_dst: &Path, _meta: &std::fs::Metadata, _is_symlink: bool) -> io::Result<()> {
    Ok(())
}
