pub mod markdown;

use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::io::{AsRawFd, RawFd};
use std::path::PathBuf;
use std::process::ExitCode;

use regex::{Regex, RegexBuilder};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MdMode {
    Never,
    Auto,
    Always,
}

struct Options {
    line_numbers: bool,  // -N
    chop_long: bool,     // -S
    smart_case: bool,    // -i
    ignore_case: bool,   // -I
    quit_if_one_screen: bool, // -F
    no_init: bool,       // -X
    quit_at_eof: bool,   // -E / more
    init_pattern: Option<String>, // -p
    start_line: usize,   // +num
    md_mode: MdMode,     // --md / --markdown
}

fn print_help(is_more: bool) {
    let prog = if is_more { "more" } else { "less" };
    println!("usage: {prog} [-EFIMNQRXeiqrs] [-p pattern] [+line] [file ...]");
    println!();
    println!("ROBUST extensions:");
    println!("  --md, --markdown[=always|auto|never]");
    println!("                  Render Markdown with ANSI styling and Unicode tables");
    println!("  --help          Display this help message");
}

struct TermGuard {
    fd: RawFd,
    orig: libc::termios,
}

impl TermGuard {
    fn enable_raw(fd: RawFd) -> Option<Self> {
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
        Some(Self { fd, orig })
    }
}

impl Drop for TermGuard {
    fn drop(&mut self) {
        unsafe {
            libc::tcsetattr(self.fd, libc::TCSAFLUSH, &self.orig);
        }
    }
}

fn term_size(fd: RawFd) -> (usize, usize) {
    let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
    if unsafe { libc::ioctl(fd, libc::TIOCGWINSZ as _, &mut ws) } == 0
        && ws.ws_row > 0
        && ws.ws_col > 0
    {
        (ws.ws_row as usize, ws.ws_col as usize)
    } else {
        (24, 80)
    }
}

fn compile_search(pat: &str, opts: &Options) -> Result<Regex, String> {
    let ic = opts.ignore_case || (opts.smart_case && !pat.chars().any(|c| c.is_uppercase()));
    RegexBuilder::new(pat)
        .case_insensitive(ic)
        .build()
        .map_err(|e| e.to_string())
}

fn highlight_matches(line: &str, re: Option<&Regex>) -> String {
    let Some(re) = re else {
        return line.to_string();
    };
    let mut out = String::with_capacity(line.len() + 16);
    let mut last = 0;
    for m in re.find_iter(line) {
        out.push_str(&line[last..m.start()]);
        out.push_str("\x1b[7m");
        out.push_str(m.as_str());
        out.push_str("\x1b[0m");
        last = m.end();
    }
    out.push_str(&line[last..]);
    out
}

fn read_prompt(tty: &mut File, out: &mut impl Write, prefix: char, rows: usize) -> Option<String> {
    let _ = write!(out, "\x1b[{rows};1H\x1b[2K{prefix}");
    let _ = out.flush();
    let mut buf = String::new();
    let mut b = [0u8; 1];
    loop {
        match tty.read(&mut b) {
            Ok(0) | Err(_) => return None,
            Ok(_) => match b[0] {
                b'\r' | b'\n' => return Some(buf),
                0x1b => return None,
                0x7f | 0x08 => {
                    if !buf.is_empty() {
                        buf.pop();
                        let _ = write!(out, "\x08 \x08");
                        let _ = out.flush();
                    }
                }
                c if (0x20..=0x7e).contains(&c) => {
                    buf.push(c as char);
                    let _ = write!(out, "{}", c as char);
                    let _ = out.flush();
                }
                _ => {}
            },
        }
    }
}

