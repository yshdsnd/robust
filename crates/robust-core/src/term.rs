//! Terminal geometry and raw-mode RAII guard utilities.

use std::env;

/// Query terminal `(rows, cols)` for a file descriptor via `TIOCGWINSZ`.
#[cfg(unix)]
pub fn term_size_fd(fd: libc::c_int) -> Option<(usize, usize)> {
    let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
    if unsafe { libc::ioctl(fd, libc::TIOCGWINSZ as _, &mut ws) } == 0
        && ws.ws_row > 0
        && ws.ws_col > 0
    {
        Some((ws.ws_row as usize, ws.ws_col as usize))
    } else {
        None
    }
}

#[cfg(not(unix))]
pub fn term_size_fd(_fd: i32) -> Option<(usize, usize)> {
    None
}

/// Query terminal width in columns for stdout, optionally falling back to `$COLUMNS` and `default`.
pub fn stdout_cols(use_columns_env: bool, default: usize) -> usize {
    #[cfg(unix)]
    {
        let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
        if unsafe { libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ as _, &mut ws) } == 0
            && ws.ws_col > 0
        {
            return ws.ws_col as usize;
        }
    }
    if use_columns_env {
        if let Ok(cols) = env::var("COLUMNS") {
            if let Ok(w) = cols.parse::<usize>() {
                if w > 0 {
                    return w;
                }
            }
        }
    }
    default
}

/// RAII guard that puts a terminal fd into raw/non-canonical mode and restores it on drop.
#[cfg(unix)]
pub struct RawModeGuard {
    fd: libc::c_int,
    orig: libc::termios,
    action: libc::c_int,
}

#[cfg(unix)]
impl RawModeGuard {
    /// Enter non-canonical no-echo mode (`less` / pager style: keeps `ISIG` enabled).
    pub fn enter_cbreak(fd: libc::c_int) -> Option<Self> {
        let mut orig: libc::termios = unsafe { std::mem::zeroed() };
        if unsafe { libc::tcgetattr(fd, &mut orig) } != 0 {
            return None;
        }
        let mut raw = orig;
        raw.c_lflag &= !(libc::ICANON | libc::ECHO);
        raw.c_cc[libc::VMIN] = 1;
        raw.c_cc[libc::VTIME] = 0;
        if unsafe { libc::tcsetattr(fd, libc::TCSAFLUSH, &raw) } != 0 {
            return None;
        }
        Some(Self {
            fd,
            orig,
            action: libc::TCSAFLUSH,
        })
    }

    /// Enter full raw line-editor mode (`rosh` / `rustee` style: disables `ICANON | ECHO | ISIG` and `IXON | ICRNL`).
    pub fn enter_raw(fd: libc::c_int) -> Option<Self> {
        let mut orig: libc::termios = unsafe { std::mem::zeroed() };
        if unsafe { libc::tcgetattr(fd, &mut orig) } != 0 {
            return None;
        }
        let mut raw = orig;
        raw.c_lflag &= !(libc::ICANON | libc::ECHO | libc::ISIG);
        raw.c_iflag &= !(libc::IXON | libc::ICRNL);
        raw.c_cc[libc::VMIN] = 1;
        raw.c_cc[libc::VTIME] = 0;
        if unsafe { libc::tcsetattr(fd, libc::TCSADRAIN, &raw) } != 0 {
            return None;
        }
        Some(Self {
            fd,
            orig,
            action: libc::TCSADRAIN,
        })
    }
}

#[cfg(unix)]
impl Drop for RawModeGuard {
    fn drop(&mut self) {
        unsafe {
            libc::tcsetattr(self.fd, self.action, &self.orig);
        }
    }
}
