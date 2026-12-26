//! `rustee` — ROBUST Minimal Console Text Editor (Pure Rust, zero external TUI dependencies).

pub mod buffer;

use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::{self, Read, Write};
use std::os::unix::io::AsRawFd;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};

use buffer::EditorBuffer;
use robust_core::char_display_width;
use robust_core::term::{RawModeGuard, term_size_fd};

static RESIZED: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_winch(_sig: libc::c_int) {
    RESIZED.store(true, Ordering::SeqCst);
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Key {
    Char(char),
    Ctrl(u8), // b'a'..=b'z'
    Alt(char),
    Enter,
    Tab,
    Backspace,
    Delete,
    Esc,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Resize,
}

fn print_help() {
    println!("usage: rustee [+line] [-r | --readonly] [-n | --linenum] [-t width] [--help] [--version] [file]");
    println!();
    println!("ROBUST Minimal Console Text Editor (inspired by FreeBSD ee)");
    println!();
    println!("Options:");
    println!("  +line             Start with cursor on line number (1-based)");
    println!("  -r, --readonly    Open file in read-only mode");
    println!("  -n, --linenum     Show line numbers on the left gutter");
    println!("  -t <width>        Set tab display width (1..=16, default: 4)");
    println!("  --help            Display this help message");
    println!("  --version         Display version");
    println!();
    println!("Keybindings:");
    println!("  Ctrl-S / Ctrl-O   Save file");
    println!("  Ctrl-X / Ctrl-Q   Exit (prompts if modified)");
    println!("  Ctrl-F / Ctrl-W   Find text      Ctrl-N  Find next");
    println!("  Ctrl-R            Find & replace (y/n/a/q)");
    println!("  Ctrl-G            Go to line number");
    println!("  Ctrl-K            Cut line       Ctrl-Y  Paste (yank)");
    println!("  Ctrl-U            Undo           Ctrl-P  Toggle Markdown preview");
    println!("  Alt-N             Toggle line numbers    Ctrl-L  Redraw");
    println!("  Ctrl-A / Home     Line start     Ctrl-E / End  Line end");
}

fn read_byte(tty: &mut impl Read) -> Option<u8> {
    let mut b = [0u8; 1];
    loop {
        match tty.read(&mut b) {
            Ok(0) => return None,
            Ok(_) => return Some(b[0]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                if RESIZED.load(Ordering::SeqCst) {
                    return None;
                }
                continue;
            }
            Err(_) => return None,
        }
    }
}

fn read_key(tty: &mut impl Read) -> Option<Key> {
    if RESIZED.swap(false, Ordering::SeqCst) {
        return Some(Key::Resize);
    }
    let first = match read_byte(tty) {
        Some(b) => b,
        None => {
            if RESIZED.swap(false, Ordering::SeqCst) {
                return Some(Key::Resize);
            }
            return None;
        }
    };

    match first {
        b'\r' | b'\n' => Some(Key::Enter),
        b'\t' => Some(Key::Tab),
        0x7f | 0x08 => Some(Key::Backspace),
        0x1b => {
            // Check for CSI / SS3 / Alt sequence with non-blocking peek via poll
            let mut seq = [0u8; 8];
            let mut n = 0;
            // Read second byte if available quickly; fallback to bare Esc
            if let Some(b1) = read_byte_timeout(tty, 25) {
                seq[0] = b1;
                n = 1;
                if b1 == b'[' || b1 == b'O' {
                    while n < seq.len() {
                        let Some(bx) = read_byte_timeout(tty, 25) else {
                            break;
                        };
                        seq[n] = bx;
                        n += 1;
                        if bx.is_ascii_alphabetic() || bx == b'~' {
                            break;
                        }
                    }
                }
            }
            if n == 0 {
                return Some(Key::Esc);
            }
            match &seq[..n] {
                b"[A" | b"OA" => Some(Key::Up),
                b"[B" | b"OB" => Some(Key::Down),
                b"[C" | b"OC" => Some(Key::Right),
                b"[D" | b"OD" => Some(Key::Left),
                b"[H" | b"OH" | b"[1~" | b"[7~" => Some(Key::Home),
                b"[F" | b"OF" | b"[4~" | b"[8~" => Some(Key::End),
                b"[3~" => Some(Key::Delete),
                b"[5~" => Some(Key::PageUp),
                b"[6~" => Some(Key::PageDown),
                [c] if c.is_ascii_alphabetic() => Some(Key::Alt((*c as char).to_ascii_lowercase())),
                _ => Some(Key::Esc),
            }
        }
        1..=26 => Some(Key::Ctrl(b'a' + (first - 1))),
        b if b >= 0x20 => {
            // Decode UTF-8 multi-byte character
            let need = if b < 0x80 {
                1
            } else if b & 0xE0 == 0xC0 {
                2
            } else if b & 0xF0 == 0xE0 {
                3
            } else if b & 0xF8 == 0xF0 {
                4
            } else {
                1
            };
            let mut bytes = [0u8; 4];
            bytes[0] = b;
            for slot in bytes.iter_mut().take(need).skip(1) {
                *slot = read_byte(tty)?;
            }
            let s = std::str::from_utf8(&bytes[..need]).ok()?;
            s.chars().next().map(Key::Char)
        }
        _ => Some(Key::Esc),
    }
}

fn read_byte_timeout(tty: &mut impl Read, timeout_ms: i32) -> Option<u8> {
    let mut pfd = libc::pollfd {
        fd: libc::STDIN_FILENO,
        events: libc::POLLIN,
        revents: 0,
    };
    let rc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
    if rc > 0 && (pfd.revents & libc::POLLIN) != 0 {
        read_byte(tty)
    } else {
        None
    }
}

struct EditorUi {
    buf: EditorBuffer,
    show_linenum: bool,
    row_offset: usize,
    col_offset: usize,
    status_msg: String,
    preview_mode: bool,
    preview_scroll: usize,
}

impl EditorUi {
    fn gutter_width(&self) -> usize {
        if !self.show_linenum {
            return 0;
        }
        let digits = self.buf.lines.len().max(1).to_string().len().max(3);
        digits + 3 // "  1 │ "
    }

    fn adjust_scroll(&mut self, text_rows: usize, text_cols: usize) {
        if self.buf.row < self.row_offset {
            self.row_offset = self.buf.row;
        } else if self.buf.row >= self.row_offset + text_rows {
            self.row_offset = self.buf.row + 1 - text_rows;
        }
        let disp_x = self.buf.display_col(self.buf.row, self.buf.col);
        if disp_x < self.col_offset {
            self.col_offset = disp_x;
        } else if text_cols > 0 && disp_x >= self.col_offset + text_cols {
            self.col_offset = disp_x + 1 - text_cols;
        }
    }

    fn render_line_slice(&self, line: &str, col_offset: usize, max_cols: usize) -> String {
        let mut out = String::new();
        let mut x = 0usize;
        let mut drawn = 0usize;
        let tw = self.buf.tab_width;

        for c in line.chars() {
            if c == '\t' {
                let step = tw - (x % tw);
                for _ in 0..step {
                    if x >= col_offset && drawn < max_cols {
                        out.push(' ');
                        drawn += 1;
                    }
                    x += 1;
                }
            } else {
                let w = char_display_width(c);
                if x + w > col_offset {
                    if x < col_offset {
                        // Wide char straddling left edge
                        if drawn < max_cols {
                            out.push(' ');
                            drawn += 1;
                        }
                    } else if drawn + w <= max_cols {
                        out.push(c);
                        drawn += w;
                    } else {
                        break;
                    }
                }
                x += w;
            }
            if drawn >= max_cols {
                break;
            }
        }
        out
    }

    fn draw(&mut self, out: &mut impl Write, rows: usize, cols: usize, prompt: Option<&str>) {
        let text_rows = rows.saturating_sub(2).max(1);

        let _ = write!(out, "\x1b[?2026h\x1b[?25l\x1b[H");

        if self.preview_mode {
            let src = self.buf.serialize();
            let rendered = cmd_less::markdown::render_markdown(&src, cols.max(20));
            let max_scroll = rendered.len().saturating_sub(text_rows);
            if self.preview_scroll > max_scroll {
                self.preview_scroll = max_scroll;
            }
            for r in 0..text_rows {
                let _ = write!(out, "\x1b[{};1H", r + 1);
                if let Some(line) = rendered.get(self.preview_scroll + r) {
                    let _ = write!(out, "{line}\x1b[0m\x1b[K");
                } else {
                    let _ = write!(out, "\x1b[90m~\x1b[0m\x1b[K");
                }
            }
            let fname = self
                .buf
                .path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "[No Name]".to_string());
            let left = format!(" [rustee: Markdown Preview] {fname}");
            let right = format!(
                "Line {}/{} ",
                (self.preview_scroll + 1).min(rendered.len().max(1)),
                rendered.len().max(1)
            );
            draw_status_bar(out, rows.saturating_sub(1), cols, &left, &right);
            let _ = write!(
                out,
                "\x1b[{rows};1H\x1b[2K ^P / q / Esc: Back to Editor   Up/Down/PgUp/PgDn: Scroll\x1b[?2026l"
            );
            let _ = out.flush();
            return;
        }

        let gutter = self.gutter_width();
        let text_cols = cols.saturating_sub(gutter).max(1);
        self.adjust_scroll(text_rows, text_cols);

        let num_digits = gutter.saturating_sub(3);
        for r in 0..text_rows {
            let _ = write!(out, "\x1b[{};1H", r + 1);
            let file_row = self.row_offset + r;
            if file_row < self.buf.lines.len() {
                if self.show_linenum {
                    let _ = write!(out, "\x1b[90m{:>w$} │ \x1b[0m", file_row + 1, w = num_digits);
                }
                let slice =
                    self.render_line_slice(&self.buf.lines[file_row], self.col_offset, text_cols);
                let _ = write!(out, "{slice}\x1b[K");
            } else if self.show_linenum {
                let _ = write!(out, "\x1b[90m{:>w$} │ ~\x1b[0m\x1b[K", "", w = num_digits);
            } else {
                let _ = write!(out, "\x1b[90m~\x1b[0m\x1b[K");
            }
        }

        // Status bar (row = rows - 1)
        let fname = self
            .buf
            .path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "[No Name]".to_string());
        let mod_flag = if self.buf.modified { " [+]" } else { "" };
        let ro_flag = if self.buf.readonly { " [RO]" } else { "" };
        let eol = if self.buf.crlf { "CRLF" } else { "LF" };
        let left = format!(" [rustee] {fname}{mod_flag}{ro_flag} ({eol}, UTF-8)");
        let disp_col = self.buf.display_col(self.buf.row, self.buf.col) + 1;
        let right = format!(
            "Ln {}/{}, Col {} ",
            self.buf.row + 1,
            self.buf.lines.len(),
            disp_col
        );
        draw_status_bar(out, rows.saturating_sub(1), cols, &left, &right);

        // Guide / message / prompt line (row = rows)
        let _ = write!(out, "\x1b[{rows};1H\x1b[2K");
        if let Some(p) = prompt {
            let _ = write!(out, "{p}");
        } else if !self.status_msg.is_empty() {
            let _ = write!(out, " {}", self.status_msg);
        } else {
            let guide = " ^S Save  ^X Exit  ^F Find  ^R Replace  ^G Goto  ^K Cut  ^Y Paste  ^U Undo  ^P MD";
            let truncated: String = guide.chars().take(cols).collect();
            let _ = write!(out, "{truncated}");
        }

        // Position cursor
        if let Some(p) = prompt {
            let px = robust_core::str_display_width(p) + 1;
            let _ = write!(out, "\x1b[{rows};{px}H\x1b[?25h\x1b[?2026l");
        } else {
            let cy = (self.buf.row - self.row_offset) + 1;
            let cx = gutter + (self.buf.display_col(self.buf.row, self.buf.col) - self.col_offset) + 1;
            let _ = write!(out, "\x1b[{cy};{cx}H\x1b[?25h\x1b[?2026l");
        }
        let _ = out.flush();
    }

    fn prompt_string(
        &mut self,
        tty: &mut impl Read,
        out: &mut impl Write,
        label: &str,
        initial: &str,
    ) -> Option<String> {
        let mut input = initial.to_string();
        loop {
            let (rows, cols) = term_size_fd(libc::STDOUT_FILENO).unwrap_or((24, 80));
            let line = format!(" {label}{input}");
            self.draw(out, rows, cols, Some(&line));
            match read_key(tty)? {
                Key::Enter => return Some(input),
                Key::Esc | Key::Ctrl(b'c') | Key::Ctrl(b'g') => return None,
                Key::Backspace => {
                    input.pop();
                }
                Key::Char(c) => input.push(c),
                Key::Resize => {}
                _ => {}
            }
        }
    }

    fn do_save(&mut self, tty: &mut impl Read, out: &mut impl Write) -> bool {
        if self.buf.readonly {
            self.status_msg = "Read-only buffer (cannot save)".to_string();
            return false;
        }
        let target = if let Some(ref p) = self.buf.path {
            p.clone()
        } else {
            match self.prompt_string(tty, out, "Save as: ", "") {
                Some(s) if !s.trim().is_empty() => PathBuf::from(s.trim()),
                _ => {
                    self.status_msg = "Save cancelled".to_string();
                    return false;
                }
            }
        };
        match self.buf.save_to(&target) {
            Ok(bytes) => {
                self.status_msg = format!("Wrote {bytes} bytes to {}", target.display());
                true
            }
            Err(e) => {
                self.status_msg = format!("Save failed: {e}");
                false
            }
        }
    }

    fn do_replace(&mut self, tty: &mut impl Read, out: &mut impl Write) {
        if self.buf.readonly {
            self.status_msg = "Read-only buffer".to_string();
            return;
        }
        let Some(from) = self.prompt_string(tty, out, "Replace: ", &self.buf.last_search.clone()) else {
            self.status_msg = "Cancelled".to_string();
            return;
        };
        if from.is_empty() {
            return;
        }
        let Some(to) = self.prompt_string(tty, out, &format!("Replace '{from}' with: "), "") else {
            self.status_msg = "Cancelled".to_string();
            return;
        };

        let mut replaced = 0usize;
        if !self.buf.find_next(&from) {
            self.status_msg = format!("Not found: {from}");
            return;
        }
        loop {
            let (rows, cols) = term_size_fd(libc::STDOUT_FILENO).unwrap_or((24, 80));
            self.draw(
                out,
                rows,
                cols,
                Some(" Replace? (y)es / (n)o / (a)ll / (q)uit: "),
            );
            match read_key(tty) {
                Some(Key::Char('y' | 'Y')) => {
                    if self.buf.replace_at_cursor(&from, &to) {
                        replaced += 1;
                    }
                    if !self.buf.find_next(&from) {
                        break;
                    }
                }
                Some(Key::Char('n' | 'N')) => {
                    if !self.buf.find_next(&from) {
                        break;
                    }
                }
                Some(Key::Char('a' | 'A')) => {
                    replaced += self.buf.replace_all(&from, &to);
                    break;
                }
                Some(Key::Char('q' | 'Q')) | Some(Key::Esc) | None => break,
                _ => {}
            }
        }
        self.status_msg = format!("Replaced {replaced} occurrence(s)");
    }
}

