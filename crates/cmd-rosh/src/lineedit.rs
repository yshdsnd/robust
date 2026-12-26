//! Pure-Rust interactive line editor for `rosh` (zero external dependencies).
//! Supports arrow keys, Emacs shortcuts, UTF-8 / East Asian Width cursor math,
//! history navigation, Ctrl-R incremental reverse search, and Tab zero-config completion.

use std::env;
use std::io::{self, Read, Write};
use std::os::unix::io::RawFd;

use crate::complete::complete_line;
use crate::eval::Shell;

pub enum ReadOutcome {
    Line(String),
    Eof,
    Interrupted,
}

struct TermRawGuard {
    fd: RawFd,
    orig: libc::termios,
}

impl TermRawGuard {
    fn enter(fd: RawFd) -> Option<Self> {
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
        Some(Self { fd, orig })
    }
}

impl Drop for TermRawGuard {
    fn drop(&mut self) {
        unsafe {
            libc::tcsetattr(self.fd, libc::TCSADRAIN, &self.orig);
        }
    }
}

fn char_width(c: char) -> usize {
    let u = c as u32;
    if c.is_control() || (0x0300..=0x036F).contains(&u) || (0xFE00..=0xFE0F).contains(&u) {
        return 0;
    }
    if (0x1100..=0x115F).contains(&u)
        || (0x2E80..=0x303E).contains(&u)
        || (0x3040..=0xA4CF).contains(&u)
        || (0xAC00..=0xD7A3).contains(&u)
        || (0xF900..=0xFAFF).contains(&u)
        || (0xFE10..=0xFE19).contains(&u)
        || (0xFE30..=0xFE6F).contains(&u)
        || (0xFF00..=0xFF60).contains(&u)
        || (0xFFE0..=0xFFE6).contains(&u)
        || (0x1F300..=0x1FAFF).contains(&u)
    {
        2
    } else {
        1
    }
}

fn str_width(s: &str) -> usize {
    let mut w = 0;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for nc in chars.by_ref() {
                if ('@'..='~').contains(&nc) {
                    break;
                }
            }
        } else {
            w += char_width(c);
        }
    }
    w
}

