use std::borrow::Cow;
use std::ffi::OsStr;
use std::io;
use std::process::ExitCode;

/// 各コマンドが実装する共通の戻り値型
pub type CmdResult = ExitCode;

/// Unix 上では `OsStr` の生バイト列をゼロコピーで取得し、
/// 非 Unix では lossy UTF-8 バイト列へ変換する。
#[cfg(unix)]
pub fn os_str_bytes(s: &OsStr) -> Cow<'_, [u8]> {
    use std::os::unix::ffi::OsStrExt;
    Cow::Borrowed(s.as_bytes())
}

#[cfg(not(unix))]
pub fn os_str_bytes(s: &OsStr) -> Cow<'_, [u8]> {
    Cow::Owned(s.to_string_lossy().into_owned().into_bytes())
}

#[cfg(target_os = "freebsd")]
fn limit_stream(fd: libc::c_int, rw_right: u64) -> io::Result<()> {
    let mut rights: libc::cap_rights_t = unsafe { std::mem::zeroed() };
    unsafe {
        libc::__cap_rights_init(
            libc::CAP_RIGHTS_VERSION,
            &mut rights,
            libc::CAP_EVENT,
            libc::CAP_FCNTL,
            libc::CAP_FSTAT,
            libc::CAP_IOCTL,
            libc::CAP_SEEK,
            rw_right,
            0u64,
        );
    }

    if unsafe { libc::cap_rights_limit(fd, &rights) } < 0 {
        let err = io::Error::last_os_error();
        let code = err.raw_os_error();
        if code == Some(libc::ENOSYS) || code == Some(libc::EBADF) {
            return Ok(());
        }
        return Err(err);
    }

    let cmds: [libc::c_ulong; 3] = [
        libc::TIOCGETA as libc::c_ulong,
        libc::TIOCGWINSZ as libc::c_ulong,
        libc::FIODTYPE as libc::c_ulong,
    ];
    if unsafe { libc::cap_ioctls_limit(fd, cmds.as_ptr(), cmds.len()) } < 0 {
        let err = io::Error::last_os_error();
        if err.raw_os_error() != Some(libc::ENOSYS) {
            return Err(err);
        }
    }

    if unsafe { libc::cap_fcntls_limit(fd, libc::CAP_FCNTL_GETFL) } < 0 {
        let err = io::Error::last_os_error();
        if err.raw_os_error() != Some(libc::ENOSYS) {
            return Err(err);
        }
    }

    Ok(())
}

/// FreeBSD 上で標準入出力（stdin/stdout/stderr）の Capsicum 権限を最小限に制限する。
/// FreeBSD の `caph_limit_stdio()` と同等の制限を適用する。
#[cfg(target_os = "freebsd")]
pub fn limit_stdio() -> io::Result<()> {
    limit_stream(libc::STDIN_FILENO, libc::CAP_READ)?;
    limit_stream(libc::STDOUT_FILENO, libc::CAP_WRITE)?;
    limit_stream(libc::STDERR_FILENO, libc::CAP_WRITE)?;
    Ok(())
}

#[cfg(not(target_os = "freebsd"))]
pub fn limit_stdio() -> io::Result<()> {
    Ok(())
}

/// FreeBSD 上でのみ stdio を制限した上で Capsicum サンドボックス（`cap_enter(2)`）に入る。
/// カーネルで Capsicum が無効（`ENOSYS`）な場合は正常終了として扱う。
#[cfg(target_os = "freebsd")]
pub fn enter_sandbox() -> io::Result<()> {
    limit_stdio()?;
    if unsafe { libc::cap_enter() } < 0 {
        let err = io::Error::last_os_error();
        if err.raw_os_error() != Some(libc::ENOSYS) {
            return Err(err);
        }
    }
    Ok(())
}

/// FreeBSD 以外の OS（Linux 等）では何もしない。
#[cfg(not(target_os = "freebsd"))]
pub fn enter_sandbox() -> io::Result<()> {
    Ok(())
}

/// 現在のプロセスが Capsicum ケイパビリティモード内かどうかを返す。
#[cfg(target_os = "freebsd")]
pub fn in_sandbox() -> bool {
    let mut mode: libc::c_uint = 0;
    if unsafe { libc::cap_getmode(&mut mode) } == 0 {
        mode != 0
    } else {
        false
    }
}

#[cfg(not(target_os = "freebsd"))]
pub fn in_sandbox() -> bool {
    false
}

/// POSIX BRE (Basic Regular Expression) を ERE 互換の正規表現文字列へ変換する。
pub fn bre_to_ere(bre: &str) -> String {
    let mut out = String::with_capacity(bre.len() + 8);
    let mut chars = bre.chars().peekable();
    let mut in_bracket = false;
    let mut bracket_start = false;

    while let Some(ch) = chars.next() {
        if in_bracket {
            out.push(ch);
            if ch == ']' && !bracket_start {
                in_bracket = false;
            } else if !(bracket_start && ch == '^') {
                bracket_start = false;
            }
            continue;
        }
        match ch {
            '[' => {
                in_bracket = true;
                bracket_start = true;
                out.push('[');
            }
            '\\' => match chars.next() {
                Some(c @ ('(' | ')' | '{' | '}')) => out.push(c),
                Some(c) => {
                    out.push('\\');
                    out.push(c);
                }
                None => out.push('\\'),
            },
            '(' | ')' | '{' | '}' | '+' | '?' | '|' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}
