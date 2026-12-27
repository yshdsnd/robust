use std::ffi::{CString, OsString};
use std::os::unix::ffi::OsStrExt;
use std::process::ExitCode;

use robust_core::init_locale_time;

fn usage(is_cal: bool) -> ExitCode {
    if is_cal {
        eprintln!("usage: cal [-3hjy] [-A number] [-B number] [-d yyyy-mm] [-m month] [[month] year]");
    } else {
        eprintln!(
            "usage: ncal [-3ChjMNwSy] [-A number] [-B number] [-d yyyy-mm] [-m month] [[month] year]"
        );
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
            "January",
            "February",
            "March",
            "April",
            "May",
            "June",
            "July",
            "August",
            "September",
            "October",
            "November",
            "December",
        ];
        FALLBACK[(month - 1) as usize].to_string()
    }
}

fn shift_ym(year: i32, month: u32, delta: i32) -> (i32, u32) {
    let total = year * 12 + (month as i32 - 1) + delta;
    let y = total.div_euclid(12);
    let m = (total.rem_euclid(12) + 1) as u32;
    (y, m)
}

fn parse_month_str(s: &str) -> Option<u32> {
    if let Ok(v) = s.parse::<u32>() {
        if (1..=12).contains(&v) {
            return Some(v);
        }
        return None;
    }
    let lower = s.to_ascii_lowercase();
    const NAMES: [&str; 12] = [
        "january",
        "february",
        "march",
        "april",
        "may",
        "june",
        "july",
        "august",
        "september",
        "october",
        "november",
        "december",
    ];
    for (i, name) in NAMES.iter().enumerate() {
        if name.starts_with(&lower) && lower.len() >= 3 {
            return Some((i + 1) as u32);
        }
    }
    None
}

fn parse_date_override(s: &str) -> Option<(i32, u32)> {
    let (ys, ms) = s.split_once('.').or_else(|| s.split_once('-'))?;
    let y: i32 = ys.parse().ok()?;
    let m: u32 = ms.parse().ok()?;
    if (1..=9999).contains(&y) && (1..=12).contains(&m) {
        Some((y, m))
    } else {
        None
    }
}

/// Render one month in FreeBSD `cal` (`-C` / backwards) layout.
/// Each line is padded to `inner_w + 2` (22 for non-Julian, 29 for Julian).
fn render_cal_month(
    year: i32,
    month: u32,
    julian: bool,
    monday_first: bool,
    show_year: bool,
) -> Vec<String> {
    let inner_w: usize = if julian { 27 } else { 20 };
    let total_w: usize = inner_w + 2;
    let day_w: usize = if julian { 3 } else { 2 };

    let title = if show_year {
        format!("{} {year}", locale_month_name(month))
    } else {
        locale_month_name(month)
    };
    let title_len = title.chars().count();
    let pad_left = inner_w.saturating_sub(title_len) / 2;
    let pad_right = total_w.saturating_sub(pad_left + title_len);
    let mut lines = Vec::with_capacity(8);
    lines.push(format!(
        "{}{title}{}",
        " ".repeat(pad_left),
        " ".repeat(pad_right)
    ));

    let dow_names = if monday_first {
        ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"]
    } else {
        ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"]
    };
    let hdr = dow_names
        .iter()
        .map(|d| format!("{d:>day_w$}"))
        .collect::<Vec<_>>()
        .join(" ");
    lines.push(format!("{hdr}  "));

    let first_dow = weekday(year, month, 1);
    let start_col = if monday_first {
        (first_dow + 6) % 7
    } else {
        first_dow
    } as usize;
    let ndays = days_in_month(year, month);

    let mut grid = [[0u32; 7]; 6];
    let mut r = 0usize;
    let mut c = start_col;
    for d in 1..=ndays {
        grid[r][c] = if julian { day_of_year(year, month, d) } else { d };
        c += 1;
        if c == 7 {
            c = 0;
            r += 1;
        }
    }

    for week in &grid {
        let mut s = String::with_capacity(total_w);
        for (ci, &val) in week.iter().enumerate() {
            if ci > 0 {
                s.push(' ');
            }
            if val == 0 {
                s.push_str(&" ".repeat(day_w));
            } else {
                s.push_str(&format!("{val:>day_w$}"));
            }
        }
        s.push_str("  ");
        lines.push(s);
    }
    lines
}

