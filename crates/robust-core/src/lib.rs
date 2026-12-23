use std::process::ExitCode;

/// 各コマンドが実装する共通の戻り値型
pub type CmdResult = ExitCode;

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
