use std::ffi::OsString;
use std::io::{self, BufRead, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::process::ExitCode;

use robust_core::init_locale_time;

fn usage() -> ExitCode {
    eprintln!("usage: pr [+page] [-col] [-adFfmrtx] [-h header] [-l lines] [-n[sep[digits]]] [-o offset] [-s[char]] [-w width] [file ...]");
    ExitCode::FAILURE
}

fn current_date_header() -> String {
    let now = robust_core::time::now_epoch_secs();
    robust_core::time::format_local(now, "%b %e %H:%M %Y").unwrap_or_default()
}

fn read_lines(path: &PathBuf) -> io::Result<Vec<String>> {
    let reader = robust_core::io_util::open_buf_input(path)?;
    let mut out = Vec::new();
    for line in reader.lines() {
        out.push(line?);
    }
    Ok(out)
}

pub fn run(args: &[OsString]) -> ExitCode {
    init_locale_time();

    let mut cols = 1usize;
    let mut across = false;       // -a
    let mut merge = false;        // -m
    let mut double_space = false; // -d
    let mut omit_headers = false; // -t
    let mut form_feed = false;    // -f / -F
    let mut page_len = 66usize;   // -l
    let mut page_width = 72usize; // -w
    let mut offset = 0usize;      // -o
    let mut start_page = 1usize;  // +page
    let mut custom_hdr: Option<String> = None; // -h
    let mut line_numbers = false; // -n
    let mut col_sep: Option<String> = None; // -s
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
            if b.len() > 1 && b[0] == b'+' && b[1..].iter().all(|c| c.is_ascii_digit()) {
                start_page = std::str::from_utf8(&b[1..]).unwrap().parse().unwrap_or(1).max(1);
                i += 1;
                continue;
            }
            if b.len() > 1 && b[0] == b'-' {
                if b[1..].iter().all(|c| c.is_ascii_digit()) {
                    cols = std::str::from_utf8(&b[1..]).unwrap().parse().unwrap_or(1).max(1);
                    i += 1;
                    continue;
                }
                let mut j = 1;
                while j < b.len() {
                    match b[j] {
                        b'a' => across = true,
                        b'd' => double_space = true,
                        b'f' | b'F' => form_feed = true,
                        b'm' => merge = true,
                        b't' => omit_headers = true,
                        b'r' => {}
                        b'n' => {
                            line_numbers = true;
                            break;
                        }
                        b's' => {
                            if j + 1 < b.len() {
                                col_sep = Some(String::from_utf8_lossy(&b[j + 1..]).into_owned());
                            } else {
                                col_sep = Some("\t".to_string());
                            }
                            break;
                        }
                        b'h' | b'l' | b'o' | b'w' => {
                            let opt = b[j];
                            let val = if j + 1 < b.len() {
                                String::from_utf8_lossy(&b[j + 1..]).into_owned()
                            } else if i + 1 < args.len() {
                                i += 1;
                                args[i].to_string_lossy().into_owned()
                            } else {
                                return usage();
                            };
                            match opt {
                                b'h' => custom_hdr = Some(val),
                                b'l' => page_len = val.parse().unwrap_or(66),
                                b'o' => offset = val.parse().unwrap_or(0),
                                b'w' => page_width = val.parse().unwrap_or(72).max(1),
                                _ => unreachable!(),
                            }
                            break;
                        }
                        other => {
                            eprintln!("pr: illegal option -- {}", other as char);
                            return usage()
                        }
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

    if files.is_empty() {
        files.push(PathBuf::from("-"));
    }

    let date_str = current_date_header();
    let indent = " ".repeat(offset);
    let body_lines_per_page = if omit_headers {
        page_len.max(1)
    } else {
        page_len.saturating_sub(10).max(1)
    };
    let effective_per_page = if double_space {
        (body_lines_per_page / 2).max(1)
    } else {
        body_lines_per_page
    };

    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());

    let emit_page = |out: &mut io::BufWriter<io::StdoutLock<'_>>,
                     page_no: usize,
                     hdr_title: &str,
                     body: &[String]| {
        if page_no < start_page {
            return;
        }
        if !omit_headers {
            let _ = writeln!(out);
            let _ = writeln!(out);
            let _ = writeln!(out, "{indent}{date_str}  {hdr_title}  Page {page_no}");
            let _ = writeln!(out);
            let _ = writeln!(out);
        }
        for line in body {
            let _ = writeln!(out, "{indent}{line}");
            if double_space {
                let _ = writeln!(out);
            }
        }
        if !omit_headers {
            if form_feed {
                let _ = write!(out, "\x0c");
            } else {
                let printed = body.len() * if double_space { 2 } else { 1 };
                for _ in printed..body_lines_per_page {
                    let _ = writeln!(out);
                }
                for _ in 0..5 {
                    let _ = writeln!(out);
                }
            }
        }
    };

    let pad_to_col = |s: &mut String, cur_col: usize, target_col: usize| {
        if cur_col >= target_col {
            return;
        }
        let mut col = cur_col;
        while (col / 8 + 1) * 8 <= target_col {
            s.push('\t');
            col = (col / 8 + 1) * 8;
        }
        while col < target_col {
            s.push(' ');
            col += 1;
        }
    };

    if merge {
        let mut all_files = Vec::new();
        for f in &files {
            match read_lines(f) {
                Ok(l) => all_files.push(l),
                Err(e) => {
                    eprintln!("pr: {}: {e}", f.display());
                    return ExitCode::FAILURE;
                }
            }
        }
        let max_lines = all_files.iter().map(|v| v.len()).max().unwrap_or(0);
        let ncols = all_files.len().max(1);
        let col_w = page_width / ncols;
        let mut merged = Vec::with_capacity(max_lines);
        for row in 0..max_lines {
            let mut s = String::new();
            let mut cur_col = 0usize;
            for (ci, fl) in all_files.iter().enumerate() {
                let cell = fl.get(row).map(|x| x.as_str()).unwrap_or("");
                if let Some(ref sep) = col_sep {
                    if ci > 0 {
                        s.push_str(sep);
                    }
                    s.push_str(cell);
                } else {
                    if ci > 0 {
                        let target_col = ci * col_w;
                        pad_to_col(&mut s, cur_col, target_col);
                        cur_col = cur_col.max(target_col);
                    }
                    let truncated: String = if ci + 1 == ncols {
                        cell.to_string()
                    } else {
                        cell.chars().take(col_w).collect()
                    };
                    cur_col += truncated.chars().count();
                    s.push_str(&truncated);
                }
            }
            merged.push(s.trim_end_matches(' ').to_string());
        }
        let hdr = custom_hdr.as_deref().unwrap_or("");
        for (pi, chunk) in merged.chunks(effective_per_page).enumerate() {
            emit_page(&mut out, pi + 1, hdr, chunk);
        }
        let _ = out.flush();
        return ExitCode::SUCCESS;
    }

    let mut had_err = false;
    for f in &files {
        let raw_lines = match read_lines(f) {
            Ok(l) => l,
            Err(e) => {
                eprintln!("pr: {}: {e}", f.display());
                had_err = true;
                continue;
            }
        };
        let numbered: Vec<String> = if line_numbers {
            raw_lines
                .into_iter()
                .enumerate()
                .map(|(idx, l)| format!("{:5}\t{l}", idx + 1))
                .collect()
        } else {
            raw_lines
        };

        let title = custom_hdr.as_deref().unwrap_or_else(|| {
            if f.as_os_str() == "-" {
                ""
            } else {
                f.to_str().unwrap_or("")
            }
        });

        if cols == 1 {
            for (pi, chunk) in numbered.chunks(effective_per_page).enumerate() {
                emit_page(&mut out, pi + 1, title, chunk);
            }
        } else {
            let items_per_page = effective_per_page * cols;
            let col_w = (page_width / cols).max(1);
            for (pi, page_items) in numbered.chunks(items_per_page).enumerate() {
                let nrows = page_items.len().div_ceil(cols);
                let mut page_lines = Vec::with_capacity(nrows);
                for r in 0..nrows {
                    let mut row_s = String::new();
                    let mut cur_col = 0usize;
                    for c in 0..cols {
                        let idx = if across { r * cols + c } else { c * nrows + r };
                        if idx < page_items.len() {
                            let cell = &page_items[idx];
                            if let Some(ref sep) = col_sep {
                                if c > 0 {
                                    row_s.push_str(sep);
                                }
                                row_s.push_str(cell);
                            } else {
                                if c > 0 {
                                    let target_col = c * col_w;
                                    pad_to_col(&mut row_s, cur_col, target_col);
                                    cur_col = cur_col.max(target_col);
                                }
                                let truncated: String = if c + 1 == cols {
                                    cell.to_string()
                                } else {
                                    cell.chars().take(col_w).collect()
                                };
                                cur_col += truncated.chars().count();
                                row_s.push_str(&truncated);
                            }
                        }
                    }
                    page_lines.push(row_s.trim_end().to_string());
                }
                emit_page(&mut out, pi + 1, title, &page_lines);
            }
        }
    }

    let _ = out.flush();
    if had_err {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