/// Render a row of months in FreeBSD `ncal` (`-N` / regular vertical) layout.
fn render_ncal_row(
    months: &[(i32, u32)],
    julian: bool,
    monday_first: bool,
    show_year: bool,
) -> Vec<String> {
    let day_w: usize = if julian { 3 } else { 2 };
    let cell_w: usize = day_w + 1; // leading space + day_w
    let month_w: usize = cell_w * 6; // 18 for non-Julian, 24 for Julian

    let dow_names = if monday_first {
        ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"]
    } else {
        ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"]
    };

    // Build grids for each month in this row
    let mut grids: Vec<[[u32; 6]; 7]> = Vec::with_capacity(months.len());
    let mut title_line = String::from("    ");
    for &(year, month) in months {
        let title = if show_year {
            format!("{} {year}", locale_month_name(month))
        } else {
            locale_month_name(month)
        };
        let tlen = title.chars().count();
        title_line.push_str(&title);
        if tlen < month_w {
            title_line.push_str(&" ".repeat(month_w - tlen));
        }

        let mut grid = [[0u32; 6]; 7];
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
            grid[r][c] = if julian { day_of_year(year, month, d) } else { d };
            r += 1;
            if r == 7 {
                r = 0;
                c += 1;
            }
        }
        grids.push(grid);
    }

    let mut lines = Vec::with_capacity(8);
    lines.push(title_line);
    for row in 0..7 {
        let mut s = String::from(dow_names[row]);
        for grid in &grids {
            for col in 0..6 {
                let val = grid[row][col];
                if val == 0 {
                    s.push_str(&" ".repeat(cell_w));
                } else {
                    s.push(' ');
                    s.push_str(&format!("{val:>day_w$}"));
                }
            }
        }
        lines.push(s);
    }
    lines
}

