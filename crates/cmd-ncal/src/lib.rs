use std::ffi::{CString, OsString};
use std::os::unix::ffi::OsStrExt;
use std::process::ExitCode;

use robust_core::init_locale_time;

fn usage(is_cal: bool) -> ExitCode {
    if is_cal {
        eprintln!("usage: cal [-3jy] [[month] year]");
    } else {
        eprintln!("usage: ncal [-3CjMSwy] [[month] year]");
    }
    ExitCode::FAILURE
}

fn is_leap(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap(year) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

/// Day of week: 0 = Sunday, 1 = Monday, ..., 6 = Saturday (Sakamoto's algorithm)
fn weekday(year: i32, month: u32, day: u32) -> u32 {
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = if month < 3 { year - 1 } else { year };
    let w = (y + y / 4 - y / 100 + y / 400 + T[(month - 1) as usize] + day as i32) % 7;
    ((w + 7) % 7) as u32
}

fn day_of_year(year: i32, month: u32, day: u32) -> u32 {
    let mut sum = 0;
    for m in 1..month {
        sum += days_in_month(year, m);
    }
    sum + day
}

fn today_ym() -> (i32, u32) {
    let now = unsafe { libc::time(std::ptr::null_mut()) };
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe {
        libc::localtime_r(&now, &mut tm);
    }
    (tm.tm_year + 1900, (tm.tm_mon + 1) as u32)
}

fn locale_month_name(month: u32) -> String {
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    tm.tm_mon = (month - 1) as libc::c_int;
    tm.tm_mday = 1;
    let mut buf = [0u8; 64];
    let c_fmt = CString::new("%B").unwrap();
    let n = unsafe {
        libc::strftime(
            buf.as_mut_ptr() as *mut libc::c_char,
            buf.len(),
            c_fmt.as_ptr(),
            &tm,
        )
    };
    if n > 0 {
        String::from_utf8_lossy(&buf[..n]).into_owned()
    } else {
        const FALLBACK: [&str; 12] = [
            "January", "February", "March", "April", "May", "June", "July", "August", "September",
            "October", "November", "December",
        ];
        FALLBACK[(month - 1) as usize].to_string()
    }
}

fn render_cal_month(year: i32, month: u32, julian: bool, monday_first: bool, show_year: bool) -> Vec<String> {
    let col_w: usize = if julian { 4 } else { 3 };
    let width = col_w * 7 - 1;
    let title = if show_year {
        format!("{} {year}", locale_month_name(month))
    } else {
        locale_month_name(month)
    };
    let title_len = title.chars().count();
    let pad_left = width.saturating_sub(title_len) / 2;
    let mut lines = Vec::with_capacity(8);
    lines.push(format!("{}{title}", " ".repeat(pad_left)));

    let dow_names = if monday_first {
        ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"]
    } else {
        ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"]
    };
    let hdr = dow_names
        .iter()
        .map(|d| format!("{d:>w$}", w = col_w - 1))
        .collect::<Vec<_>>()
        .join(" ");
    lines.push(hdr);

    let first_dow = weekday(year, month, 1);
    let start_col = if monday_first {
        (first_dow + 6) % 7
    } else {
        first_dow
    } as usize;
    let ndays = days_in_month(year, month);

    let mut week_line = String::new();
    for _ in 0..start_col {
        week_line.push_str(&" ".repeat(col_w));
    }
    let mut col = start_col;
    for d in 1..=ndays {
        let num = if julian { day_of_year(year, month, d) } else { d };
        if col > 0 && !week_line.is_empty() && !week_line.ends_with(' ') {
            week_line.push(' ');
        }
        week_line.push_str(&format!("{num:>w$}", w = col_w - 1));
        if col < 6 {
            week_line.push(' ');
        }
        col += 1;
        if col == 7 {
            lines.push(week_line.trim_end().to_string());
            week_line.clear();
            col = 0;
        }
    }
    if !week_line.is_empty() {
        lines.push(week_line.trim_end().to_string());
    }
    while lines.len() < 8 {
        lines.push(String::new());
    }
    lines
}

fn render_ncal_month(year: i32, month: u32, monday_first: bool, show_year: bool) -> Vec<String> {
    let title = if show_year {
        format!("    {} {year}", locale_month_name(month))
    } else {
        format!("    {}", locale_month_name(month))
    };
    let dow_names = if monday_first {
        ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"]
    } else {
        ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"]
    };

    let mut grid = vec![vec![0u32; 6]; 7];
    let first_dow = weekday(year, month, 1);
    let start_row = if monday_first {
        (first_dow + 6) % 7
    } else {
        first_dow
    } as usize;
    let ndays = days_in_month(year, month);

    let mut r = start_row;
    let mut c = 0usize;
    for d in 1..=ndays {
        grid[r][c] = d;
        r += 1;
        if r == 7 {
            r = 0;
            c += 1;
        }
    }

    let mut lines = Vec::with_capacity(8);
    lines.push(title);
    for row in 0..7 {
        let mut s = format!("{} ", dow_names[row]);
        for col in 0..6 {
            if grid[row][col] == 0 {
                s.push_str("   ");
            } else {
                s.push_str(&format!("{:2} ", grid[row][col]));
            }
        }
        lines.push(s.trim_end().to_string());
    }
    lines
}

fn print_months_side_by_side(blocks: &[Vec<String>], col_width: usize) {
    let max_lines = blocks.iter().map(|b| b.len()).max().unwrap_or(0);
    for row in 0..max_lines {
        let mut line = String::new();
        for (bi, b) in blocks.iter().enumerate() {
            let cell = b.get(row).map(|s| s.as_str()).unwrap_or("");
            if bi > 0 {
                line.push_str("  ");
            }
            if bi + 1 < blocks.len() {
                let clen = cell.chars().count();
                line.push_str(cell);
                if clen < col_width {
                    line.push_str(&" ".repeat(col_width - clen));
                }
            } else {
                line.push_str(cell);
            }
        }
        println!("{}", line.trim_end());
    }
}

fn prev_ym(year: i32, month: u32) -> (i32, u32) {
    if month == 1 {
        (year - 1, 12)
    } else {
        (year, month - 1)
    }
}

fn next_ym(year: i32, month: u32) -> (i32, u32) {
    if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    }
}

