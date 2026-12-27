use std::borrow::Cow;
use std::ffi::OsStr;
use std::io;
use std::process::ExitCode;

pub mod color;
pub mod flags;
pub mod glob;
pub mod human;
pub mod io_util;
pub mod mode;
pub mod opt;
pub mod proc;
pub mod signal;
pub mod term;
pub mod time;
pub mod user;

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
    let chars: Vec<char> = bre.chars().collect();
    let mut out = String::with_capacity(bre.len() + 8);
    let mut i = 0;
    let mut in_bracket = false;

    while i < chars.len() {
        let c = chars[i];
        if in_bracket {
            if c == '\\' {
                // In POSIX BRE, backslash inside [...] is a literal backslash, not an escape.
                out.push_str("\\\\");
            } else {
                out.push(c);
                if c == ']' {
                    in_bracket = false;
                }
            }
            i += 1;
            continue;
        }
        match c {
            '[' => {
                in_bracket = true;
                out.push('[');
                if i + 1 < chars.len() && chars[i + 1] == '^' {
                    i += 1;
                    out.push('^');
                }
                if i + 1 < chars.len() && chars[i + 1] == ']' {
                    i += 1;
                    out.push(']');
                }
            }
            '\\' if i + 1 < chars.len() => {
                let next = chars[i + 1];
                match next {
                    '(' | ')' | '{' | '}' | '+' | '?' | '|' => out.push(next),
                    _ => {
                        out.push('\\');
                        out.push(next);
                    }
                }
                i += 1;
            }
            '^' => {
                let is_anchor = i == 0 || (i >= 2 && chars[i - 2] == '\\' && chars[i - 1] == '(');
                if is_anchor {
                    out.push('^');
                } else {
                    out.push_str("\\^");
                }
            }
            '$' => {
                let is_anchor = i + 1 == chars.len()
                    || (i + 2 < chars.len() && chars[i + 1] == '\\' && chars[i + 2] == ')');
                if is_anchor {
                    out.push('$');
                } else {
                    out.push_str("\\$");
                }
            }
            '(' | ')' | '{' | '}' | '+' | '?' | '|' => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
        i += 1;
    }
    out
}

/// RFC 8259 準拠で JSON 文字列の中身をエスケープする（外側のダブルクォートなし）。
pub fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000C}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                use std::fmt::Write as _;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out
}

/// JSON 文字列リテラル (`"..."`) を生成する。
pub fn json_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 10);
    out.push('"');
    out.push_str(&json_escape(s));
    out.push('"');
    out
}

/// 標準出力が端末 (TTY) かどうかを返す。
#[cfg(unix)]
pub fn stdout_is_tty() -> bool {
    unsafe { libc::isatty(libc::STDOUT_FILENO) != 0 }
}

#[cfg(not(unix))]
pub fn stdout_is_tty() -> bool {
    false
}

/// East Asian Width に基づく文字の端末表示幅（0 / 1 / 2）を返す軽量ヘルパー。
pub fn char_display_width(c: char) -> usize {
    let u = c as u32;
    if u == 0 || (u < 0x20) || (0x7f..0xa0).contains(&u) {
        return 0;
    }
    // Combining diacritical marks & variation selectors & zero-width joiners
    if matches!(
        u,
        0x0300..=0x036F
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x200B..=0x200F
            | 0x20D0..=0x20FF
            | 0xFE00..=0xFE0F
            | 0xFE20..=0xFE2F
            | 0xE0100..=0xE01EF
    ) {
        return 0;
    }
    // East Asian Wide / Fullwidth + common CJK & Emoji blocks
    if matches!(
        u,
        0x1100..=0x115F
            | 0x231A..=0x231B
            | 0x2329..=0x232A
            | 0x23E9..=0x23EC
            | 0x23F0
            | 0x23F3
            | 0x25FD..=0x25FE
            | 0x2614..=0x2615
            | 0x2648..=0x2653
            | 0x267F
            | 0x2693
            | 0x26A1
            | 0x26AA..=0x26AB
            | 0x26BD..=0x26BE
            | 0x26C4..=0x26C5
            | 0x26CE
            | 0x26D4
            | 0x26EA
            | 0x26F2..=0x26F3
            | 0x26F5
            | 0x26FA
            | 0x26FD
            | 0x2705
            | 0x270A..=0x270B
            | 0x2728
            | 0x274C
            | 0x274E
            | 0x2753..=0x2755
            | 0x2757
            | 0x2795..=0x2797
            | 0x27B0
            | 0x27BF
            | 0x2B1B..=0x2B1C
            | 0x2B50
            | 0x2B55
            | 0x2E80..=0x303E
            | 0x3040..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F300..=0x1FAFF
            | 0x20000..=0x2FFFD
            | 0x30000..=0x3FFFD
    ) {
        return 2;
    }
    1
}

/// 文字列全体の端末表示幅を返す。
pub fn str_display_width(s: &str) -> usize {
    s.chars().map(char_display_width).sum()
}

/// 環境変数（`LC_ALL` / `LC_TIME` / `LANG`）に従って `LC_TIME` ロケールを初期化する。
/// OS のロケールデータのみを参照するため、外部依存なしで日本語等の日時表記に対応する。
#[cfg(unix)]
pub fn init_locale_time() {
    unsafe {
        libc::setlocale(libc::LC_TIME, c"".as_ptr());
    }
}

#[cfg(not(unix))]
pub fn init_locale_time() {}

/// `LC_TIME` ロケールを `"C"`（POSIX/英語固定）に切り替える。
/// RFC 2822 (`date -R`) など英語表記が仕様上必須な出力で使用する。
#[cfg(unix)]
pub fn set_locale_time_c() {
    unsafe {
        libc::setlocale(libc::LC_TIME, c"C".as_ptr());
    }
}

#[cfg(not(unix))]
pub fn set_locale_time_c() {}
