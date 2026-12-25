use std::ffi::OsString;
use std::io::{self, Write};
use std::process::ExitCode;

use robust_core::CmdResult;

const NSTOPS: usize = 20;

const FORMATS: &[(&str, &[usize])] = &[
    ("a", &[1, 10, 16, 36, 72]),
    ("a2", &[1, 10, 16, 40, 72]),
    ("c", &[1, 8, 12, 16, 20, 55]),
    ("c2", &[1, 6, 10, 14, 49]),
    (
        "c3",
        &[1, 6, 10, 14, 18, 22, 26, 30, 34, 38, 42, 46, 50, 54, 58, 62, 67],
    ),
    ("f", &[1, 7, 11, 15, 19, 23]),
    (
        "p",
        &[1, 5, 9, 13, 17, 21, 25, 29, 33, 37, 41, 45, 49, 53, 57, 61],
    ),
    ("s", &[1, 10, 55]),
    ("u", &[1, 12, 20, 44]),
];

fn usage() -> ExitCode {
    eprintln!("usage: tabs [-n|-a|-a2|-c|-c2|-c3|-f|-p|-s|-u] [+m[n]] [-T type]");
    eprintln!("       tabs [-T type] [+[n]] n1,[n2,...]");
    ExitCode::FAILURE
}

fn parse_tab_list(arg: &str) -> Result<Vec<usize>, String> {
    let mut stops = Vec::new();
    let mut last = 0usize;
    for (idx, tok) in arg.split(',').enumerate() {
        if stops.len() >= NSTOPS {
            return Err(format!("too many tab stops (limit {NSTOPS})"));
        }
        if tok.is_empty() {
            return Err(format!("{tok}: invalid tab stop"));
        }
        let (is_rel, num_str) = if let Some(rest) = tok.strip_prefix('+') {
            (true, rest)
        } else {
            (false, tok)
        };
        let mut stop: usize = num_str
            .parse()
            .map_err(|_| format!("{tok}: invalid tab stop"))?;
        if stop == 0 {
            return Err(format!("{tok}: invalid tab stop"));
        }
        if is_rel {
            if idx == 0 {
                return Err(format!("{tok}: first tab may not be relative"));
            }
            stop = last.saturating_add(stop);
        }
        if last > stop {
            return Err("cannot go backwards".to_string());
        }
        last = stop;
        stops.push(stop);
    }
    Ok(stops)
}

fn tty_width() -> usize {
    let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
    if unsafe { libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut ws) } != -1
        && ws.ws_col > 0
    {
        ws.ws_col as usize
    } else {
        80
    }
}

pub fn run(args: &[OsString]) -> CmdResult {
    let mut inc: usize = 8;
    let mut stops: Option<Vec<usize>> = None;
    let mut i = 0;

    while i < args.len() {
        let s = args[i].to_string_lossy();
        if s == "--" {
            i += 1;
            break;
        }
        if let Some(rest) = s.strip_prefix('+') {
            let m_str = rest.strip_prefix('m').unwrap_or(rest);
            if !m_str.is_empty() && m_str.parse::<usize>().is_err() {
                eprintln!("tabs: {m_str}: invalid margin width");
                return ExitCode::FAILURE;
            }
            i += 1;
            continue;
        }
        if let Some(rest) = s.strip_prefix('-') {
            if rest.is_empty() {
                return usage();
            }
            if rest.as_bytes()[0].is_ascii_digit() {
                match rest.parse::<usize>() {
                    Ok(v) => inc = v,
                    Err(_) => {
                        eprintln!("tabs: {rest}: invalid increment");
                        return ExitCode::FAILURE;
                    }
                }
            } else if rest.starts_with('T') {
                if rest.len() == 1 {
                    i += 1;
                    if i >= args.len() {
                        return usage();
                    }
                }
            } else if let Some(&(_, preset)) = FORMATS.iter().find(|&&(name, _)| name == rest) {
                stops = Some(preset.to_vec());
            } else {
                eprintln!("tabs: illegal option -- {}", rest.chars().next().unwrap_or('?'));
                return usage();
            }
            i += 1;
            continue;
        }
        break;
    }

    if i < args.len() {
        if stops.is_some() || i + 1 < args.len() {
            return usage();
        }
        let s = args[i].to_string_lossy();
        match parse_tab_list(&s) {
            Ok(v) => stops = Some(v),
            Err(msg) => {
                eprintln!("tabs: {msg}");
                return ExitCode::FAILURE;
            }
        }
    }

    let cols = tty_width();
    let stdout = io::stdout();
    let mut out = stdout.lock();

    // ANSI/VT100 standard sequences: CR + TBC(3) clear all tabs + HTS(\x1bH) set tab
    let _ = out.write_all(b"\r\x1b[3g");

    if let Some(list) = stops {
        if !list.is_empty() {
            let _ = write!(out, "{:width$}\x1bH", "", width = list[0].saturating_sub(1));
            for w in list.windows(2) {
                let _ = write!(out, "{:width$}\x1bH", "", width = w[1].saturating_sub(w[0]));
            }
        }
    } else if inc > 0 {
        for _ in 0..(cols / inc) {
            let _ = write!(out, "\x1bH{:width$}", "", width = inc);
        }
        let _ = out.write_all(b"\x1bH");
    }

    let _ = out.write_all(b"\r");
    let _ = out.flush();
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_absolute_and_relative_tab_lists() {
        assert_eq!(parse_tab_list("1,5,9").unwrap(), vec![1, 5, 9]);
        assert_eq!(parse_tab_list("1,+4,+4").unwrap(), vec![1, 5, 9]);
        assert!(parse_tab_list("+4,8").is_err());
        assert!(parse_tab_list("10,5").is_err());
    }
}