fn draw_screen(
    out: &mut impl Write,
    lines: &[String],
    top: usize,
    rows: usize,
    cols: usize,
    label: &str,
    search: Option<&Regex>,
    status_msg: Option<&str>,
    opts: &Options,
) {
    let body_rows = rows.saturating_sub(1).max(1);
    let gutter_w = if opts.line_numbers { 7 } else { 0 };
    let avail = cols.saturating_sub(gutter_w).max(1);

    let mut frame = String::with_capacity(body_rows * (cols + 16));
    frame.push_str("\x1b[?2026h\x1b[H");

    let mut screen_row = 0usize;
    let mut line_idx = top;
    while screen_row < body_rows && line_idx < lines.len() {
        let raw = &lines[line_idx];
        let styled = highlight_matches(raw, search);
        let visual_rows: Vec<String> = if opts.chop_long {
            vec![markdown::wrap_styled(&styled, avail)
                .into_iter()
                .next()
                .unwrap_or_default()]
        } else {
            markdown::wrap_styled(&styled, avail)
        };
        for (sub_idx, vrow) in visual_rows.into_iter().enumerate() {
            if screen_row >= body_rows {
                break;
            }
            if opts.line_numbers {
                if sub_idx == 0 {
                    frame.push_str(&format!("{:>6} ", line_idx + 1));
                } else {
                    frame.push_str("       ");
                }
            }
            frame.push_str(&vrow);
            frame.push_str("\x1b[0m\x1b[K\r\n");
            screen_row += 1;
        }
        line_idx += 1;
    }

    while screen_row < body_rows {
        frame.push_str("~\x1b[K\r\n");
        screen_row += 1;
    }

    let end = line_idx.min(lines.len());
    // Status bar pinned at the bottom row
    let pct = if lines.is_empty() {
        100
    } else {
        ((end * 100) / lines.len()).min(100)
    };
    let bar = if let Some(msg) = status_msg {
        msg.to_string()
    } else if end >= lines.len() {
        format!("{label} lines {}-{}/{} (END)", top + 1, end, lines.len())
    } else {
        format!("{label} lines {}-{}/{} ({pct}%)", top + 1, end, lines.len())
    };
    let bar_trunc: String = bar.chars().take(cols).collect();
    frame.push_str(&format!("\x1b[{rows};1H\x1b[7m{bar_trunc}\x1b[0m\x1b[K\x1b[?2026l"));

    let _ = out.write_all(frame.as_bytes());
    let _ = out.flush();
}

fn find_next(lines: &[String], re: &Regex, from: usize, forward: bool) -> Option<usize> {
    if lines.is_empty() {
        return None;
    }
    if forward {
        for idx in from..lines.len() {
            if re.is_match(&lines[idx]) || re.is_match(&markdown::strip_ansi(&lines[idx])) {
                return Some(idx);
            }
        }
    } else {
        for idx in (0..=from.min(lines.len() - 1)).rev() {
            if re.is_match(&lines[idx]) || re.is_match(&markdown::strip_ansi(&lines[idx])) {
                return Some(idx);
            }
        }
    }
    None
}

