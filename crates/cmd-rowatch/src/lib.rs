//! `rowatch` — ROBUST periodic command watcher (inspired by Linux procps `watch(1)`).
//! Named `rowatch` (Rust-Only watch) to avoid colliding with FreeBSD's `/usr/sbin/watch` (`watch(8)`).

use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::{self, Read, Write};
use std::os::unix::io::AsRawFd;
use std::process::{Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use robust_core::term::{RawModeGuard, term_size_fd};
use robust_core::{char_display_width, str_display_width};

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_stop(_sig: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
}

fn print_help() {
    println!("usage: rowatch [-n seconds] [-d] [-t] [-e] [-g] [-x] [--help] command [args...]");
    println!();
    println!("ROBUST periodic command watcher (inspired by Linux procps watch(1)).");
    println!("Named 'rowatch' to avoid colliding with FreeBSD's watch(8) tty snoop utility.");
    println!();
    println!("Options:");
    println!("  -n, --interval <secs>  Seconds to wait between updates (default: 2.0, min: 0.1)");
    println!("  -d, --differences      Highlight differences between successive updates");
    println!("  -t, --no-title         Turn off header showing interval, command, and time");
    println!("  -e, --errexit          Exit if command has a non-zero exit code");
    println!("  -g, --chgexit          Exit when output from command changes");
    println!("  -x, --exec             Pass command directly to exec instead of /bin/sh -c");
    println!("  --help                 Display this help message");
}

fn current_time_str() -> String {
    let now = unsafe { libc::time(std::ptr::null_mut()) };
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe {
        libc::localtime_r(&now, &mut tm);
    }
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
}

fn get_hostname() -> String {
    let mut buf = [0u8; 256];
    let rc = unsafe { libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len()) };
    if rc == 0 {
        let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        String::from_utf8_lossy(&buf[..len]).into_owned()
    } else {
        String::new()
    }
}

fn run_target(cmd_args: &[String], direct_exec: bool) -> (String, i32) {
    let output = if direct_exec {
        Command::new(&cmd_args[0])
            .args(&cmd_args[1..])
            .stdin(Stdio::null())
            .output()
    } else {
        let joined = cmd_args.join(" ");
        Command::new("/bin/sh")
            .arg("-c")
            .arg(&joined)
            .stdin(Stdio::null())
            .output()
    };

    match output {
        Ok(out) => {
            let mut combined = String::from_utf8_lossy(&out.stdout).into_owned();
            if !out.stderr.is_empty() {
                combined.push_str(&String::from_utf8_lossy(&out.stderr));
            }
            (combined, out.status.code().unwrap_or(1))
        }
        Err(e) => (format!("rowatch: {}: {e}\n", cmd_args[0]), 127),
    }
}

fn render_diff_line(cur: &str, prev: Option<&str>, max_cols: usize, highlight: bool) -> String {
    let mut out = String::new();
    let mut col = 0usize;
    let mut in_rev = false;
    let prev_chars: Vec<char> = prev.map(|s| s.chars().collect()).unwrap_or_default();

    for (idx, c) in cur.chars().enumerate() {
        let cw = if c == '\t' {
            4 - (col % 4)
        } else {
            char_display_width(c)
        };
        if col + cw > max_cols {
            break;
        }
        let changed = highlight && prev.is_some() && prev_chars.get(idx) != Some(&c);
        if changed != in_rev {
            out.push_str(if changed { "\x1b[7m" } else { "\x1b[0m" });
            in_rev = changed;
        }
        if c == '\t' {
            for _ in 0..cw {
                out.push(' ');
            }
        } else {
            out.push(c);
        }
        col += cw;
    }
    if in_rev {
        out.push_str("\x1b[0m");
    }
    out
}