fn draw_status_bar(out: &mut impl Write, row: usize, cols: usize, left: &str, right: &str) {
    let lw = robust_core::str_display_width(left);
    let rw = robust_core::str_display_width(right);
    let _ = write!(out, "\x1b[{row};1H\x1b[7m");
    if lw + rw <= cols {
        let pad = cols - lw - rw;
        let _ = write!(out, "{left}{:pad$}{right}", "");
    } else {
        let mut w = 0;
        for c in left.chars() {
            let cw = char_display_width(c);
            if w + cw > cols {
                break;
            }
            let _ = write!(out, "{c}");
            w += cw;
        }
        if w < cols {
            let _ = write!(out, "{:pad$}", "", pad = cols - w);
        }
    }
    let _ = write!(out, "\x1b[0m");
}

pub fn run(args: &[OsString]) -> ExitCode {
    let mut readonly = false;
    let mut show_linenum = false;
    let mut tab_width = 4usize;
    let mut start_line: Option<usize> = None;
    let mut file_path: Option<PathBuf> = None;

    let mut i = 0;
    let mut end_opts = false;
    while i < args.len() {
        let s = args[i].to_string_lossy();
        if !end_opts {
            if s == "--" {
                end_opts = true;
                i += 1;
                continue;
            }
            if s == "--help" {
                print_help();
                return ExitCode::SUCCESS;
            }
            if s == "--version" {
                println!("rustee (ROBUST) {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            if s == "-r" || s == "--readonly" {
                readonly = true;
                i += 1;
                continue;
            }
            if s == "-n" || s == "--linenum" {
                show_linenum = true;
                i += 1;
                continue;
            }
            if s == "-t" {
                i += 1;
                if i >= args.len() {
                    eprintln!("rustee: option requires an argument -- t");
                    return ExitCode::FAILURE;
                }
                match args[i].to_string_lossy().parse::<usize>() {
                    Ok(w) if (1..=16).contains(&w) => tab_width = w,
                    _ => {
                        eprintln!("rustee: invalid tab width (expected 1..=16)");
                        return ExitCode::FAILURE;
                    }
                }
                i += 1;
                continue;
            }
            if let Some(num) = s.strip_prefix('+') {
                if let Ok(n) = num.parse::<usize>() {
                    start_line = Some(n.max(1));
                    i += 1;
                    continue;
                }
            }
            if s.starts_with('-') && s.len() > 1 {
                eprintln!("rustee: illegal option -- {}", s.chars().nth(1).unwrap_or('?'));
                eprintln!("usage: rustee [+line] [-r | --readonly] [-n | --linenum] [-t width] [--help] [file]");
                return ExitCode::FAILURE;
            }
        }
        if file_path.is_none() {
            file_path = Some(PathBuf::from(&args[i]));
        }
        i += 1;
    }

    let (mut buf, init_msg) = match file_path {
        Some(p) => match EditorBuffer::open(p, readonly, tab_width) {
            Ok(pair) => pair,
            Err(e) => {
                eprintln!("rustee: {e}");
                return ExitCode::FAILURE;
            }
        },
        None => (EditorBuffer::new(readonly, tab_width), None),
    };

    if let Some(ln) = start_line {
        buf.goto_line(ln);
    }

    let mut tty = match OpenOptions::new().read(true).open("/dev/tty") {
        Ok(f) => f,
        Err(_) => {
            eprintln!("rustee: standard input/output must be a terminal");
            return ExitCode::FAILURE;
        }
    };
    let Some(_raw_guard) = RawModeGuard::enter_raw(tty.as_raw_fd()) else {
        eprintln!("rustee: failed to enable raw terminal mode");
        return ExitCode::FAILURE;
    };

    unsafe {
        libc::signal(
            libc::SIGWINCH,
            handle_winch as *const () as libc::sighandler_t,
        );
    }

    let mut ui = EditorUi {
        buf,
        show_linenum,
        row_offset: 0,
        col_offset: 0,
        status_msg: init_msg.unwrap_or_default(),
        preview_mode: false,
        preview_scroll: 0,
    };

    let stdout = io::stdout();
    let mut out = stdout.lock();
    let _ = write!(out, "\x1b[?1049h\x1b[2J\x1b[H");
    let _ = out.flush();

    loop {
        let (rows, cols) = term_size_fd(libc::STDOUT_FILENO).unwrap_or((24, 80));
        let text_rows = rows.saturating_sub(2).max(1);
        ui.draw(&mut out, rows, cols, None);

        let Some(key) = read_key(&mut tty) else {
            break;
        };

        if ui.preview_mode {
            match key {
                Key::Ctrl(b'p') | Key::Char('q') | Key::Esc => ui.preview_mode = false,
                Key::Up | Key::Char('k') => {
                    ui.preview_scroll = ui.preview_scroll.saturating_sub(1);
                }
                Key::Down | Key::Char('j') | Key::Enter => {
                    ui.preview_scroll += 1;
                }
                Key::PageUp | Key::Char('b') => {
                    ui.preview_scroll = ui.preview_scroll.saturating_sub(text_rows);
                }
                Key::PageDown | Key::Char(' ') => {
                    ui.preview_scroll += text_rows;
                }
                Key::Ctrl(b'x') | Key::Ctrl(b'q') => {
                    ui.preview_mode = false;
                }
                _ => {}
            }
            continue;
        }

        ui.status_msg.clear();

        match key {
            Key::Resize | Key::Ctrl(b'l') => {}
            Key::Up => ui.buf.move_up(),
            Key::Down => ui.buf.move_down(),
            Key::Left => ui.buf.move_left(),
            Key::Right => ui.buf.move_right(),
            Key::Home | Key::Ctrl(b'a') => ui.buf.move_home(),
            Key::End | Key::Ctrl(b'e') => ui.buf.move_end(),
            Key::PageUp => ui.buf.page_up(text_rows),
            Key::PageDown => ui.buf.page_down(text_rows),
            Key::Char(c) => {
                if !ui.buf.insert_char(c) {
                    ui.status_msg = "Read-only buffer".to_string();
                }
            }
            Key::Tab => {
                if !ui.buf.insert_char('\t') {
                    ui.status_msg = "Read-only buffer".to_string();
                }
            }
            Key::Enter => {
                if !ui.buf.insert_newline() {
                    ui.status_msg = "Read-only buffer".to_string();
                }
            }
            Key::Backspace => {
                if !ui.buf.backspace() && ui.buf.readonly {
                    ui.status_msg = "Read-only buffer".to_string();
                }
            }
            Key::Delete | Key::Ctrl(b'd') => {
                if !ui.buf.delete_char() && ui.buf.readonly {
                    ui.status_msg = "Read-only buffer".to_string();
                }
            }
            Key::Ctrl(b'k') => {
                if !ui.buf.cut_line() {
                    ui.status_msg = "Read-only buffer".to_string();
                } else {
                    ui.status_msg = format!("Cut ({} line(s) in buffer)", ui.buf.cut_buf.len());
                }
            }
            Key::Ctrl(b'y') => {
                if !ui.buf.paste_lines() {
                    ui.status_msg = if ui.buf.readonly {
                        "Read-only buffer".to_string()
                    } else {
                        "Cut buffer is empty".to_string()
                    };
                }
            }
            Key::Ctrl(b'u') => {
                if ui.buf.undo() {
                    ui.status_msg = "Undo".to_string();
                } else {
                    ui.status_msg = "Nothing to undo".to_string();
                }
            }
            Key::Ctrl(b'p') => {
                ui.preview_mode = true;
                ui.preview_scroll = 0;
            }
            Key::Alt('n') => {
                ui.show_linenum = !ui.show_linenum;
            }
            Key::Ctrl(b'g') => {
                if let Some(s) = ui.prompt_string(&mut tty, &mut out, "Go to line: ", "") {
                    if let Ok(n) = s.trim().parse::<usize>() {
                        ui.buf.goto_line(n.max(1));
                    } else if !s.trim().is_empty() {
                        ui.status_msg = format!("Invalid line number: {s}");
                    }
                }
            }
            Key::Ctrl(b'f') | Key::Ctrl(b'w') => {
                let prev = ui.buf.last_search.clone();
                if let Some(q) = ui.prompt_string(&mut tty, &mut out, "Find: ", &prev) {
                    if !q.is_empty() && !ui.buf.find_next(&q) {
                        ui.status_msg = format!("Not found: {q}");
                    }
                }
            }
            Key::Ctrl(b'n') => {
                let q = ui.buf.last_search.clone();
                if q.is_empty() {
                    ui.status_msg = "No previous search (use ^F)".to_string();
                } else if !ui.buf.find_next(&q) {
                    ui.status_msg = format!("Not found: {q}");
                }
            }
            Key::Ctrl(b'r') => {
                ui.do_replace(&mut tty, &mut out);
            }
            Key::Ctrl(b's') | Key::Ctrl(b'o') => {
                ui.do_save(&mut tty, &mut out);
            }
            Key::Ctrl(b'x') | Key::Ctrl(b'q') => {
                if ui.buf.modified {
                    ui.draw(
                        &mut out,
                        rows,
                        cols,
                        Some(" Save modified buffer? (y)es / (n)o / (c)ancel: "),
                    );
                    match read_key(&mut tty) {
                        Some(Key::Char('y' | 'Y')) => {
                            if ui.do_save(&mut tty, &mut out) {
                                break;
                            }
                        }
                        Some(Key::Char('n' | 'N')) => break,
                        _ => ui.status_msg = "Exit cancelled".to_string(),
                    }
                } else {
                    break;
                }
            }
            Key::Esc => {
                ui.status_msg =
                    "^S Save ^X Exit ^F Find ^R Replace ^G Goto ^K Cut ^Y Paste ^U Undo ^P MD"
                        .to_string();
            }
            Key::Ctrl(b'z') => {
                // Intentionally unassigned to avoid confusion with shell job suspend
                ui.status_msg = "Use ^U for Undo (^Z is unassigned)".to_string();
            }
            _ => {}
        }
    }

    let _ = write!(out, "\x1b[?25h\x1b[?1049l");
    let _ = out.flush();
    ExitCode::SUCCESS
}
