//! `bsddialog` / `dialog` — ROBUST Pure-Rust FreeBSD-compatible TUI dialog utility.

pub mod parser;

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::io::{AsRawFd, FromRawFd};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use parser::{CommonOpts, DialogKind, DialogSpec, ListItem, OutputDest, ParseResult, Theme};
use robust_core::term::{RawModeGuard, term_size_fd};
use robust_core::{char_display_width, str_display_width};

static RESIZED: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_winch(_sig: libc::c_int) {
    RESIZED.store(true, Ordering::SeqCst);
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Key {
    Char(char),
    Enter,
    Tab,
    BackTab,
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

#[derive(Clone, Copy)]
struct BoxChars {
    tl: &'static str,
    tr: &'static str,
    bl: &'static str,
    br: &'static str,
    h: &'static str,
    v: &'static str,
    ml: &'static str,
    mr: &'static str,
}

const UNICODE_BOX: BoxChars = BoxChars {
    tl: "┌",
    tr: "┐",
    bl: "└",
    br: "┘",
    h: "─",
    v: "│",
    ml: "├",
    mr: "┤",
};

const ASCII_BOX: BoxChars = BoxChars {
    tl: "+",
    tr: "+",
    bl: "+",
    br: "+",
    h: "-",
    v: "|",
    ml: "+",
    mr: "+",
};

const NO_BOX: BoxChars = BoxChars {
    tl: " ",
    tr: " ",
    bl: " ",
    br: " ",
    h: " ",
    v: " ",
    ml: " ",
    mr: " ",
};

struct Palette {
    backdrop: &'static str,
    backtitle: &'static str,
    win_bg: &'static str,
    border: &'static str,
    title: &'static str,
    shadow: &'static str,
    btn_normal: &'static str,
    btn_focus: &'static str,
    item_normal: &'static str,
    item_focus: &'static str,
    input_bg: &'static str,
    bar_fill: &'static str,
    bar_empty: &'static str,
}

const COLOR_PALETTE: Palette = Palette {
    backdrop: "\x1b[44;37m",
    backtitle: "\x1b[44;1;37m",
    win_bg: "\x1b[47;30m",
    border: "\x1b[47;30m",
    title: "\x1b[47;1;34m",
    shadow: "\x1b[40;90m",
    btn_normal: "\x1b[47;30m",
    btn_focus: "\x1b[44;1;37m",
    item_normal: "\x1b[47;30m",
    item_focus: "\x1b[44;1;37m",
    input_bg: "\x1b[46;30m",
    bar_fill: "\x1b[44;1;37m",
    bar_empty: "\x1b[47;30m",
};

const BW_PALETTE: Palette = Palette {
    backdrop: "\x1b[0m",
    backtitle: "\x1b[1m",
    win_bg: "\x1b[0m",
    border: "\x1b[0m",
    title: "\x1b[1m",
    shadow: "\x1b[0m",
    btn_normal: "\x1b[0m",
    btn_focus: "\x1b[7;1m",
    item_normal: "\x1b[0m",
    item_focus: "\x1b[7m",
    input_bg: "\x1b[4m",
    bar_fill: "\x1b[7m",
    bar_empty: "\x1b[0m",
};

fn palette(theme: Theme) -> &'static Palette {
    match theme {
        Theme::Color => &COLOR_PALETTE,
        Theme::BlackWhite => &BW_PALETTE,
    }
}

fn box_chars(opts: &CommonOpts) -> BoxChars {
    if opts.no_lines {
        NO_BOX
    } else if opts.ascii_lines {
        ASCII_BOX
    } else {
        UNICODE_BOX
    }
}

fn print_help() {
    println!("usage: bsddialog --help | --version | --print-maxsize");
    println!("       bsddialog [--<opt>] --<dialog> <text> <rows> <cols> [<arg>] [--<opt>]");
    println!("       bsddialog ... --<dialog1> ... [--and-dialog --<dialog2> ...] ...");
    println!();
    println!("ROBUST FreeBSD-compatible bsddialog / dialog TUI utility");
    println!();
    println!("Options:");
    println!("  --title <title>          Dialog window title");
    println!("  --backtitle <title>      Background top title");
    println!("  --hline <string>         Bottom border hint text");
    println!("  --ok-label <label>       Override OK button label");
    println!("  --cancel-label <label>   Override Cancel button label");
    println!("  --yes-label <label>      Override Yes button label");
    println!("  --no-label <label>       Override No button label");
    println!("  --exit-label <label>     Override Exit button label");
    println!("  --default-no             Default focus on No/Cancel button");
    println!("  --default-item <tag>     Pre-select menu/list item by tag");
    println!("  --disable-esc            Ignore Esc key");
    println!("  --no-cancel              Hide Cancel button");
    println!("  --no-ok                  Hide OK button");
    println!("  --no-shadow              Disable drop shadow");
    println!("  --ascii-lines            Use ASCII box borders (+ - |)");
    println!("  --no-lines               Hide box borders");
    println!("  --insecure               Show '*' in --passwordbox");
    println!("  --stdout / --stderr      Output destination (default: stderr)");
    println!("  --output-fd <fd>         Write result to file descriptor");
    println!("  --separate-output        Output checklist items one per line");
    println!("  --quoted / --single-quoted  Quote output items");
    println!("  --theme 3d|blackwhite    Color or monochrome theme");
    println!("  --sleep <secs>           Wait seconds before closing");
    println!("  --clear                  Clear screen on exit");
    println!("  --normal-screen          Do not use alternate screen buffer");
    println!();
    println!("Dialogs:");
    println!("  --msgbox <text> <rows> <cols>");
    println!("  --yesno <text> <rows> <cols>");
    println!("  --infobox <text> <rows> <cols>");
    println!("  --inputbox <text> <rows> <cols> [<init>]");
    println!("  --passwordbox <text> <rows> <cols> [<init>]");
    println!("  --menu <text> <rows> <cols> <menurows> <tag> <desc> ...");
    println!("  --radiolist <text> <rows> <cols> <menurows> <tag> <desc> <on|off> ...");
    println!("  --checklist <text> <rows> <cols> <menurows> <tag> <desc> <on|off> ...");
    println!("  --gauge <text> <rows> <cols> [<percent>]");
    println!("  --textbox <file> <rows> <cols>");
    println!("  --pause <text> <rows> <cols> <seconds>");
}

fn read_byte(tty: &mut File) -> Option<u8> {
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

fn read_byte_timeout(tty: &mut File, timeout_ms: i32) -> Option<u8> {
    let mut pfd = libc::pollfd {
        fd: tty.as_raw_fd(),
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

fn poll_key(tty: &mut File, timeout_ms: i32) -> Option<Key> {
    if RESIZED.swap(false, Ordering::SeqCst) {
        return Some(Key::Resize);
    }
    let first = if timeout_ms < 0 {
        match read_byte(tty) {
            Some(b) => b,
            None => {
                if RESIZED.swap(false, Ordering::SeqCst) {
                    return Some(Key::Resize);
                }
                return None;
            }
        }
    } else {
        match read_byte_timeout(tty, timeout_ms) {
            Some(b) => b,
            None => {
                if RESIZED.swap(false, Ordering::SeqCst) {
                    return Some(Key::Resize);
                }
                return None;
            }
        }
    };

    match first {
        b'\r' | b'\n' => Some(Key::Enter),
        b'\t' => Some(Key::Tab),
        0x7f | 0x08 => Some(Key::Backspace),
        0x1b => {
            let mut seq = [0u8; 10];
            let mut n = 0;
            if let Some(b1) = read_byte_timeout(tty, 25) {
                seq[0] = b1;
                n = 1;
                if b1 == b'[' || b1 == b'O' {
                    while n < seq.len() {
                        let Some(bx) = read_byte_timeout(tty, 20) else {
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
                b"[Z" => Some(Key::BackTab),
                b"[H" | b"OH" | b"[1~" | b"[7~" => Some(Key::Home),
                b"[F" | b"OF" | b"[4~" | b"[8~" => Some(Key::End),
                b"[3~" => Some(Key::Delete),
                b"[5~" => Some(Key::PageUp),
                b"[6~" => Some(Key::PageDown),
                _ => Some(Key::Esc),
            }
        }
        b if b >= 0x20 => {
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
        _ => None,
    }
}

/// Truncate `s` to fit within `max_cols` display columns.
pub fn truncate_width(s: &str, max_cols: usize) -> String {
    let mut out = String::new();
    let mut w = 0;
    for c in s.chars() {
        let cw = char_display_width(c);
        if w + cw > max_cols {
            break;
        }
        out.push(c);
        w += cw;
    }
    out
}

/// Wrap `text` (preserving explicit `\n` and `\n` escape sequences) to `max_cols`.
pub fn wrap_text(text: &str, max_cols: usize) -> Vec<String> {
    let max_cols = max_cols.max(1);
    let expanded = text.replace("\\n", "\n");
    let mut result = Vec::new();
    for raw_line in expanded.split('\n') {
        if raw_line.is_empty() {
            result.push(String::new());
            continue;
        }
        let mut cur = String::new();
        let mut cur_w = 0usize;
        for c in raw_line.chars() {
            let cw = char_display_width(c);
            if cur_w + cw > max_cols && !cur.is_empty() {
                result.push(cur);
                cur = String::new();
                cur_w = 0;
            }
            cur.push(c);
            cur_w += cw;
        }
        result.push(cur);
    }
    if result.is_empty() {
        result.push(String::new());
    }
    result
}

/// Compute dialog `(height, width)` from user-specified `(req_rows, req_cols)` and content hints.
pub fn compute_dimensions(
    term_rows: usize,
    term_cols: usize,
    req_rows: i32,
    req_cols: i32,
    min_h: usize,
    min_w: usize,
    backtitle: bool,
) -> (usize, usize) {
    let max_h = term_rows.saturating_sub(if backtitle { 4 } else { 2 }).max(5);
    let max_w = term_cols.saturating_sub(4).max(20);

    let h = if req_rows < 0 {
        max_h
    } else if req_rows == 0 {
        min_h.clamp(5, max_h)
    } else {
        (req_rows as usize).clamp(5, max_h)
    };

    let w = if req_cols < 0 {
        max_w
    } else if req_cols == 0 {
        min_w.clamp(24, max_w)
    } else {
        (req_cols as usize).clamp(20, max_w)
    };

    (h, w)
}

fn draw_backdrop(out: &mut impl Write, rows: usize, cols: usize, opts: &CommonOpts) {
    let pal = palette(opts.theme);
    let _ = write!(out, "\x1b[?2026h\x1b[?25l");
    for r in 1..=rows {
        let _ = write!(out, "\x1b[{r};1H{}{:cols$}", pal.backdrop, "");
    }
    if let Some(ref bt) = opts.backtitle {
        let trunc = truncate_width(bt, cols.saturating_sub(2));
        let _ = write!(out, "\x1b[1;2H{}{trunc}", pal.backtitle);
        let bc = box_chars(opts);
        if cols > 2 {
            let _ = write!(
                out,
                "\x1b[2;2H{}{}",
                pal.backtitle,
                bc.h.repeat(cols.saturating_sub(2))
            );
        }
    }
}

struct WindowGeom {
    top: usize,
    left: usize,
    height: usize,
    width: usize,
}

fn draw_window_frame(
    out: &mut impl Write,
    term_rows: usize,
    term_cols: usize,
    height: usize,
    width: usize,
    opts: &CommonOpts,
) -> WindowGeom {
    let pal = palette(opts.theme);
    let bc = box_chars(opts);
    let y_offset = if opts.backtitle.is_some() { 2 } else { 0 };
    let avail_h = term_rows.saturating_sub(y_offset);
    let top = y_offset + avail_h.saturating_sub(height) / 2 + 1;
    let left = term_cols.saturating_sub(width) / 2 + 1;
    let inner_w = width.saturating_sub(2);

    // Drop shadow
    if !opts.no_shadow && opts.theme == Theme::Color {
        for r in 1..=height {
            let sr = top + r;
            let sc = left + width;
            if sr <= term_rows && sc <= term_cols {
                let sw = 2.min(term_cols + 1 - sc);
                let _ = write!(out, "\x1b[{sr};{sc}H{}{:sw$}", pal.shadow, "");
            }
        }
        let sr = top + height;
        if sr <= term_rows && left + 2 <= term_cols {
            let sw = width.min(term_cols + 1 - (left + 2));
            let _ = write!(out, "\x1b[{sr};{}H{}{:sw$}", left + 2, pal.shadow, "");
        }
    }

    // Top border with optional title
    let _ = write!(out, "\x1b[{top};{left}H{}{}", pal.border, bc.tl);
    if let Some(ref title) = opts.title {
        let t_trunc = truncate_width(title, inner_w.saturating_sub(4));
        let label = format!(" {t_trunc} ");
        let lw = str_display_width(&label);
        let rem = inner_w.saturating_sub(lw);
        let dl = rem / 2;
        let dr = rem - dl;
        let _ = write!(
            out,
            "{}{}{}{}{}{}",
            bc.h.repeat(dl),
            pal.title,
            label,
            pal.border,
            bc.h.repeat(dr),
            bc.tr
        );
    } else {
        let _ = write!(out, "{}{}", bc.h.repeat(inner_w), bc.tr);
    }

    // Interior rows
    for r in 1..height.saturating_sub(1) {
        let _ = write!(
            out,
            "\x1b[{};{left}H{}{}{}{:inner_w$}{}{}",
            top + r,
            pal.border,
            bc.v,
            pal.win_bg,
            "",
            pal.border,
            bc.v
        );
    }

    // Bottom border with optional hline
    let bot = top + height.saturating_sub(1);
    let _ = write!(out, "\x1b[{bot};{left}H{}{}", pal.border, bc.bl);
    if let Some(ref hl) = opts.hline {
        let h_trunc = truncate_width(hl, inner_w.saturating_sub(4));
        let label = format!(" {h_trunc} ");
        let lw = str_display_width(&label);
        let rem = inner_w.saturating_sub(lw);
        let dl = rem / 2;
        let dr = rem - dl;
        let _ = write!(
            out,
            "{}{}{}{}",
            bc.h.repeat(dl),
            label,
            bc.h.repeat(dr),
            bc.br
        );
    } else {
        let _ = write!(out, "{}{}", bc.h.repeat(inner_w), bc.br);
    }

    WindowGeom {
        top,
        left,
        height,
        width,
    }
}

fn draw_buttons(
    out: &mut impl Write,
    g: &WindowGeom,
    opts: &CommonOpts,
    buttons: &[&str],
    focused: Option<usize>,
) {
    if buttons.is_empty() {
        return;
    }
    let pal = palette(opts.theme);
    let bc = box_chars(opts);
    let sep_row = g.top + g.height.saturating_sub(3);
    let btn_row = g.top + g.height.saturating_sub(2);
    let inner_w = g.width.saturating_sub(2);

    // Horizontal divider above buttons
    let _ = write!(
        out,
        "\x1b[{sep_row};{}H{}{}{}{}",
        g.left,
        pal.border,
        bc.ml,
        bc.h.repeat(inner_w),
        bc.mr
    );

    let formatted: Vec<String> = buttons.iter().map(|b| format!("< {b} >")).collect();
    let total_w: usize = formatted
        .iter()
        .map(|s| str_display_width(s))
        .sum::<usize>()
        + buttons.len().saturating_sub(1) * 3;
    let start_x = g.left + 1 + inner_w.saturating_sub(total_w) / 2;

    let mut x = start_x;
    for (idx, label) in formatted.iter().enumerate() {
        let style = if focused == Some(idx) {
            pal.btn_focus
        } else {
            pal.btn_normal
        };
        let _ = write!(out, "\x1b[{btn_row};{x}H{style}{label}{}", pal.win_bg);
        x += str_display_width(label) + 3;
    }
}

fn draw_text_lines(
    out: &mut impl Write,
    g: &WindowGeom,
    opts: &CommonOpts,
    lines: &[String],
    max_lines: usize,
) {
    let pal = palette(opts.theme);
    let content_w = g.width.saturating_sub(4);
    for (i, line) in lines.iter().take(max_lines).enumerate() {
        let r = g.top + 1 + i;
        let trunc = truncate_width(line, content_w);
        let _ = write!(out, "\x1b[{r};{}H{}{trunc}", g.left + 2, pal.win_bg);
    }
}

fn format_output_items(items: &[String], opts: &CommonOpts) -> String {
    let fmt_one = |s: &str| -> String {
        if opts.single_quoted {
            format!("'{}'", s.replace('\'', "'\\''"))
        } else if opts.quoted {
            format!("\"{}\"", s.replace('"', "\\\""))
        } else {
            s.to_string()
        }
    };
    if opts.separate_output {
        let mut out = items
            .iter()
            .map(|s| fmt_one(s))
            .collect::<Vec<_>>()
            .join("\n");
        if !out.is_empty() {
            out.push('\n');
        }
        out
    } else {
        items
            .iter()
            .map(|s| fmt_one(s))
            .collect::<Vec<_>>()
            .join(&opts.output_separator)
    }
}

fn write_result(dest: OutputDest, content: &str) {
    match dest {
        OutputDest::Stderr => {
            let mut err = io::stderr().lock();
            let _ = err.write_all(content.as_bytes());
            let _ = err.flush();
        }
        OutputDest::Stdout => {
            let mut out = io::stdout().lock();
            let _ = out.write_all(content.as_bytes());
            let _ = out.flush();
        }
        OutputDest::Fd(fd) => {
            // Avoid closing caller's fd by using libc::write directly
            let bytes = content.as_bytes();
            let mut written = 0;
            while written < bytes.len() {
                let n = unsafe {
                    libc::write(
                        fd,
                        bytes[written..].as_ptr() as *const libc::c_void,
                        bytes.len() - written,
                    )
                };
                if n <= 0 {
                    break;
                }
                written += n as usize;
            }
        }
    }
}

fn run_msgbox(spec: &DialogSpec, tty: &mut File, out: &mut impl Write) -> u8 {
    let opts = &spec.opts;
    loop {
        let (tr, tc) = term_size_fd(tty.as_raw_fd()).unwrap_or((24, 80));
        let max_text_w = tc.saturating_sub(10).max(20);
        let wrapped = wrap_text(&spec.text, max_text_w);
        let max_line_w = wrapped
            .iter()
            .map(|l| str_display_width(l))
            .max()
            .unwrap_or(10);
        let title_w = opts
            .title
            .as_deref()
            .map(|t| str_display_width(t) + 6)
            .unwrap_or(0);
        let min_w = (max_line_w + 6).max(title_w).max(26);
        let min_h = wrapped.len() + 5;
        let (h, w) = compute_dimensions(
            tr,
            tc,
            spec.rows,
            spec.cols,
            min_h,
            min_w,
            opts.backtitle.is_some(),
        );
        let text_lines = wrap_text(&spec.text, w.saturating_sub(4));

        draw_backdrop(out, tr, tc, opts);
        let g = draw_window_frame(out, tr, tc, h, w, opts);
        draw_text_lines(out, &g, opts, &text_lines, h.saturating_sub(4));
        draw_buttons(out, &g, opts, &[opts.ok_label.as_str()], Some(0));
        let _ = write!(out, "\x1b[0m\x1b[?2026l");
        let _ = out.flush();

        match poll_key(tty, -1) {
            Some(Key::Enter) | Some(Key::Char(' ')) => return opts.ok_exit_code,
            Some(Key::Esc) if !opts.disable_esc => return opts.esc_exit_code,
            Some(Key::Resize) => {}
            None => return opts.esc_exit_code,
            _ => {}
        }
    }
}

fn run_infobox(spec: &DialogSpec, tty: &mut File, out: &mut impl Write) -> u8 {
    let opts = &spec.opts;
    let (tr, tc) = term_size_fd(tty.as_raw_fd()).unwrap_or((24, 80));
    let wrapped = wrap_text(&spec.text, tc.saturating_sub(10).max(20));
    let max_line_w = wrapped
        .iter()
        .map(|l| str_display_width(l))
        .max()
        .unwrap_or(10);
    let min_w = (max_line_w + 6).max(24);
    let min_h = wrapped.len() + 2;
    let (h, w) = compute_dimensions(
        tr,
        tc,
        spec.rows,
        spec.cols,
        min_h,
        min_w,
        opts.backtitle.is_some(),
    );
    let text_lines = wrap_text(&spec.text, w.saturating_sub(4));

    draw_backdrop(out, tr, tc, opts);
    let g = draw_window_frame(out, tr, tc, h, w, opts);
    draw_text_lines(out, &g, opts, &text_lines, h.saturating_sub(2));
    let _ = write!(out, "\x1b[0m\x1b[?2026l");
    let _ = out.flush();

    if opts.sleep_secs > 0 {
        std::thread::sleep(Duration::from_secs(opts.sleep_secs));
    }
    opts.ok_exit_code
}

fn run_yesno(spec: &DialogSpec, tty: &mut File, out: &mut impl Write) -> u8 {
    let opts = &spec.opts;
    let mut focus = if opts.default_no { 1usize } else { 0usize };
    loop {
        let (tr, tc) = term_size_fd(tty.as_raw_fd()).unwrap_or((24, 80));
        let wrapped = wrap_text(&spec.text, tc.saturating_sub(10).max(20));
        let max_line_w = wrapped
            .iter()
            .map(|l| str_display_width(l))
            .max()
            .unwrap_or(10);
        let title_w = opts
            .title
            .as_deref()
            .map(|t| str_display_width(t) + 6)
            .unwrap_or(0);
        let min_w = (max_line_w + 6).max(title_w).max(30);
        let min_h = wrapped.len() + 5;
        let (h, w) = compute_dimensions(
            tr,
            tc,
            spec.rows,
            spec.cols,
            min_h,
            min_w,
            opts.backtitle.is_some(),
        );
        let text_lines = wrap_text(&spec.text, w.saturating_sub(4));

        draw_backdrop(out, tr, tc, opts);
        let g = draw_window_frame(out, tr, tc, h, w, opts);
        draw_text_lines(out, &g, opts, &text_lines, h.saturating_sub(4));
        draw_buttons(
            out,
            &g,
            opts,
            &[opts.yes_label.as_str(), opts.no_label.as_str()],
            Some(focus),
        );
        let _ = write!(out, "\x1b[0m\x1b[?2026l");
        let _ = out.flush();

        match poll_key(tty, -1) {
            Some(Key::Left) | Some(Key::Right) | Some(Key::Tab) | Some(Key::BackTab) => {
                focus = 1 - focus;
            }
            Some(Key::Char('y' | 'Y')) => return opts.ok_exit_code,
            Some(Key::Char('n' | 'N')) => return opts.cancel_exit_code,
            Some(Key::Enter) | Some(Key::Char(' ')) => {
                return if focus == 0 {
                    opts.ok_exit_code
                } else {
                    opts.cancel_exit_code
                };
            }
            Some(Key::Esc) if !opts.disable_esc => return opts.esc_exit_code,
            Some(Key::Resize) => {}
            None => return opts.esc_exit_code,
            _ => {}
        }
    }
}

fn run_inputbox(
    spec: &DialogSpec,
    init: &str,
    password: bool,
    tty: &mut File,
    out: &mut impl Write,
) -> (u8, Option<String>) {
    let opts = &spec.opts;
    let pal = palette(opts.theme);
    let mut chars: Vec<char> = init.chars().collect();
    let mut cur = chars.len();
    // focus: 0 = input field, 1 = OK, 2 = Cancel
    let mut focus = 0usize;
    let buttons: Vec<&str> = if opts.no_cancel {
        vec![opts.ok_label.as_str()]
    } else {
        vec![opts.ok_label.as_str(), opts.cancel_label.as_str()]
    };

    loop {
        let (tr, tc) = term_size_fd(tty.as_raw_fd()).unwrap_or((24, 80));
        let wrapped = wrap_text(&spec.text, tc.saturating_sub(10).max(20));
        let max_line_w = wrapped
            .iter()
            .map(|l| str_display_width(l))
            .max()
            .unwrap_or(10);
        let min_w = (max_line_w + 6).max(40);
        let min_h = wrapped.len() + 8;
        let (h, w) = compute_dimensions(
            tr,
            tc,
            spec.rows,
            spec.cols,
            min_h,
            min_w,
            opts.backtitle.is_some(),
        );
        let text_lines = wrap_text(&spec.text, w.saturating_sub(4));
        let max_text = h.saturating_sub(7);

        draw_backdrop(out, tr, tc, opts);
        let g = draw_window_frame(out, tr, tc, h, w, opts);
        draw_text_lines(out, &g, opts, &text_lines, max_text);

        // Input box area (row above button divider)
        let input_row = g.top + g.height.saturating_sub(5);
        let field_x = g.left + 2;
        let field_w = g.width.saturating_sub(4).max(4);
        let display_chars: Vec<char> = if password {
            if opts.insecure {
                vec!['*'; chars.len()]
            } else {
                Vec::new()
            }
        } else {
            chars.clone()
        };

        // Scroll horizontally so cursor stays visible
        let mut cursor_x = 0usize;
        for c in display_chars.iter().take(cur.min(display_chars.len())) {
            cursor_x += char_display_width(*c);
        }
        let scroll_x = cursor_x.saturating_sub(field_w.saturating_sub(1));
        let mut drawn_str = String::new();
        let mut x = 0usize;
        let mut drawn_w = 0usize;
        for c in &display_chars {
            let cw = char_display_width(*c);
            if x + cw > scroll_x {
                if drawn_w + cw > field_w {
                    break;
                }
                drawn_str.push(*c);
                drawn_w += cw;
            }
            x += cw;
        }
        let pad = field_w.saturating_sub(drawn_w);
        let _ = write!(
            out,
            "\x1b[{input_row};{field_x}H{}{drawn_str}{:pad$}{}",
            pal.input_bg, "", pal.win_bg
        );

        let btn_focus = if focus == 0 { None } else { Some(focus - 1) };
        draw_buttons(out, &g, opts, &buttons, btn_focus);

        if focus == 0 {
            let cx = field_x + cursor_x.saturating_sub(scroll_x).min(field_w.saturating_sub(1));
            let _ = write!(out, "\x1b[{input_row};{cx}H\x1b[0m\x1b[?25h\x1b[?2026l");
        } else {
            let _ = write!(out, "\x1b[0m\x1b[?2026l");
        }
        let _ = out.flush();

        let max_focus = buttons.len(); // 0 = input, 1..=buttons.len()
        match poll_key(tty, -1) {
            Some(Key::Tab) => focus = (focus + 1) % (max_focus + 1),
            Some(Key::BackTab) => focus = (focus + max_focus) % (max_focus + 1),
            Some(Key::Esc) if !opts.disable_esc => return (opts.esc_exit_code, None),
            Some(Key::Enter) => {
                if focus == 2 {
                    return (opts.cancel_exit_code, None);
                }
                let s: String = chars.into_iter().collect();
                return (opts.ok_exit_code, Some(s));
            }
            Some(Key::Left) => {
                if focus == 0 {
                    cur = cur.saturating_sub(1);
                } else if buttons.len() > 1 {
                    focus = if focus == 1 { 2 } else { 1 };
                }
            }
            Some(Key::Right) => {
                if focus == 0 {
                    cur = (cur + 1).min(chars.len());
                } else if buttons.len() > 1 {
                    focus = if focus == 1 { 2 } else { 1 };
                }
            }
            Some(Key::Home) if focus == 0 => cur = 0,
            Some(Key::End) if focus == 0 => cur = chars.len(),
            Some(Key::Backspace) if focus == 0 => {
                if cur > 0 {
                    cur -= 1;
                    chars.remove(cur);
                }
            }
            Some(Key::Delete) if focus == 0 => {
                if cur < chars.len() {
                    chars.remove(cur);
                }
            }
            Some(Key::Char(c)) if focus == 0 => {
                chars.insert(cur, c);
                cur += 1;
            }
            Some(Key::Char(' ')) if focus > 0 => {
                if focus == 2 {
                    return (opts.cancel_exit_code, None);
                }
                let s: String = chars.into_iter().collect();
                return (opts.ok_exit_code, Some(s));
            }
            Some(Key::Resize) => {}
            None => return (opts.esc_exit_code, None),
            _ => {}
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ListMode {
    Menu,
    Radio,
    Check,
}

fn run_list(
    spec: &DialogSpec,
    mode: ListMode,
    req_menu_rows: i32,
    initial_items: &[ListItem],
    tty: &mut File,
    out: &mut impl Write,
) -> (u8, Option<String>) {
    let opts = &spec.opts;
    let pal = palette(opts.theme);
    let mut items = initial_items.to_vec();
    let mut selected = 0usize;
    if let Some(ref def) = opts.default_item {
        if let Some(pos) = items.iter().position(|it| &it.tag == def) {
            selected = pos;
        }
    } else if mode == ListMode::Radio {
        if let Some(pos) = items.iter().position(|it| it.selected) {
            selected = pos;
        }
    }
    let mut scroll = 0usize;
    // focus: 0 = list, 1 = OK, 2 = Cancel
    let mut focus = 0usize;
    let buttons: Vec<&str> = if opts.no_cancel {
        vec![opts.ok_label.as_str()]
    } else {
        vec![opts.ok_label.as_str(), opts.cancel_label.as_str()]
    };

    let tag_col_w = items
        .iter()
        .map(|it| str_display_width(&it.tag))
        .max()
        .unwrap_or(4)
        .min(24);
    let desc_col_w = items
        .iter()
        .map(|it| str_display_width(&it.desc))
        .max()
        .unwrap_or(8);
    let prefix_w = if mode == ListMode::Menu { 0 } else { 4 };

    loop {
        let (tr, tc) = term_size_fd(tty.as_raw_fd()).unwrap_or((24, 80));
        let wrapped = wrap_text(&spec.text, tc.saturating_sub(10).max(20));
        let max_text_w = wrapped
            .iter()
            .map(|l| str_display_width(l))
            .max()
            .unwrap_or(10);
        let item_w = prefix_w + tag_col_w + 2 + desc_col_w + 2;
        let title_w = opts
            .title
            .as_deref()
            .map(|t| str_display_width(t) + 6)
            .unwrap_or(0);
        let min_w = (max_text_w + 6).max(item_w + 6).max(title_w).max(36);
        let desired_list = if req_menu_rows > 0 {
            req_menu_rows as usize
        } else {
            items.len().min(12)
        };
        let min_h = wrapped.len() + desired_list + 6;
        let (h, w) = compute_dimensions(
            tr,
            tc,
            spec.rows,
            spec.cols,
            min_h,
            min_w,
            opts.backtitle.is_some(),
        );
        let text_lines = wrap_text(&spec.text, w.saturating_sub(4));
        let avail_for_text_and_list = h.saturating_sub(5);
        let text_shown = text_lines.len().min(avail_for_text_and_list.saturating_sub(2));
        let list_h = avail_for_text_and_list.saturating_sub(text_shown + 1).max(1);

        if selected < scroll {
            scroll = selected;
        } else if selected >= scroll + list_h {
            scroll = selected + 1 - list_h;
        }

        draw_backdrop(out, tr, tc, opts);
        let g = draw_window_frame(out, tr, tc, h, w, opts);
        draw_text_lines(out, &g, opts, &text_lines, text_shown);

        let list_top = g.top + 1 + text_shown + 1;
        let row_w = g.width.saturating_sub(4);
        for i in 0..list_h {
            let idx = scroll + i;
            let r = list_top + i;
            if let Some(it) = items.get(idx) {
                let is_cur = idx == selected;
                let style = if is_cur {
                    pal.item_focus
                } else {
                    pal.item_normal
                };
                let prefix = match mode {
                    ListMode::Menu => "",
                    ListMode::Radio => {
                        if it.selected {
                            "(*) "
                        } else {
                            "( ) "
                        }
                    }
                    ListMode::Check => {
                        if it.selected {
                            "[X] "
                        } else {
                            "[ ] "
                        }
                    }
                };
                let tag_trunc = truncate_width(&it.tag, tag_col_w);
                let tag_pad = tag_col_w.saturating_sub(str_display_width(&tag_trunc));
                let rem_w = row_w.saturating_sub(prefix_w + tag_col_w + 2);
                let desc_trunc = truncate_width(&it.desc, rem_w);
                let line_str = format!("{prefix}{tag_trunc}{:tag_pad$}  {desc_trunc}", "");
                let line_pad = row_w.saturating_sub(str_display_width(&line_str));
                let _ = write!(
                    out,
                    "\x1b[{r};{}H{style}{line_str}{:line_pad$}{}",
                    g.left + 2,
                    "",
                    pal.win_bg
                );
            }
        }

        let btn_focus = if focus == 0 {
            Some(0)
        } else {
            Some(focus - 1)
        };
        draw_buttons(out, &g, opts, &buttons, btn_focus);
        let _ = write!(out, "\x1b[0m\x1b[?2026l");
        let _ = out.flush();

        let max_focus = buttons.len();
        match poll_key(tty, -1) {
            Some(Key::Up) | Some(Key::Char('k')) => {
                focus = 0;
                selected = selected.saturating_sub(1);
            }
            Some(Key::Down) | Some(Key::Char('j')) => {
                focus = 0;
                if selected + 1 < items.len() {
                    selected += 1;
                }
            }
            Some(Key::PageUp) => {
                focus = 0;
                selected = selected.saturating_sub(list_h);
            }
            Some(Key::PageDown) => {
                focus = 0;
                selected = (selected + list_h).min(items.len().saturating_sub(1));
            }
            Some(Key::Home) => {
                focus = 0;
                selected = 0;
            }
            Some(Key::End) => {
                focus = 0;
                selected = items.len().saturating_sub(1);
            }
            Some(Key::Char(' ')) if focus == 0 => match mode {
                ListMode::Radio => {
                    for it in &mut items {
                        it.selected = false;
                    }
                    if let Some(it) = items.get_mut(selected) {
                        it.selected = true;
                    }
                }
                ListMode::Check => {
                    if let Some(it) = items.get_mut(selected) {
                        it.selected = !it.selected;
                    }
                }
                ListMode::Menu => {}
            },
            Some(Key::Tab) => focus = (focus + 1) % (max_focus + 1),
            Some(Key::BackTab) => focus = (focus + max_focus) % (max_focus + 1),
            Some(Key::Left) | Some(Key::Right) if buttons.len() > 1 => {
                focus = if focus == 2 { 1 } else { 2 };
            }
            Some(Key::Enter) => {
                if focus == 2 {
                    return (opts.cancel_exit_code, None);
                }
                let result = match mode {
                    ListMode::Menu => items
                        .get(selected)
                        .map(|it| format_output_items(&[it.tag.clone()], opts))
                        .unwrap_or_default(),
                    ListMode::Radio => {
                        let chosen = items
                            .iter()
                            .find(|it| it.selected)
                            .or_else(|| items.get(selected))
                            .map(|it| vec![it.tag.clone()])
                            .unwrap_or_default();
                        format_output_items(&chosen, opts)
                    }
                    ListMode::Check => {
                        let chosen: Vec<String> = items
                            .iter()
                            .filter(|it| it.selected)
                            .map(|it| it.tag.clone())
                            .collect();
                        format_output_items(&chosen, opts)
                    }
                };
                return (opts.ok_exit_code, Some(result));
            }
            Some(Key::Esc) if !opts.disable_esc => return (opts.esc_exit_code, None),
            Some(Key::Resize) => {}
            None => return (opts.esc_exit_code, None),
            _ => {}
        }
    }
}

fn run_textbox(spec: &DialogSpec, tty: &mut File, out: &mut impl Write) -> u8 {
    let opts = &spec.opts;
    let content = match fs::read_to_string(&spec.text) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("bsddialog: cannot open {}: {e}", spec.text);
            return opts.error_exit_code;
        }
    };
    let raw_lines: Vec<String> = content.lines().map(|l| l.to_string()).collect();
    let mut scroll = 0usize;

    loop {
        let (tr, tc) = term_size_fd(tty.as_raw_fd()).unwrap_or((24, 80));
        let (h, w) = compute_dimensions(
            tr,
            tc,
            spec.rows,
            spec.cols,
            tr.saturating_sub(4),
            tc.saturating_sub(6),
            opts.backtitle.is_some(),
        );
        let view_h = h.saturating_sub(5).max(1);
        let max_scroll = raw_lines.len().saturating_sub(view_h);
        if scroll > max_scroll {
            scroll = max_scroll;
        }

        draw_backdrop(out, tr, tc, opts);
        let g = draw_window_frame(out, tr, tc, h, w, opts);
        let slice = &raw_lines[scroll..raw_lines.len().min(scroll + view_h)];
        draw_text_lines(out, &g, opts, slice, view_h);
        draw_buttons(out, &g, opts, &[opts.exit_label.as_str()], Some(0));
        let _ = write!(out, "\x1b[0m\x1b[?2026l");
        let _ = out.flush();

        match poll_key(tty, -1) {
            Some(Key::Up) | Some(Key::Char('k')) => scroll = scroll.saturating_sub(1),
            Some(Key::Down) | Some(Key::Char('j')) => scroll = (scroll + 1).min(max_scroll),
            Some(Key::PageUp) | Some(Key::Char('b')) => scroll = scroll.saturating_sub(view_h),
            Some(Key::PageDown) | Some(Key::Char(' ')) => {
                scroll = (scroll + view_h).min(max_scroll);
            }
            Some(Key::Home) | Some(Key::Char('g')) => scroll = 0,
            Some(Key::End) | Some(Key::Char('G')) => scroll = max_scroll,
            Some(Key::Enter) | Some(Key::Char('q')) => return opts.ok_exit_code,
            Some(Key::Esc) if !opts.disable_esc => return opts.esc_exit_code,
            Some(Key::Resize) => {}
            None => return opts.ok_exit_code,
            _ => {}
        }
    }
}

fn draw_progress_bar(
    out: &mut impl Write,
    g: &WindowGeom,
    opts: &CommonOpts,
    percent: u8,
    bar_row: usize,
) {
    let pal = palette(opts.theme);
    let bar_x = g.left + 2;
    let bar_w = g.width.saturating_sub(4).max(6);
    let filled = (bar_w * (percent as usize)) / 100;
    let label = format!("{percent:>3}%");
    let label_start = bar_w.saturating_sub(label.len()) / 2;

    let _ = write!(out, "\x1b[{bar_row};{bar_x}H");
    for col in 0..bar_w {
        let ch = if col >= label_start && col < label_start + label.len() {
            label.as_bytes()[col - label_start] as char
        } else {
            ' '
        };
        let style = if col < filled {
            pal.bar_fill
        } else {
            pal.bar_empty
        };
        let _ = write!(out, "{style}{ch}");
    }
    let _ = write!(out, "{}", pal.win_bg);
}

fn run_gauge<W: Write>(spec: &DialogSpec, init_pct: u8, tty: &mut File, out: &mut W) -> u8 {
    let opts = &spec.opts;
    let mut percent = init_pct.min(100);
    let mut text = spec.text.clone();

    let render = |out: &mut W, pct: u8, txt: &str| {
        let (tr, tc) = term_size_fd(tty.as_raw_fd()).unwrap_or((24, 80));
        let wrapped = wrap_text(txt, tc.saturating_sub(10).max(20));
        let min_w = wrapped
            .iter()
            .map(|l| str_display_width(l))
            .max()
            .unwrap_or(20)
            .max(36)
            + 6;
        let min_h = wrapped.len() + 5;
        let (h, w) = compute_dimensions(
            tr,
            tc,
            spec.rows,
            spec.cols,
            min_h,
            min_w,
            opts.backtitle.is_some(),
        );
        let text_lines = wrap_text(txt, w.saturating_sub(4));
        draw_backdrop(out, tr, tc, opts);
        let g = draw_window_frame(out, tr, tc, h, w, opts);
        draw_text_lines(out, &g, opts, &text_lines, h.saturating_sub(4));
        draw_progress_bar(out, &g, opts, pct, g.top + g.height.saturating_sub(3));
        let _ = write!(out, "\x1b[0m\x1b[?2026l");
        let _ = out.flush();
    };

    render(out, percent, &text);

    // Read progress lines from stdin (`0..=100` or `XXX\n<new text>\nXXX`)
    let stdin = io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    let mut line = String::new();
    let mut in_xxx = false;
    let mut xxx_buf = Vec::new();

    while reader.read_line(&mut line).unwrap_or(0) > 0 {
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed == "XXX" {
            if in_xxx {
                text = xxx_buf.join("\n");
                xxx_buf.clear();
                in_xxx = false;
                render(out, percent, &text);
            } else {
                in_xxx = true;
                xxx_buf.clear();
            }
        } else if in_xxx {
            if xxx_buf.is_empty() {
                if let Ok(p) = trimmed.trim().parse::<i32>() {
                    percent = p.clamp(0, 100) as u8;
                    line.clear();
                    continue;
                }
            }
            xxx_buf.push(trimmed.to_string());
        } else if let Ok(p) = trimmed.trim().parse::<i32>() {
            percent = p.clamp(0, 100) as u8;
            render(out, percent, &text);
        }
        line.clear();
    }

    opts.ok_exit_code
}

fn run_pause(spec: &DialogSpec, total_secs: u64, tty: &mut File, out: &mut impl Write) -> u8 {
    let opts = &spec.opts;
    let start = Instant::now();
    let total = Duration::from_secs(total_secs.max(1));
    let mut focus = if opts.default_no { 1usize } else { 0usize };
    let buttons: Vec<&str> = if opts.no_cancel {
        vec![opts.ok_label.as_str()]
    } else {
        vec![opts.ok_label.as_str(), opts.cancel_label.as_str()]
    };

    loop {
        let elapsed = start.elapsed();
        if elapsed >= total {
            return opts.ok_exit_code;
        }
        let rem_secs = total.saturating_sub(elapsed).as_secs() + 1;
        let pct = ((rem_secs * 100) / total_secs.max(1)).min(100) as u8;

        let (tr, tc) = term_size_fd(tty.as_raw_fd()).unwrap_or((24, 80));
        let wrapped = wrap_text(&spec.text, tc.saturating_sub(10).max(20));
        let min_w = wrapped
            .iter()
            .map(|l| str_display_width(l))
            .max()
            .unwrap_or(20)
            .max(36)
            + 6;
        let min_h = wrapped.len() + 7;
        let (h, w) = compute_dimensions(
            tr,
            tc,
            spec.rows,
            spec.cols,
            min_h,
            min_w,
            opts.backtitle.is_some(),
        );
        let text_lines = wrap_text(&spec.text, w.saturating_sub(4));

        draw_backdrop(out, tr, tc, opts);
        let g = draw_window_frame(out, tr, tc, h, w, opts);
        draw_text_lines(out, &g, opts, &text_lines, h.saturating_sub(6));
        draw_progress_bar(out, &g, opts, pct, g.top + g.height.saturating_sub(5));
        draw_buttons(out, &g, opts, &buttons, Some(focus.min(buttons.len() - 1)));
        let _ = write!(out, "\x1b[0m\x1b[?2026l");
        let _ = out.flush();

        if let Some(key) = poll_key(tty, 100) {
            match key {
                Key::Left | Key::Right | Key::Tab | Key::BackTab if buttons.len() > 1 => {
                    focus = 1 - focus;
                }
                Key::Enter | Key::Char(' ') => {
                    return if focus == 0 {
                        opts.ok_exit_code
                    } else {
                        opts.cancel_exit_code
                    };
                }
                Key::Esc if !opts.disable_esc => return opts.esc_exit_code,
                Key::Resize => {}
                _ => {}
            }
        }
    }
}

pub fn run(args: &[OsString]) -> ExitCode {
    let parsed = match parser::parse_args(args) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("bsddialog: {e}");
            return ExitCode::from(255);
        }
    };

    match parsed {
        ParseResult::Help => {
            print_help();
            return ExitCode::SUCCESS;
        }
        ParseResult::Version => {
            println!("Version: {} (ROBUST bsddialog)", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        ParseResult::PrintMaxSize => {
            let (r, c) = term_size_fd(libc::STDOUT_FILENO)
                .or_else(|| term_size_fd(libc::STDERR_FILENO))
                .unwrap_or((24, 80));
            println!("MaxSize: {r}, {c}");
            return ExitCode::SUCCESS;
        }
        ParseResult::Dialogs(dialogs) => {
            let mut tty = match OpenOptions::new().read(true).write(true).open("/dev/tty") {
                Ok(f) => f,
                Err(_) => {
                    eprintln!("bsddialog: cannot open /dev/tty");
                    return ExitCode::from(255);
                }
            };
            let tty_fd = tty.as_raw_fd();
            // Separate writable handle to /dev/tty so UI never pollutes stdout/stderr
            let dup_fd = unsafe { libc::dup(tty_fd) };
            if dup_fd < 0 {
                eprintln!("bsddialog: dup(/dev/tty) failed");
                return ExitCode::from(255);
            }
            let mut tty_out = unsafe { File::from_raw_fd(dup_fd) };

            let Some(_raw_guard) = RawModeGuard::enter_raw(tty_fd) else {
                eprintln!("bsddialog: failed to enable raw terminal mode");
                return ExitCode::from(255);
            };

            unsafe {
                libc::signal(
                    libc::SIGWINCH,
                    handle_winch as *const () as libc::sighandler_t,
                );
            }

            let use_alt = dialogs.first().map(|d| d.opts.alternate_screen).unwrap_or(true);
            if use_alt {
                let _ = write!(tty_out, "\x1b[?1049h\x1b[2J\x1b[H");
                let _ = tty_out.flush();
            }

            let mut last_code = 0u8;
            let mut outputs: Vec<(OutputDest, String)> = Vec::new();

            for spec in &dialogs {
                let (code, out_str) = match &spec.kind {
                    DialogKind::MsgBox => (run_msgbox(spec, &mut tty, &mut tty_out), None),
                    DialogKind::YesNo => (run_yesno(spec, &mut tty, &mut tty_out), None),
                    DialogKind::InfoBox => (run_infobox(spec, &mut tty, &mut tty_out), None),
                    DialogKind::TextBox => (run_textbox(spec, &mut tty, &mut tty_out), None),
                    DialogKind::InputBox { init } => {
                        run_inputbox(spec, init, false, &mut tty, &mut tty_out)
                    }
                    DialogKind::PasswordBox { init } => {
                        run_inputbox(spec, init, true, &mut tty, &mut tty_out)
                    }
                    DialogKind::Menu { menu_rows, items } => {
                        run_list(spec, ListMode::Menu, *menu_rows, items, &mut tty, &mut tty_out)
                    }
                    DialogKind::RadioList { menu_rows, items } => {
                        run_list(spec, ListMode::Radio, *menu_rows, items, &mut tty, &mut tty_out)
                    }
                    DialogKind::CheckList { menu_rows, items } => {
                        run_list(spec, ListMode::Check, *menu_rows, items, &mut tty, &mut tty_out)
                    }
                    DialogKind::Gauge { percent } => {
                        (run_gauge(spec, *percent, &mut tty, &mut tty_out), None)
                    }
                    DialogKind::Pause { seconds } => {
                        (run_pause(spec, *seconds, &mut tty, &mut tty_out), None)
                    }
                };
                last_code = code;
                if let Some(s) = out_str {
                    outputs.push((spec.opts.output_dest, s));
                }
                if code != spec.opts.ok_exit_code {
                    break;
                }
            }

            let clear_on_exit = dialogs.last().map(|d| d.opts.clear_screen).unwrap_or(false);
            if use_alt {
                let _ = write!(tty_out, "\x1b[0m\x1b[?25h\x1b[?1049l");
            } else if clear_on_exit {
                let _ = write!(tty_out, "\x1b[0m\x1b[?25h\x1b[2J\x1b[H");
            } else {
                let _ = write!(tty_out, "\x1b[0m\x1b[?25h\n");
            }
            let _ = tty_out.flush();

            for (dest, s) in outputs {
                write_result(dest, &s);
            }

            ExitCode::from(last_code)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(args: &[&str]) -> Vec<OsString> {
        args.iter().map(OsString::from).collect()
    }

    #[test]
    fn parse_menu_and_chain() {
        let res = parser::parse_args(&os(&[
            "--title",
            "Setup",
            "--stdout",
            "--menu",
            "Choose item",
            "0",
            "0",
            "2",
            "1",
            "First",
            "2",
            "Second",
            "--and-dialog",
            "--yesno",
            "Proceed?",
            "8",
            "40",
        ]))
        .unwrap();

        let ParseResult::Dialogs(ds) = res else {
            panic!("expected dialogs");
        };
        assert_eq!(ds.len(), 2);
        assert_eq!(ds[0].opts.title.as_deref(), Some("Setup"));
        assert_eq!(ds[0].opts.output_dest, OutputDest::Stdout);
        match &ds[0].kind {
            DialogKind::Menu { menu_rows, items } => {
                assert_eq!(*menu_rows, 2);
                assert_eq!(items.len(), 2);
                assert_eq!(items[1].tag, "2");
                assert_eq!(items[1].desc, "Second");
            }
            _ => panic!("expected Menu"),
        }
        assert_eq!(ds[1].kind, DialogKind::YesNo);
        assert_eq!((ds[1].rows, ds[1].cols), (8, 40));
    }

    #[test]
    fn parse_checklist_and_radiolist() {
        let res = parser::parse_args(&os(&[
            "--checklist",
            "Pick",
            "0",
            "0",
            "3",
            "a",
            "Alpha",
            "on",
            "b",
            "Beta",
            "off",
        ]))
        .unwrap();
        let ParseResult::Dialogs(ds) = res else {
            panic!("expected dialogs");
        };
        match &ds[0].kind {
            DialogKind::CheckList { items, .. } => {
                assert!(items[0].selected);
                assert!(!items[1].selected);
            }
            _ => panic!("expected checklist"),
        }
    }

    #[test]
    fn wrap_and_format_output() {
        let lines = wrap_text("hello\\n日本語テスト", 8);
        assert_eq!(lines[0], "hello");
        assert_eq!(lines[1], "日本語テ");
        assert_eq!(lines[2], "スト");

        let mut opts = CommonOpts::default();
        opts.quoted = true;
        let out = format_output_items(&["a".into(), "b".into()], &opts);
        assert_eq!(out, "\"a\" \"b\"");

        opts.quoted = false;
        opts.separate_output = true;
        assert_eq!(format_output_items(&["a".into(), "b".into()], &opts), "a\nb\n");
    }
}