fn prev_char_boundary(s: &str, idx: usize) -> usize {
    if idx == 0 {
        return 0;
    }
    let mut i = idx - 1;
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn next_char_boundary(s: &str, idx: usize) -> usize {
    if idx >= s.len() {
        return s.len();
    }
    let mut i = idx + 1;
    while i < s.len() && !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

fn word_left(s: &str, mut idx: usize) -> usize {
    while idx > 0 {
        let p = prev_char_boundary(s, idx);
        if s[p..idx].chars().next().map(|c| c.is_whitespace()).unwrap_or(false) {
            idx = p;
        } else {
            break;
        }
    }
    while idx > 0 {
        let p = prev_char_boundary(s, idx);
        if s[p..idx].chars().next().map(|c| !c.is_whitespace()).unwrap_or(false) {
            idx = p;
        } else {
            break;
        }
    }
    idx
}

fn word_right(s: &str, mut idx: usize) -> usize {
    while idx < s.len() {
        let n = next_char_boundary(s, idx);
        if s[idx..n].chars().next().map(|c| !c.is_whitespace()).unwrap_or(false) {
            idx = n;
        } else {
            break;
        }
    }
    while idx < s.len() {
        let n = next_char_boundary(s, idx);
        if s[idx..n].chars().next().map(|c| c.is_whitespace()).unwrap_or(false) {
            idx = n;
        } else {
            break;
        }
    }
    idx
}

fn expand_ps1(raw: &str, sh: &Shell, user: &str, full_host: &str, short_host: &str, cwd: &str, sigil: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 16);
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() {
            match chars[i + 1] {
                'u' => out.push_str(user),
                'h' => out.push_str(short_host),
                'H' => out.push_str(full_host),
                'w' => out.push_str(cwd),
                'W' => {
                    let base = if cwd == "/" || cwd == "~" {
                        cwd
                    } else {
                        cwd.rsplit('/').next().unwrap_or(cwd)
                    };
                    out.push_str(base);
                }
                '$' => out.push_str(sigil),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                'e' => out.push('\x1b'),
                '\\' => out.push('\\'),
                '[' | ']' => {} // non-printing delimiter markers (bash/FreeBSD sh)
                other => {
                    out.push('\\');
                    out.push(other);
                }
            }
            i += 2;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    let _ = sh;
    out
}

/// Build the interactive prompt string (supports PS1 escapes, NO_COLOR, and status indicator).
pub fn render_prompt(sh: &Shell) -> String {
    let user = sh.get_var("USER").unwrap_or_else(|| {
        if unsafe { libc::geteuid() } == 0 {
            "root".to_string()
        } else {
            "user".to_string()
        }
    });
    let full_host = {
        let mut buf = [0u8; 64];
        if unsafe { libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len()) } == 0 {
            let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
            String::from_utf8_lossy(&buf[..end]).into_owned()
        } else {
            "host".to_string()
        }
    };
    let short_host = full_host.split('.').next().unwrap_or("host").to_string();
    let cwd = env::current_dir()
        .map(|p| {
            let s = p.to_string_lossy().into_owned();
            if let Some(home) = sh.get_var("HOME") {
                if !home.is_empty() && s.starts_with(&home) {
                    return format!("~{}", &s[home.len()..]);
                }
            }
            s
        })
        .unwrap_or_else(|_| "?".to_string());
    let sigil = if unsafe { libc::geteuid() } == 0 { "#" } else { "$" };

    if let Some(ps1) = sh.get_var("PS1") {
        if ps1 != "rosh$ " || sh.posix_sh_mode {
            return expand_ps1(&ps1, sh, &user, &full_host, &short_host, &cwd, sigil);
        }
    }
    let no_color = sh.get_var("NO_COLOR").is_some();
    if no_color {
        format!("{user}@{short_host}:{cwd}{sigil} ")
    } else {
        let sig_color = if sh.last_status == 0 { "1;32" } else { "1;31" };
        format!("\x1b[1;36m{user}@{short_host}\x1b[0m:\x1b[33m{cwd}\x1b[0m\x1b[{sig_color}m{sigil}\x1b[0m ")
    }
}

fn redraw(out: &mut impl Write, prompt: &str, buf: &str, cursor: usize) {
    let prompt_w = str_width(prompt);
    let left_w = str_width(&buf[..cursor]);
    let target_col = prompt_w + left_w + 1;
    let _ = write!(out, "\r\x1b[K{prompt}{buf}\x1b[{target_col}G");
    let _ = out.flush();
}

fn read_byte(stdin: &mut io::StdinLock<'_>) -> Option<u8> {
    let mut b = [0u8; 1];
    match stdin.read(&mut b) {
        Ok(1) => Some(b[0]),
        _ => None,
    }
}

/// Interactive line input with raw-mode editing, history, Ctrl-R, and Tab completion.
pub fn read_line_interactive(sh: &Shell) -> ReadOutcome {
    let prompt = render_prompt(sh);
    let mut stderr = io::stderr();

    let Some(_guard) = TermRawGuard::enter(libc::STDIN_FILENO) else {
        // Fallback if terminal raw mode cannot be enabled
        let _ = write!(stderr, "{prompt}");
        let _ = stderr.flush();
        let mut line = String::new();
        match io::stdin().read_line(&mut line) {
            Ok(0) => return ReadOutcome::Eof,
            Ok(_) => return ReadOutcome::Line(line),
            Err(_) => return ReadOutcome::Eof,
        }
    };

    let stdin = io::stdin();
    let mut stdin_lock = stdin.lock();

    let mut buf = String::new();
    let mut cursor = 0usize; // byte offset in `buf`
    let mut kill_ring = String::new();
    let mut hist_idx: Option<usize> = None;
    let mut saved_draft = String::new();
    let mut last_was_tab = false;

    redraw(&mut stderr, &prompt, &buf, cursor);

    while let Some(b) = read_byte(&mut stdin_lock) {
        if b != b'\t' {
            last_was_tab = false;
        }
        match b {
            b'\r' | b'\n' => {
                let _ = write!(stderr, "\r\n");
                let _ = stderr.flush();
                return ReadOutcome::Line(buf);
            }
            3 => {
                // Ctrl-C
                let _ = write!(stderr, "^C\r\n");
                let _ = stderr.flush();
                return ReadOutcome::Interrupted;
            }
            4 => {
                // Ctrl-D: EOF on empty line, otherwise delete char at cursor
                if buf.is_empty() {
                    let _ = write!(stderr, "\r\n");
                    let _ = stderr.flush();
                    return ReadOutcome::Eof;
                }
                if cursor < buf.len() {
                    let next = next_char_boundary(&buf, cursor);
                    buf.drain(cursor..next);
                    redraw(&mut stderr, &prompt, &buf, cursor);
                }
            }
            1 => {
                // Ctrl-A: Home
                cursor = 0;
                redraw(&mut stderr, &prompt, &buf, cursor);
            }
            5 => {
                // Ctrl-E: End
                cursor = buf.len();
                redraw(&mut stderr, &prompt, &buf, cursor);
            }
            2 => {
                // Ctrl-B: Left
                cursor = prev_char_boundary(&buf, cursor);
                redraw(&mut stderr, &prompt, &buf, cursor);
            }
            6 => {
                // Ctrl-F: Right
                cursor = next_char_boundary(&buf, cursor);
                redraw(&mut stderr, &prompt, &buf, cursor);
            }
            11 => {
                // Ctrl-K: Kill to end of line
                kill_ring = buf[cursor..].to_string();
                buf.truncate(cursor);
                redraw(&mut stderr, &prompt, &buf, cursor);
            }
            21 => {
                // Ctrl-U: Kill to start of line
                kill_ring = buf[..cursor].to_string();
                buf.drain(..cursor);
                cursor = 0;
                redraw(&mut stderr, &prompt, &buf, cursor);
            }
            23 => {
                // Ctrl-W: Kill previous word
                let start = word_left(&buf, cursor);
                kill_ring = buf[start..cursor].to_string();
                buf.drain(start..cursor);
                cursor = start;
                redraw(&mut stderr, &prompt, &buf, cursor);
            }
            25 => {
                // Ctrl-Y: Yank
                if !kill_ring.is_empty() {
                    buf.insert_str(cursor, &kill_ring);
                    cursor += kill_ring.len();
                    redraw(&mut stderr, &prompt, &buf, cursor);
                }
            }
            12 => {
                // Ctrl-L: Clear screen
                let _ = write!(stderr, "\x1b[2J\x1b[H");
                redraw(&mut stderr, &prompt, &buf, cursor);
            }
            16 => {
                // Ctrl-P: History previous
                history_prev(sh, &mut buf, &mut cursor, &mut hist_idx, &mut saved_draft);
                redraw(&mut stderr, &prompt, &buf, cursor);
            }
            14 => {
                // Ctrl-N: History next
                history_next(sh, &mut buf, &mut cursor, &mut hist_idx, &saved_draft);
                redraw(&mut stderr, &prompt, &buf, cursor);
            }
            18 => {
                // Ctrl-R: Incremental reverse history search
                if let Some(found) = reverse_i_search(&mut stdin_lock, &mut stderr, sh) {
                    buf = found;
                    cursor = buf.len();
                }
                redraw(&mut stderr, &prompt, &buf, cursor);
            }
            0x7f | 0x08 => {
                // Backspace
                if cursor > 0 {
                    let prev = prev_char_boundary(&buf, cursor);
                    buf.drain(prev..cursor);
                    cursor = prev;
                    redraw(&mut stderr, &prompt, &buf, cursor);
                }
            }
            b'\t' => {
                let res = complete_line(&buf, cursor, sh);
                if res.candidates.len() == 1 {
                    let cand = &res.candidates[0].text;
                    let mut insert = cand.clone();
                    if !insert.ends_with('/') {
                        insert.push(' ');
                    }
                    buf.replace_range(res.replace_start..cursor, &insert);
                    cursor = res.replace_start + insert.len();
                    last_was_tab = false;
                    redraw(&mut stderr, &prompt, &buf, cursor);
                } else if res.candidates.len() > 1 {
                    let cur_tok = &buf[res.replace_start..cursor];
                    if res.common_prefix.len() > cur_tok.len() {
                        buf.replace_range(res.replace_start..cursor, &res.common_prefix);
                        cursor = res.replace_start + res.common_prefix.len();
                        last_was_tab = true;
                        redraw(&mut stderr, &prompt, &buf, cursor);
                    } else if last_was_tab || cur_tok.starts_with('-') {
                        let _ = write!(stderr, "\r\n");
                        let max_show = res.candidates.len().min(30);
                        for c in &res.candidates[..max_show] {
                            if c.desc.is_empty() {
                                let _ = write!(stderr, "  {}\r\n", c.text);
                            } else {
                                let _ = write!(
                                    stderr,
                                    "  \x1b[1;36m{:<24}\x1b[0m \x1b[2m{}\x1b[0m\r\n",
                                    c.text, c.desc
                                );
                            }
                        }
                        if res.candidates.len() > max_show {
                            let _ = write!(
                                stderr,
                                "  ... ({} more)\r\n",
                                res.candidates.len() - max_show
                            );
                        }
                        redraw(&mut stderr, &prompt, &buf, cursor);
                    } else {
                        last_was_tab = true;
                    }
                }
            }
            0x1b => {
                // Escape sequence (arrows, Home/End, Delete, Alt-b/Alt-f)
                let Some(b1) = read_byte(&mut stdin_lock) else {
                    continue;
                };
                match b1 {
                    b'[' => {
                        let Some(b2) = read_byte(&mut stdin_lock) else {
                            continue;
                        };
                        match b2 {
                            b'A' => {
                                history_prev(
                                    sh,
                                    &mut buf,
                                    &mut cursor,
                                    &mut hist_idx,
                                    &mut saved_draft,
                                );
                            }
                            b'B' => {
                                history_next(sh, &mut buf, &mut cursor, &mut hist_idx, &saved_draft);
                            }
                            b'C' => cursor = next_char_boundary(&buf, cursor),
                            b'D' => cursor = prev_char_boundary(&buf, cursor),
                            b'H' => cursor = 0,
                            b'F' => cursor = buf.len(),
                            b'3' => {
                                // Delete (\x1b[3~)
                                let _ = read_byte(&mut stdin_lock);
                                if cursor < buf.len() {
                                    let next = next_char_boundary(&buf, cursor);
                                    buf.drain(cursor..next);
                                }
                            }
                            b'1' => {
                                // Ctrl-Left / Ctrl-Right (\x1b[1;5D / \x1b[1;5C) or Home (\x1b[1~)
                                if let Some(b3) = read_byte(&mut stdin_lock) {
                                    if b3 == b'~' {
                                        cursor = 0;
                                    } else if b3 == b';' {
                                        let _ = read_byte(&mut stdin_lock);
                                        if let Some(dir) = read_byte(&mut stdin_lock) {
                                            if dir == b'D' {
                                                cursor = word_left(&buf, cursor);
                                            } else if dir == b'C' {
                                                cursor = word_right(&buf, cursor);
                                            }
                                        }
                                    }
                                }
                            }
                            b'4' => {
                                let _ = read_byte(&mut stdin_lock);
                                cursor = buf.len();
                            }
                            _ => {}
                        }
                        redraw(&mut stderr, &prompt, &buf, cursor);
                    }
                    b'b' | b'B' => {
                        cursor = word_left(&buf, cursor);
                        redraw(&mut stderr, &prompt, &buf, cursor);
                    }
                    b'f' | b'F' => {
                        cursor = word_right(&buf, cursor);
                        redraw(&mut stderr, &prompt, &buf, cursor);
                    }
                    _ => {}
                }
            }
            c if c >= 0x20 => {
                // UTF-8 multi-byte character assembly
                let expected_len = if c < 0x80 {
                    1
                } else if c & 0xE0 == 0xC0 {
                    2
                } else if c & 0xF0 == 0xE0 {
                    3
                } else if c & 0xF8 == 0xF0 {
                    4
                } else {
                    1
                };
                let mut utf8_bytes = vec![c];
                for _ in 1..expected_len {
                    if let Some(nb) = read_byte(&mut stdin_lock) {
                        utf8_bytes.push(nb);
                    }
                }
                if let Ok(s) = std::str::from_utf8(&utf8_bytes) {
                    buf.insert_str(cursor, s);
                    cursor += s.len();
                    redraw(&mut stderr, &prompt, &buf, cursor);
                }
            }
            _ => {}
        }
    }

    ReadOutcome::Eof
}

fn history_prev(
    sh: &Shell,
    buf: &mut String,
    cursor: &mut usize,
    hist_idx: &mut Option<usize>,
    saved_draft: &mut String,
) {
    if sh.history.is_empty() {
        return;
    }
    let next_idx = match *hist_idx {
        None => {
            *saved_draft = buf.clone();
            sh.history.len() - 1
        }
        Some(0) => 0,
        Some(i) => i - 1,
    };
    *hist_idx = Some(next_idx);
    *buf = sh.history[next_idx].clone();
    *cursor = buf.len();
}

fn history_next(
    sh: &Shell,
    buf: &mut String,
    cursor: &mut usize,
    hist_idx: &mut Option<usize>,
    saved_draft: &str,
) {
    let Some(i) = *hist_idx else {
        return;
    };
    if i + 1 < sh.history.len() {
        *hist_idx = Some(i + 1);
        *buf = sh.history[i + 1].clone();
    } else {
        *hist_idx = None;
        *buf = saved_draft.to_string();
    }
    *cursor = buf.len();
}

fn reverse_i_search(
    stdin: &mut io::StdinLock<'_>,
    out: &mut impl Write,
    sh: &Shell,
) -> Option<String> {
    let mut query = String::new();
    let mut skip = 0usize;

    loop {
        let matched = sh
            .history
            .iter()
            .rev()
            .filter(|h| query.is_empty() || h.contains(&query))
            .nth(skip);
        let disp = matched.map(String::as_str).unwrap_or("");
        let _ = write!(out, "\r\x1b[K(reverse-i-search)`{query}': {disp}");
        let _ = out.flush();

        let Some(b) = read_byte(stdin) else {
            return None;
        };
        match b {
            b'\r' | b'\n' => return matched.cloned(),
            0x1b | 7 | 3 => return None, // Esc / Ctrl-G / Ctrl-C
            18 => {
                // Ctrl-R again -> older match
                skip += 1;
            }
            0x7f | 0x08 => {
                query.pop();
                skip = 0;
            }
            c if c >= 0x20 && c < 0x7f => {
                query.push(c as char);
                skip = 0;
            }
            _ => {}
        }
    }
}