fn run_pager(lines: &[String], label: &str, opts: &Options) -> ExitCode {
    let stdout_fd = libc::STDOUT_FILENO;
    let is_tty = unsafe { libc::isatty(stdout_fd) != 0 };

    if !is_tty {
        let stdout = io::stdout();
        let mut out = io::BufWriter::new(stdout.lock());
        for (idx, l) in lines.iter().enumerate() {
            if opts.line_numbers {
                let _ = writeln!(out, "{:>6} {l}", idx + 1);
            } else {
                let _ = writeln!(out, "{l}");
            }
        }
        let _ = out.flush();
        return ExitCode::SUCCESS;
    }

    let (rows, _cols) = term_size(stdout_fd);
    let body_rows = rows.saturating_sub(1).max(1);
    if opts.quit_if_one_screen && lines.len() <= body_rows {
        let stdout = io::stdout();
        let mut out = io::BufWriter::new(stdout.lock());
        for (idx, l) in lines.iter().enumerate() {
            if opts.line_numbers {
                let _ = writeln!(out, "{:>6} {l}", idx + 1);
            } else {
                let _ = writeln!(out, "{l}");
            }
        }
        let _ = out.flush();
        return ExitCode::SUCCESS;
    }

    let mut tty = match OpenOptions::new().read(true).open("/dev/tty") {
        Ok(f) => f,
        Err(_) => {
            // Fallback to plain dump if /dev/tty unavailable
            for l in lines {
                println!("{l}");
            }
            return ExitCode::SUCCESS;
        }
    };

    let _guard = TermGuard::enable_raw(tty.as_raw_fd());
    let stdout = io::stdout();
    let mut out = stdout.lock();

    if !opts.no_init {
        let _ = write!(out, "\x1b[?1049h\x1b[?25l");
        let _ = out.flush();
    }

    let mut top = opts.start_line.saturating_sub(1).min(lines.len().saturating_sub(1));
    let mut search_re: Option<Regex> = None;
    let mut search_forward = true;
    let mut status_msg: Option<String> = None;

    if let Some(ref pat) = opts.init_pattern {
        match compile_search(pat, opts) {
            Ok(re) => {
                if let Some(hit) = find_next(lines, &re, top, true) {
                    top = hit;
                } else {
                    status_msg = Some(format!("Pattern not found: {pat}"));
                }
                search_re = Some(re);
            }
            Err(e) => status_msg = Some(format!("Invalid regex: {e}")),
        }
    }

    let mut key_buf = [0u8; 4];
    loop {
        let (rows, cols) = term_size(stdout_fd);
        let body_rows = rows.saturating_sub(1).max(1);
        let max_top = lines.len().saturating_sub(body_rows);
        if top > max_top {
            top = max_top;
        }

        draw_screen(
            &mut out,
            lines,
            top,
            rows,
            cols,
            label,
            search_re.as_ref(),
            status_msg.as_deref(),
            opts,
        );
        status_msg = None;

        if opts.quit_at_eof && top + body_rows >= lines.len() && lines.len() <= body_rows {
            break;
        }

        let n = match tty.read(&mut key_buf[..1]) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        if n == 0 {
            break;
        }

        match key_buf[0] {
            b'q' | b'Q' | 3 => break, // q or Ctrl-C
            b'j' | b'\r' | b'\n' => {
                if top < max_top {
                    top += 1;
                } else if opts.quit_at_eof {
                    break;
                }
            }
            b'k' => top = top.saturating_sub(1),
            b' ' | b'f' => {
                if top >= max_top && opts.quit_at_eof {
                    break;
                }
                top = (top + body_rows).min(max_top);
            }
            b'b' => top = top.saturating_sub(body_rows),
            b'd' => top = (top + (body_rows / 2).max(1)).min(max_top),
            b'u' => top = top.saturating_sub((body_rows / 2).max(1)),
            b'g' | b'<' => top = 0,
            b'G' | b'>' => top = max_top,
            b'/' | b'?' => {
                let fwd = key_buf[0] == b'/';
                if let Some(pat) = read_prompt(&mut tty, &mut out, key_buf[0] as char, rows) {
                    if !pat.is_empty() {
                        match compile_search(&pat, opts) {
                            Ok(re) => {
                                search_forward = fwd;
                                let start = if fwd { top } else { top.saturating_sub(1) };
                                if let Some(hit) = find_next(lines, &re, start, fwd) {
                                    top = hit.min(max_top);
                                } else {
                                    status_msg = Some(format!("Pattern not found: {pat}"));
                                }
                                search_re = Some(re);
                            }
                            Err(e) => status_msg = Some(format!("Invalid regex: {e}")),
                        }
                    }
                }
            }
            b'n' | b'N' => {
                if let Some(ref re) = search_re {
                    let fwd = if key_buf[0] == b'n' {
                        search_forward
                    } else {
                        !search_forward
                    };
                    let start = if fwd {
                        (top + 1).min(lines.len())
                    } else {
                        top.saturating_sub(1)
                    };
                    if let Some(hit) = find_next(lines, re, start, fwd) {
                        top = hit.min(max_top);
                    } else {
                        status_msg = Some("Pattern not found".to_string());
                    }
                }
            }
            b'h' | b'H' => {
                status_msg = Some("Keys: j/k line, Space/b page, d/u half, g/G top/end, /? search, n/N next, q quit".to_string());
            }
            0x1b => {
                // Arrow / PgUp / PgDn escape sequence
                if tty.read(&mut key_buf[1..3]).is_ok() && key_buf[1] == b'[' {
                    match key_buf[2] {
                        b'A' => top = top.saturating_sub(1),
                        b'B' => top = (top + 1).min(max_top),
                        b'5' => {
                            let _ = tty.read(&mut key_buf[3..4]);
                            top = top.saturating_sub(body_rows);
                        }
                        b'6' => {
                            let _ = tty.read(&mut key_buf[3..4]);
                            top = (top + body_rows).min(max_top);
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    if !opts.no_init {
        let _ = write!(out, "\x1b[?25h\x1b[?1049l");
    } else {
        let _ = write!(out, "\r\n");
    }
    let _ = out.flush();
    ExitCode::SUCCESS
}

fn run_common(args: &[OsString], is_more: bool) -> ExitCode {
    let mut opts = Options {
        line_numbers: false,
        chop_long: false,
        smart_case: false,
        ignore_case: false,
        quit_if_one_screen: false,
        no_init: is_more,
        quit_at_eof: is_more,
        init_pattern: None,
        start_line: 1,
        md_mode: MdMode::Never,
    };

    let mut files: Vec<PathBuf> = Vec::new();
    let mut i = 0;
    let mut parsing = true;
    while i < args.len() {
        if parsing {
            let b = args[i].as_bytes();
            if b == b"--" {
                parsing = false;
                i += 1;
                continue;
            }
            if b == b"--help" {
                print_help(is_more);
                return ExitCode::SUCCESS;
            }
            if let Some(s) = args[i].to_str() {
                if s == "--md" || s == "--markdown" || s == "--md=always" || s == "--markdown=always" {
                    opts.md_mode = MdMode::Always;
                    i += 1;
                    continue;
                }
                if s == "--md=auto" || s == "--markdown=auto" {
                    opts.md_mode = MdMode::Auto;
                    i += 1;
                    continue;
                }
                if s == "--md=never" || s == "--markdown=never" {
                    opts.md_mode = MdMode::Never;
                    i += 1;
                    continue;
                }
            }
            if b.len() > 1 && b[0] == b'+' && b[1..].iter().all(|c| c.is_ascii_digit()) {
                opts.start_line = std::str::from_utf8(&b[1..]).unwrap().parse().unwrap_or(1).max(1);
                i += 1;
                continue;
            }
            if b.len() > 1 && b[0] == b'-' {
                let mut j = 1;
                while j < b.len() {
                    match b[j] {
                        b'N' => opts.line_numbers = true,
                        b'S' => opts.chop_long = true,
                        b'i' => opts.smart_case = true,
                        b'I' => opts.ignore_case = true,
                        b'F' => opts.quit_if_one_screen = true,
                        b'X' => opts.no_init = true,
                        b'E' | b'e' => opts.quit_at_eof = true,
                        b'R' | b'r' | b'M' | b'm' | b'q' | b'Q' | b's' => {}
                        b'h' => {
                            if j + 1 < b.len() {
                                break;
                            }
                            if i + 1 < args.len() {
                                i += 1;
                                break;
                            }
                            eprintln!("Value is required after -h (--max-back-scroll)");
                            return ExitCode::FAILURE;
                        }
                        b'p' => {
                            let val = if j + 1 < b.len() {
                                String::from_utf8_lossy(&b[j + 1..]).into_owned()
                            } else if i + 1 < args.len() {
                                i += 1;
                                args[i].to_string_lossy().into_owned()
                            } else {
                                eprintln!("less: -p requires an argument");
                                return ExitCode::FAILURE;
                            };
                            opts.init_pattern = Some(val);
                            break;
                        }
                        _ => {}
                    }
                    j += 1;
                }
                i += 1;
                continue;
            }
            parsing = false;
        }
        files.push(PathBuf::from(&args[i]));
        i += 1;
    }

    let mut content = String::new();
    let label = if files.is_empty() {
        if let Err(e) = io::stdin().read_to_string(&mut content) {
            eprintln!("less: stdin: {e}");
            return ExitCode::FAILURE;
        }
        "(stdin)".to_string()
    } else {
        for p in &files {
            match File::open(p).and_then(|mut f| f.read_to_string(&mut content)) {
                Ok(_) => {}
                Err(e) => {
                    eprintln!("less: {}: {e}", p.display());
                    return ExitCode::FAILURE;
                }
            }
        }
        files[0].to_string_lossy().into_owned()
    };

    let use_md = match opts.md_mode {
        MdMode::Always => true,
        MdMode::Never => false,
        MdMode::Auto => files.iter().any(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown"))
                .unwrap_or(false)
        }),
    };

    let lines: Vec<String> = if use_md {
        let (_, cols) = term_size(io::stdout().as_raw_fd());
        let avail = if opts.line_numbers {
            cols.saturating_sub(7)
        } else {
            cols
        };
        markdown::render_markdown(&content, avail)
    } else {
        content.lines().map(String::from).collect()
    };
    run_pager(&lines, &label, &opts)
}

pub fn run(args: &[OsString]) -> ExitCode {
    run_common(args, false)
}

pub fn run_more(args: &[OsString]) -> ExitCode {
    run_common(args, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_forward_and_backward() {
        let lines = vec!["alpha".into(), "beta".into(), "gamma".into(), "beta2".into()];
        let re = Regex::new("beta").unwrap();
        assert_eq!(find_next(&lines, &re, 0, true), Some(1));
        assert_eq!(find_next(&lines, &re, 2, true), Some(3));
        assert_eq!(find_next(&lines, &re, 2, false), Some(1));
    }
}
