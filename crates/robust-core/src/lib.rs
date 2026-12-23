use std::borrow::Cow;
use std::ffi::OsStr;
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

/// FreeBSD 上でのみ Capsicum サンドボックスに入るフック
#[cfg(target_os = "freebsd")]
pub fn enter_sandbox() -> Result<(), std::io::Error> {
    // 将来的に libc::cap_enter() 等を実装
    Ok(())
}

/// FreeBSD 以外の OS（Linux 等）では何もしない
#[cfg(not(target_os = "freebsd"))]
pub fn enter_sandbox() -> Result<(), std::io::Error> {
    Ok(())
}