fn run_common(args: &[OsString], default_cal: bool) -> ExitCode {
    init_locale_time();

    let prog = if default_cal { "cal" } else { "ncal" };
    let mut cal_mode = default_cal;
    let mut three_months = false;
    let mut whole_year = false;
    let mut julian = false;
    let mut monday_first = !default_cal;
    let mut operands: Vec<String> = Vec::new();

    for arg in args {
        let b = arg.as_bytes();
        if b.len() > 1 && b[0] == b'-' {
            for &ch in &b[1..] {
                match ch {
                    b'3' => three_months = true,
                    b'C' => cal_mode = true,
                    b'j' => julian = true,
                    b'M' => monday_first = true,
                    b'S' => monday_first = false,
                    b'y' => whole_year = true,
                    b'w' | b'h' => {}
                    other => {
                        eprintln!("{prog}: illegal option -- {}", other as char);
                        return usage(default_cal);
                    }
                }
            }
            continue;
        }
        operands.push(arg.to_string_lossy().into_owned());
    }

    let (cur_y, cur_m) = today_ym();
    let (year, month_opt) = match operands.len() {
        0 => (cur_y, if whole_year { None } else { Some(cur_m) }),
        1 => match operands[0].parse::<i32>() {
            Ok(y) if (1..=9999).contains(&y) => (y, None),
            _ => {
                eprintln!("cal: invalid year: {}", operands[0]);
                return ExitCode::FAILURE;
            }
        },
        2 => {
            let m: u32 = match operands[0].parse() {
                Ok(v) if (1..=12).contains(&v) => v,
                _ => {
                    eprintln!("cal: invalid month: {}", operands[0]);
                    return ExitCode::FAILURE;
                }
            };
            let y: i32 = match operands[1].parse() {
                Ok(v) if (1..=9999).contains(&v) => v,
                _ => {
                    eprintln!("cal: invalid year: {}", operands[1]);
                    return ExitCode::FAILURE;
                }
            };
            (y, Some(m))
        }
        _ => return usage(default_cal),
    };

    let col_w = if cal_mode {
        if julian { 27 } else { 20 }
    } else {
        21
    };

    if let Some(m) = month_opt {
        if three_months {
            let (py, pm) = prev_ym(year, m);
            let (ny, nm) = next_ym(year, m);
            let blocks = if cal_mode {
                vec![
                    render_cal_month(py, pm, julian, monday_first, true),
                    render_cal_month(year, m, julian, monday_first, true),
                    render_cal_month(ny, nm, julian, monday_first, true),
                ]
            } else {
                vec![
                    render_ncal_month(py, pm, monday_first, true),
                    render_ncal_month(year, m, monday_first, true),
                    render_ncal_month(ny, nm, monday_first, true),
                ]
            };
            print_months_side_by_side(&blocks, col_w);
        } else {
            let lines = if cal_mode {
                render_cal_month(year, m, julian, monday_first, true)
            } else {
                render_ncal_month(year, m, monday_first, true)
            };
            for l in lines {
                if !l.is_empty() {
                    println!("{l}");
                }
            }
        }
    } else {
        // Full year
        let per_row = if julian { 2 } else { 3 };
        println!("{:>32}", year);
        println!();
        for start_m in (1..=12).step_by(per_row) {
            let mut blocks = Vec::new();
            for m in start_m..(start_m + per_row).min(13) {
                if cal_mode {
                    blocks.push(render_cal_month(year, m as u32, julian, monday_first, false));
                } else {
                    blocks.push(render_ncal_month(year, m as u32, monday_first, false));
                }
            }
            print_months_side_by_side(&blocks, col_w);
            println!();
        }
    }

    ExitCode::SUCCESS
}

pub fn run(args: &[OsString]) -> ExitCode {
    run_common(args, false)
}

pub fn run_cal(args: &[OsString]) -> ExitCode {
    run_common(args, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_weekday_and_leap() {
        assert!(is_leap(2024));
        assert!(!is_leap(2025));
        assert_eq!(weekday(2026, 12, 25), 5); // Friday
    }
}