pub fn run(args: &[OsString]) -> ExitCode {
    let mut interval_secs = 2.0f64;
    let mut differences = false;
    let mut no_title = false;
    let mut errexit = false;
    let mut chgexit = false;
    let mut direct_exec = false;
    let mut cmd_args: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        let s = args[i].to_string_lossy();
        if !cmd_args.is_empty() {
            cmd_args.push(s.into_owned());
            i += 1;
            continue;
        }
        match s.as_ref() {
            "--help" | "-h" => {
                print_help();
                return ExitCode::SUCCESS;
            }
            "--" => {
                i += 1;
                while i < args.len() {
                    cmd_args.push(args[i].to_string_lossy().into_owned());
                    i += 1;
                }
                break;
            }
            "-d" | "--differences" => differences = true,
            "-t" | "--no-title" => no_title = true,
            "-e" | "--errexit" => errexit = true,
            "-g" | "--chgexit" => chgexit = true,
            "-x" | "--exec" => direct_exec = true,
            "-n" | "--interval" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("rowatch: option requires an argument -- n");
                    return ExitCode::FAILURE;
                }
                match args[i].to_string_lossy().parse::<f64>() {
                    Ok(v) if v.is_finite() && v > 0.0 => interval_secs = v.max(0.1),
                    _ => {
                        eprintln!("rowatch: invalid interval: {}", args[i].to_string_lossy());
                        return ExitCode::FAILURE;
                    }
                }
            }
            _ if s.starts_with("-n") && s.len() > 2 => {
                let val = &s[2..];
                match val.parse::<f64>() {
                    Ok(v) if v.is_finite() && v > 0.0 => interval_secs = v.max(0.1),
                    _ => {
                        eprintln!("rowatch: invalid interval: {val}");
                        return ExitCode::FAILURE;
                    }
                }
            }
            _ if s.starts_with('-') && s.len() > 1 => {
                eprintln!(
                    "rowatch: illegal option -- {}",
                    s.chars().nth(1).unwrap_or('?')
                );
                eprintln!("usage: rowatch [-n seconds] [-d] [-t] [-e] [-g] [-x] command [args...]");
                return ExitCode::FAILURE;
            }
            _ => cmd_args.push(s.into_owned()),
        }
        i += 1;
    }

    if cmd_args.is_empty() {
        eprintln!("usage: rowatch [-n seconds] [-d] [-t] [-e] [-g] [-x] command [args...]");
        return ExitCode::FAILURE;
    }

    STOP.store(false, Ordering::SeqCst);
    unsafe {
        libc::signal(libc::SIGINT, handle_stop as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, handle_stop as *const () as libc::sighandler_t);
    }

    let mut tty = OpenOptions::new().read(true).open("/dev/tty").ok();
    let _raw_guard = tty
        .as_ref()
        .and_then(|f| RawModeGuard::enter_raw(f.as_raw_fd()));

    let stdout = io::stdout();
    let mut out = stdout.lock();
    let _ = write!(out, "\x1b[?1049h\x1b[?25l");
    let _ = out.flush();

    let host = get_hostname();
    let cmd_display = cmd_args.join(" ");
    let wait_dur = Duration::from_secs_f64(interval_secs);

    let mut prev_output: Option<String> = None;
    let mut exit_code = ExitCode::SUCCESS;

    while !STOP.load(Ordering::SeqCst) {
        let (output, status) = run_target(&cmd_args, direct_exec);
        let (rows, cols) = term_size_fd(libc::STDOUT_FILENO).unwrap_or((24, 80));

        let _ = write!(out, "\x1b[?2026h\x1b[H");
        let mut cur_row = 1usize;

        if !no_title && rows >= 3 {
            let left = format!("Every {:.1}s: {cmd_display}", interval_secs);
            let right = if host.is_empty() {
                current_time_str()
            } else {
                format!("{host}: {}", current_time_str())
            };
            let lw = str_display_width(&left);
            let rw = str_display_width(&right);
            if lw + rw + 1 <= cols {
                let pad = cols - lw - rw;
                let _ = write!(out, "{left}{:pad$}{right}\x1b[K", "");
            } else {
                let trunc: String = left.chars().take(cols).collect();
                let _ = write!(out, "{trunc}\x1b[K");
            }
            let _ = write!(out, "\x1b[2;1H\x1b[K");
            cur_row = 3;
        }

        let prev_lines: Vec<&str> = prev_output
            .as_deref()
            .map(|s| s.lines().collect())
            .unwrap_or_default();
        let cur_lines: Vec<&str> = output.lines().collect();

        let body_rows = rows.saturating_sub(cur_row - 1);
        for i in 0..body_rows {
            let r = cur_row + i;
            let _ = write!(out, "\x1b[{r};1H");
            if let Some(line) = cur_lines.get(i) {
                let rendered = render_diff_line(
                    line,
                    prev_lines.get(i).copied(),
                    cols,
                    differences && prev_output.is_some(),
                );
                let _ = write!(out, "{rendered}\x1b[K");
            } else {
                let _ = write!(out, "\x1b[K");
            }
        }
        let _ = write!(out, "\x1b[?2026l");
        let _ = out.flush();

        if errexit && status != 0 {
            exit_code = ExitCode::from(status as u8);
            break;
        }
        if chgexit {
            if let Some(ref prev) = prev_output {
                if prev != &output {
                    break;
                }
            }
        }
        prev_output = Some(output);

        // Wait for interval while listening for 'q' or Ctrl-C
        let deadline = Instant::now() + wait_dur;
        while Instant::now() < deadline && !STOP.load(Ordering::SeqCst) {
            let rem_ms = deadline
                .saturating_duration_since(Instant::now())
                .as_millis()
                .min(100) as i32;
            if let Some(ref mut f) = tty {
                let mut pfd = libc::pollfd {
                    fd: f.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                let rc = unsafe { libc::poll(&mut pfd, 1, rem_ms) };
                if rc > 0 && (pfd.revents & libc::POLLIN) != 0 {
                    let mut b = [0u8; 1];
                    if f.read(&mut b).unwrap_or(0) > 0 && (b[0] == b'q' || b[0] == 0x03) {
                        STOP.store(true, Ordering::SeqCst);
                        break;
                    }
                }
            } else {
                std::thread::sleep(Duration::from_millis(rem_ms.max(1) as u64));
            }
        }
    }

    let _ = write!(out, "\x1b[0m\x1b[?25h\x1b[?1049l");
    let _ = out.flush();
    exit_code
}