fn print_months(
    months: &[(i32, u32)],
    cal_mode: bool,
    julian: bool,
    monday_first: bool,
) {
    if months.is_empty() {
        return;
    }
    let per_row: usize = if cal_mode {
        if julian { 2 } else { 3 }
    } else if julian {
        3
    } else {
        4
    };

    let use_year_header =
        months.len() >= per_row && ((months[0].1 as usize - 1) % per_row == 0);

    let year_col: usize = if cal_mode {
        if julian { 29 } else { 32 }
    } else {
        38
    };

    let mut prev_year: Option<i32> = None;
    for (row_idx, chunk) in months.chunks(per_row).enumerate() {
        if row_idx > 0 {
            println!();
        }
        if use_year_header && prev_year != Some(chunk[0].0) {
            println!("{:>year_col$}", chunk[0].0);
            prev_year = Some(chunk[0].0);
        }
        let show_year = !use_year_header;
        if cal_mode {
            let blocks: Vec<Vec<String>> = chunk
                .iter()
                .map(|&(y, m)| render_cal_month(y, m, julian, monday_first, show_year))
                .collect();
            for line_idx in 0..8 {
                let mut line = String::new();
                for b in &blocks {
                    line.push_str(&b[line_idx]);
                }
                println!("{line}");
            }
        } else {
            let lines = render_ncal_row(chunk, julian, monday_first, show_year);
            for l in lines {
                println!("{l}");
            }
        }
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
    let mut after: Option<i32> = None;
    let mut before: Option<i32> = None;
    let mut opt_month: Option<u32> = None;
    let mut date_override: Option<(i32, u32)> = None;
    let mut operands: Vec<String> = Vec::new();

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
            if b.len() > 1 && b[0] == b'-' {
                let mut j = 1;
                while j < b.len() {
                    let take_arg = |j: usize, b: &[u8], i: &mut usize| -> Option<String> {
                        if j + 1 < b.len() {
                            Some(String::from_utf8_lossy(&b[j + 1..]).into_owned())
                        } else if *i + 1 < args.len() {
                            *i += 1;
                            Some(args[*i].to_string_lossy().into_owned())
                        } else {
                            None
                        }
                    };
                    match b[j] {
                        b'3' => three_months = true,
                        b'C' => {
                            cal_mode = true;
                            monday_first = false;
                        }
                        b'N' => {
                            cal_mode = false;
                            monday_first = true;
                        }
                        b'j' => julian = true,
                        b'M' => monday_first = true,
                        b'S' => monday_first = false,
                        b'y' => whole_year = true,
                        b'w' | b'h' => {}
                        b'A' => {
                            let Some(val) = take_arg(j, b, &mut i) else {
                                return usage(default_cal);
                            };
                            match val.parse::<i32>() {
                                Ok(n) if n >= 0 => after = Some(n),
                                _ => {
                                    eprintln!("{prog}: invalid number of months: {val}");
                                    return ExitCode::FAILURE;
                                }
                            }
                            break;
                        }
                        b'B' => {
                            let Some(val) = take_arg(j, b, &mut i) else {
                                return usage(default_cal);
                            };
                            match val.parse::<i32>() {
                                Ok(n) if n >= 0 => before = Some(n),
                                _ => {
                                    eprintln!("{prog}: invalid number of months: {val}");
                                    return ExitCode::FAILURE;
                                }
                            }
                            break;
                        }
                        b'd' => {
                            let Some(val) = take_arg(j, b, &mut i) else {
                                return usage(default_cal);
                            };
                            match parse_date_override(&val) {
                                Some(ym) => date_override = Some(ym),
                                None => {
                                    eprintln!("{prog}: invalid date: {val}");
                                    return ExitCode::FAILURE;
                                }
                            }
                            break;
                        }
                        b'm' => {
                            let Some(val) = take_arg(j, b, &mut i) else {
                                return usage(default_cal);
                            };
                            match parse_month_str(&val) {
                                Some(m) => opt_month = Some(m),
                                None => {
                                    eprintln!("{prog}: {val} is neither a month number (1..12) nor a name");
                                    return ExitCode::FAILURE;
                                }
                            }
                            break;
                        }
                        other => {
                            eprintln!("{prog}: illegal option -- {}", other as char);
                            return usage(default_cal);
                        }
                    }
                    j += 1;
                }
                i += 1;
                continue;
            }
        }
        operands.push(args[i].to_string_lossy().into_owned());
        i += 1;
    }

    // Validate option combinations (matching FreeBSD ncal diagnostics)
    if three_months && whole_year {
        eprintln!("{prog}: -3 together with -y is not supported.");
        return ExitCode::FAILURE;
    }
    if three_months && (after.is_some() || before.is_some()) {
        eprintln!("{prog}: -3 together with -A and -B is not supported.");
        return ExitCode::FAILURE;
    }
    if whole_year && opt_month.is_some() {
        eprintln!("{prog}: -y together with -m is not supported.");
        return ExitCode::FAILURE;
    }
    if whole_year && (after.is_some() || before.is_some()) {
        eprintln!("{prog}: -y together a -A or -B is not supported.");
        return ExitCode::FAILURE;
    }

    let (cur_y, cur_m) = date_override.unwrap_or_else(today_ym);

    let (year, month_opt) = match operands.len() {
        0 => {
            if whole_year {
                (cur_y, None)
            } else if let Some(m) = opt_month {
                (cur_y, Some(m))
            } else {
                (cur_y, Some(cur_m))
            }
        }
        1 => match operands[0].parse::<i32>() {
            Ok(y) if (1..=9999).contains(&y) => {
                if three_months && opt_month.is_none() {
                    eprintln!(
                        "{prog}: -3 together with a given year but no given month is not supported."
                    );
                    return ExitCode::FAILURE;
                }
                if let Some(m) = opt_month {
                    (y, Some(m))
                } else {
                    (y, None)
                }
            }
            _ => {
                eprintln!("{prog}: year {} not in range 1..9999", operands[0]);
                return ExitCode::FAILURE;
            }
        },
        2 => {
            if opt_month.is_some() {
                eprintln!("{prog}: -m together with a given month is not supported.");
                return ExitCode::FAILURE;
            }
            if whole_year {
                eprintln!("{prog}: -y together a given month is not supported.");
                return ExitCode::FAILURE;
            }
            let Some(m) = parse_month_str(&operands[0]) else {
                eprintln!(
                    "{prog}: {} is neither a month number (1..12) nor a name",
                    operands[0]
                );
                return ExitCode::FAILURE;
            };
            let y: i32 = match operands[1].parse() {
                Ok(v) if (1..=9999).contains(&v) => v,
                _ => {
                    eprintln!("{prog}: year {} not in range 1..9999", operands[1]);
                    return ExitCode::FAILURE;
                }
            };
            (y, Some(m))
        }
        _ => return usage(default_cal),
    };

    let months: Vec<(i32, u32)> = if let Some(m) = month_opt {
        let b = if three_months { 1 } else { before.unwrap_or(0) };
        let a = if three_months { 1 } else { after.unwrap_or(0) };
        (-b..=a).map(|d| shift_ym(year, m, d)).collect()
    } else {
        (1..=12).map(|m| (year, m)).collect()
    };

    print_months(&months, cal_mode, julian, monday_first);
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
