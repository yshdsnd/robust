use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use robust_core::color::ColorMode;
use robust_core::{json_quote, stdout_is_tty};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiffFormat {
    Normal,
    Unified(usize),
    Context(usize),
    Ed,
    ForwardEd,
    Rcs,
    SideBySide,
    Brief,
    Ifdef,
    GroupFormat,
}

impl DiffFormat {
    fn kind_id(self) -> u8 {
        match self {
            DiffFormat::Normal => 0,
            DiffFormat::Unified(_) => 1,
            DiffFormat::Context(_) => 2,
            DiffFormat::Ed => 3,
            DiffFormat::ForwardEd => 4,
            DiffFormat::Rcs => 5,
            DiffFormat::SideBySide => 6,
            DiffFormat::Brief => 7,
            DiffFormat::Ifdef => 8,
            DiffFormat::GroupFormat => 9,
        }
    }
}

struct Options {
    format: DiffFormat,
    format_set: Option<DiffFormat>,
    brief: bool,                   // -q
    report_identical: bool,        // -s
    ignore_case: bool,             // -i
    ignore_space_change: bool,     // -b
    ignore_all_space: bool,        // -w
    ignore_blank_lines: bool,      // -B
    recursive: bool,               // -r
    new_file: bool,                // -N
    text_mode: bool,               // -a
    show_c_function: bool,         // -p
    strip_trailing_cr: bool,       // --strip-trailing-cr
    expand_tabs: bool,             // -t
    tabsize: usize,                // --tabsize
    width: usize,                  // -W
    suppress_common_lines: bool,   // --suppress-common-lines
    no_dereference: bool,          // --no-dereference
    ignore_file_name_case: bool,   // --ignore-file-name-case
    paginate: bool,                // -l
    ifdef_name: Option<String>,    // -D
    changed_group_fmt: Option<String>,
    old_group_fmt: Option<String>,
    new_group_fmt: Option<String>,
    unchanged_group_fmt: Option<String>,
    labels: Vec<String>, // -L / --label
    color: bool,
    json: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Edit {
    Equal(usize, usize), // (old_idx, new_idx)
    Delete(usize),       // old_idx
    Insert(usize),       // new_idx
}

fn usage() -> ExitCode {
    eprintln!(
        "usage: diff [-abBceflNnpqrstuwy] [-C num | -U num] [-D name] [-L label] [-W num] [--color[=when]] file1 file2"
    );
    ExitCode::from(2)
}

fn print_help() {
    println!(
        "usage: diff [-abBceflNnpqrstuwy] [-C num | -U num] [-D name] [-L label] [-W num] [--color[=when]] file1 file2"
    );
    println!();
    println!("ROBUST extensions:");
    println!("  --json                       Output diff hunks as JSON");
    println!("  --help                       Display this help message");
}

fn fmt_io_err(e: &io::Error) -> String {
    let s = e.to_string();
    if let Some(pos) = s.rfind(" (os error ") {
        s[..pos].to_string()
    } else {
        s
    }
}

fn set_format(opts: &mut Options, fmt: DiffFormat) -> Result<(), String> {
    if let Some(prev) = opts.format_set {
        if prev.kind_id() != fmt.kind_id() {
            return Err("conflicting output style options".to_string());
        }
    }
    opts.format = fmt;
    opts.format_set = Some(fmt);
    if matches!(fmt, DiffFormat::Brief) {
        opts.brief = true;
    }
    Ok(())
}

fn parse_context_num(val: &str, min: i64) -> Result<usize, String> {
    let n: i64 = val
        .parse()
        .map_err(|_| format!("invalid context length: {val}"))?;
    if n < min {
        return Err(format!("context length is too small: {val}"));
    }
    if n > i32::MAX as i64 {
        return Err(format!("context length is too large: {val}"));
    }
    Ok(n as usize)
}

fn format_timestamp(path: &Path) -> String {
    if path == Path::new("-") {
        return String::new();
    }
    let Ok(meta) = fs::metadata(path) else {
        return String::new();
    };
    let secs = meta.mtime() as libc::time_t;
    let nsec = meta.mtime_nsec();
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let res = unsafe { libc::localtime_r(&secs, &mut tm) };
    if res.is_null() {
        return String::new();
    }
    let gmtoff = tm.tm_gmtoff;
    let sign = if gmtoff < 0 { '-' } else { '+' };
    let abs_off = gmtoff.unsigned_abs();
    let off_h = abs_off / 3600;
    let off_m = (abs_off % 3600) / 60;
    format!(
        "\t{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:09} {}{:02}{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec,
        nsec,
        sign,
        off_h,
        off_m
    )
}

fn expand_tabs_line(line: &str, tabsize: usize) -> String {
    let ts = tabsize.max(1);
    let mut out = String::with_capacity(line.len());
    let mut col = 0usize;
    for ch in line.chars() {
        if ch == '\t' {
            let spaces = ts - (col % ts);
            for _ in 0..spaces {
                out.push(' ');
            }
            col += spaces;
        } else {
            out.push(ch);
            col += 1;
        }
    }
    out
}

fn display_line(line: &str, opts: &Options) -> String {
    if opts.expand_tabs {
        expand_tabs_line(line, opts.tabsize)
    } else {
        line.to_string()
    }
}

fn normalize_line(line: &str, opts: &Options) -> String {
    let mut s = if opts.ignore_all_space {
        line.chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
    } else if opts.ignore_space_change {
        let mut out = String::with_capacity(line.len());
        let mut in_ws = false;
        for c in line.chars() {
            if c.is_whitespace() {
                if !in_ws {
                    out.push(' ');
                    in_ws = true;
                }
            } else {
                out.push(c);
                in_ws = false;
            }
        }
        out.trim_end().to_string()
    } else {
        line.to_string()
    };
    if opts.ignore_case {
        s = s.to_lowercase();
    }
    s
}

/// Myers O(ND) shortest edit script on normalized line keys.
fn myers_diff(a: &[String], b: &[String]) -> Vec<Edit> {
    let n = a.len();
    let m = b.len();
    let max_d = n + m;
    if max_d == 0 {
        return Vec::new();
    }
    let offset = max_d as isize;
    let mut v = vec![0usize; 2 * max_d + 1];
    let mut trace: Vec<Vec<usize>> = Vec::new();

    'outer: for d in 0..=max_d {
        trace.push(v.clone());
        let d_i = d as isize;
        let mut k = -d_i;
        while k <= d_i {
            let idx = (k + offset) as usize;
            let mut x = if k == -d_i || (k != d_i && v[idx - 1] < v[idx + 1]) {
                v[idx + 1]
            } else {
                v[idx - 1] + 1
            };
            let mut y = (x as isize - k) as usize;
            while x < n && y < m && a[x] == b[y] {
                x += 1;
                y += 1;
            }
            v[idx] = x;
            if x >= n && y >= m {
                break 'outer;
            }
            k += 2;
        }
    }

    // Backtrack
    let mut edits = Vec::new();
    let mut x = n;
    let mut y = m;
    for d in (0..trace.len()).rev() {
        let v_prev = &trace[d];
        let d_i = d as isize;
        let k = x as isize - y as isize;
        let idx = (k + offset) as usize;
        let prev_k = if d == 0 {
            0
        } else if k == -d_i || (k != d_i && v_prev[idx - 1] < v_prev[idx + 1]) {
            k + 1
        } else {
            k - 1
        };
        let prev_x = if d == 0 {
            0
        } else {
            v_prev[(prev_k + offset) as usize]
        };
        let prev_y = (prev_x as isize - prev_k) as usize;

        while x > prev_x && y > prev_y {
            x -= 1;
            y -= 1;
            edits.push(Edit::Equal(x, y));
        }
        if d > 0 {
            if x == prev_x {
                y -= 1;
                edits.push(Edit::Insert(y));
            } else {
                x -= 1;
                edits.push(Edit::Delete(x));
            }
        }
    }
    edits.reverse();
    edits
}

fn split_lines(bytes: &[u8], strip_cr: bool) -> (Vec<String>, bool) {
    if bytes.is_empty() {
        return (Vec::new(), true);
    }
    let trailing_nl = bytes.ends_with(b"\n");
    let slice = if trailing_nl {
        &bytes[..bytes.len() - 1]
    } else {
        bytes
    };
    let lines = slice
        .split(|&b| b == b'\n')
        .map(|l| {
            let l = if strip_cr && l.ends_with(b"\r") {
                &l[..l.len() - 1]
            } else {
                l
            };
            String::from_utf8_lossy(l).into_owned()
        })
        .collect();
    (lines, trailing_nl)
}

fn is_binary(bytes: &[u8]) -> bool {
    bytes.contains(&0)
}

fn read_input(path: &Path, allow_missing: bool) -> io::Result<Vec<u8>> {
    if path == Path::new("-") {
        let mut buf = Vec::new();
        io::stdin().read_to_end(&mut buf)?;
        return Ok(buf);
    }
    match fs::read(path) {
        Ok(b) => Ok(b),
        Err(e) if allow_missing && e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

fn is_blank_block(edits: &[Edit], a: &[String], b: &[String]) -> bool {
    edits.iter().all(|&e| match e {
        Edit::Delete(i) => a[i].is_empty(),
        Edit::Insert(j) => b[j].is_empty(),
        Edit::Equal(_, _) => true,
    })
}

fn find_change_spans(
    edits: &[Edit],
    a: &[String],
    b: &[String],
    opts: &Options,
) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut i = 0;
    while i < edits.len() {
        if matches!(edits[i], Edit::Equal(_, _)) {
            i += 1;
            continue;
        }
        let start = i;
        while i < edits.len() && !matches!(edits[i], Edit::Equal(_, _)) {
            i += 1;
        }
        if opts.ignore_blank_lines && is_blank_block(&edits[start..i], a, b) {
            continue;
        }
        spans.push((start, i));
    }
    spans
}

fn is_c_func_line(line: &str) -> bool {
    let Some(first) = line.as_bytes().first().copied() else {
        return false;
    };
    first.is_ascii_alphabetic()
        || first == b'_'
        || first == b'$'
        || ((first == b'-' || first == b'+') && line.len() > 1)
}

fn find_c_function(a: &[String], before_old_idx: usize) -> Option<String> {
    if a.is_empty() {
        return None;
    }
    let start = before_old_idx.min(a.len());
    for idx in (0..start).rev() {
        if is_c_func_line(&a[idx]) {
            let trimmed: String = a[idx].chars().take(40).collect();
            return Some(trimmed);
        }
    }
    None
}

fn write_colored(out: &mut impl Write, code: &str, text: &str, color: bool) -> io::Result<()> {
    if color {
        writeln!(out, "\x1b[{code}m{text}\x1b[0m")
    } else {
        writeln!(out, "{text}")
    }
}

fn precompute_positions(edits: &[Edit]) -> (Vec<usize>, Vec<usize>) {
    let mut old_at = Vec::with_capacity(edits.len() + 1);
    let mut new_at = Vec::with_capacity(edits.len() + 1);
    let mut oa = 0usize;
    let mut nb = 0usize;
    for &ed in edits {
        old_at.push(oa);
        new_at.push(nb);
        match ed {
            Edit::Equal(_, _) => {
                oa += 1;
                nb += 1;
            }
            Edit::Delete(_) => oa += 1,
            Edit::Insert(_) => nb += 1,
        }
    }
    old_at.push(oa);
    new_at.push(nb);
    (old_at, new_at)
}

fn emit_normal(
    out: &mut impl Write,
    edits: &[Edit],
    spans: &[(usize, usize)],
    a: &[String],
    b: &[String],
    opts: &Options,
) -> io::Result<()> {
    let (old_at, new_at) = precompute_positions(edits);
    let fmt_range = |start: usize, count: usize| -> String {
        if count <= 1 {
            format!("{}", start + 1)
        } else {
            format!("{},{}", start + 1, start + count)
        }
    };
    for &(s, e) in spans {
        let a_start = old_at[s];
        let b_start = new_at[s];
        let mut dels = Vec::new();
        let mut ins = Vec::new();
        for &ed in &edits[s..e] {
            match ed {
                Edit::Delete(idx) => dels.push(idx),
                Edit::Insert(idx) => ins.push(idx),
                Edit::Equal(_, _) => {}
            }
        }
        let header = if dels.is_empty() {
            format!("{}a{}", a_start, fmt_range(b_start, ins.len()))
        } else if ins.is_empty() {
            format!("{}d{}", fmt_range(a_start, dels.len()), b_start)
        } else {
            format!(
                "{}c{}",
                fmt_range(a_start, dels.len()),
                fmt_range(b_start, ins.len())
            )
        };
        write_colored(out, "36", &header, opts.color)?;
        for &idx in &dels {
            write_colored(
                out,
                "31",
                &format!("< {}", display_line(&a[idx], opts)),
                opts.color,
            )?;
        }
        if !dels.is_empty() && !ins.is_empty() {
            writeln!(out, "---")?;
        }
        for &idx in &ins {
            write_colored(
                out,
                "32",
                &format!("> {}", display_line(&b[idx], opts)),
                opts.color,
            )?;
        }
    }
    Ok(())
}

fn emit_ed(
    out: &mut impl Write,
    edits: &[Edit],
    spans: &[(usize, usize)],
    b: &[String],
    forward: bool,
) -> io::Result<()> {
    let (old_at, _) = precompute_positions(edits);
    let fmt_range = |start: usize, count: usize| -> String {
        if count <= 1 {
            format!("{}", start + 1)
        } else {
            format!("{},{}", start + 1, start + count)
        }
    };
    let iter: Vec<(usize, usize)> = if forward {
        spans.to_vec()
    } else {
        spans.iter().copied().rev().collect()
    };
    for (s, e) in iter {
        let a_start = old_at[s];
        let mut del_count = 0usize;
        let mut ins = Vec::new();
        for &ed in &edits[s..e] {
            match ed {
                Edit::Delete(_) => del_count += 1,
                Edit::Insert(idx) => ins.push(idx),
                Edit::Equal(_, _) => {}
            }
        }
        if del_count == 0 {
            writeln!(out, "{}a", a_start)?;
            for &idx in &ins {
                writeln!(out, "{}", b[idx])?;
            }
            writeln!(out, ".")?;
        } else if ins.is_empty() {
            writeln!(out, "{}d", fmt_range(a_start, del_count))?;
        } else {
            writeln!(out, "{}c", fmt_range(a_start, del_count))?;
            for &idx in &ins {
                writeln!(out, "{}", b[idx])?;
            }
            writeln!(out, ".")?;
        }
    }
    Ok(())
}

fn emit_rcs(
    out: &mut impl Write,
    edits: &[Edit],
    spans: &[(usize, usize)],
    b: &[String],
) -> io::Result<()> {
    let (old_at, _) = precompute_positions(edits);
    for &(s, e) in spans {
        let a_start = old_at[s];
        let mut del_count = 0usize;
        let mut ins = Vec::new();
        for &ed in &edits[s..e] {
            match ed {
                Edit::Delete(_) => del_count += 1,
                Edit::Insert(idx) => ins.push(idx),
                Edit::Equal(_, _) => {}
            }
        }
        if del_count > 0 {
            writeln!(out, "d{} {}", a_start + 1, del_count)?;
        }
        if !ins.is_empty() {
            writeln!(out, "a{} {}", a_start + del_count, ins.len())?;
            for &idx in &ins {
                writeln!(out, "{}", b[idx])?;
            }
        }
    }
    Ok(())
}

fn emit_ifdef(
    out: &mut impl Write,
    edits: &[Edit],
    a: &[String],
    b: &[String],
    name: &str,
) -> io::Result<()> {
    let mut i = 0;
    while i < edits.len() {
        if let Edit::Equal(ai, _) = edits[i] {
            writeln!(out, "{}", a[ai])?;
            i += 1;
            continue;
        }
        let mut dels = Vec::new();
        let mut ins = Vec::new();
        while i < edits.len() && !matches!(edits[i], Edit::Equal(_, _)) {
            match edits[i] {
                Edit::Delete(ai) => dels.push(ai),
                Edit::Insert(bi) => ins.push(bi),
                Edit::Equal(_, _) => unreachable!(),
            }
            i += 1;
        }
        if !dels.is_empty() && !ins.is_empty() {
            writeln!(out, "#ifndef {name}")?;
            for ai in dels {
                writeln!(out, "{}", a[ai])?;
            }
            writeln!(out, "#else /* {name} */")?;
            for bi in ins {
                writeln!(out, "{}", b[bi])?;
            }
            writeln!(out, "#endif /* {name} */")?;
        } else if !dels.is_empty() {
            writeln!(out, "#ifndef {name}")?;
            for ai in dels {
                writeln!(out, "{}", a[ai])?;
            }
            writeln!(out, "#endif /* {name} */")?;
        } else if !ins.is_empty() {
            writeln!(out, "#ifdef {name}")?;
            for bi in ins {
                writeln!(out, "{}", b[bi])?;
            }
            writeln!(out, "#endif /* {name} */")?;
        }
    }
    Ok(())
}

fn write_group_fmt(
    out: &mut impl Write,
    fmt: &str,
    dels: &[usize],
    ins: &[usize],
    a: &[String],
    b: &[String],
) -> io::Result<()> {
    let bytes = fmt.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b'<' => {
                    for &ai in dels {
                        writeln!(out, "{}", a[ai])?;
                    }
                    i += 2;
                    continue;
                }
                b'>' => {
                    for &bi in ins {
                        writeln!(out, "{}", b[bi])?;
                    }
                    i += 2;
                    continue;
                }
                b'%' => {
                    out.write_all(b"%")?;
                    i += 2;
                    continue;
                }
                _ => {}
            }
        }
        out.write_all(&bytes[i..i + 1])?;
        i += 1;
    }
    Ok(())
}

fn emit_group_format(
    out: &mut impl Write,
    edits: &[Edit],
    a: &[String],
    b: &[String],
    opts: &Options,
) -> io::Result<()> {
    let mut i = 0;
    while i < edits.len() {
        if let Edit::Equal(ai, _) = edits[i] {
            if let Some(ref fmt) = opts.unchanged_group_fmt {
                write_group_fmt(out, fmt, &[ai], &[ai], a, b)?;
            } else {
                writeln!(out, "{}", a[ai])?;
            }
            i += 1;
            continue;
        }
        let mut dels = Vec::new();
        let mut ins = Vec::new();
        while i < edits.len() && !matches!(edits[i], Edit::Equal(_, _)) {
            match edits[i] {
                Edit::Delete(ai) => dels.push(ai),
                Edit::Insert(bi) => ins.push(bi),
                Edit::Equal(_, _) => unreachable!(),
            }
            i += 1;
        }
        let fmt = if !dels.is_empty() && !ins.is_empty() {
            opts.changed_group_fmt.as_deref()
        } else if !dels.is_empty() {
            opts.old_group_fmt
                .as_deref()
                .or(opts.changed_group_fmt.as_deref())
        } else {
            opts.new_group_fmt
                .as_deref()
                .or(opts.changed_group_fmt.as_deref())
        };
        if let Some(f) = fmt {
            write_group_fmt(out, f, &dels, &ins, a, b)?;
        } else {
            for ai in dels {
                writeln!(out, "{}", a[ai])?;
            }
            for bi in ins {
                writeln!(out, "{}", b[bi])?;
            }
        }
    }
    Ok(())
}

fn pad_column(s: &str, col_width: usize, tabsize: usize) -> String {
    let ts = tabsize.max(1);
    let mut out = String::new();
    let mut col = 0usize;
    for ch in s.chars() {
        if ch == '\t' {
            let next_col = col + (ts - (col % ts));
            if next_col > col_width {
                break;
            }
            out.push('\t');
            col = next_col;
        } else {
            if col + 1 > col_width {
                break;
            }
            out.push(ch);
            col += 1;
        }
    }
    while col < col_width {
        out.push(' ');
        col += 1;
    }
    out
}

fn truncate_column(s: &str, col_width: usize, tabsize: usize) -> String {
    let ts = tabsize.max(1);
    let mut out = String::new();
    let mut col = 0usize;
    for ch in s.chars() {
        if ch == '\t' {
            let next_col = col + (ts - (col % ts));
            if next_col > col_width {
                break;
            }
            out.push('\t');
            col = next_col;
        } else {
            if col + 1 > col_width {
                break;
            }
            out.push(ch);
            col += 1;
        }
    }
    out
}

fn emit_side_by_side(
    out: &mut impl Write,
    edits: &[Edit],
    a: &[String],
    b: &[String],
    opts: &Options,
) -> io::Result<()> {
    let col_width = opts.width.saturating_sub(3) / 2;
    let mut i = 0;
    while i < edits.len() {
        if let Edit::Equal(ai, bi) = edits[i] {
            if !opts.suppress_common_lines {
                let l = display_line(&a[ai], opts);
                let r = display_line(&b[bi], opts);
                writeln!(
                    out,
                    "{}   {}",
                    pad_column(&l, col_width, opts.tabsize),
                    truncate_column(&r, col_width, opts.tabsize)
                )?;
            }
            i += 1;
            continue;
        }
        let mut dels = Vec::new();
        let mut ins = Vec::new();
        while i < edits.len() && !matches!(edits[i], Edit::Equal(_, _)) {
            match edits[i] {
                Edit::Delete(ai) => dels.push(ai),
                Edit::Insert(bi) => ins.push(bi),
                Edit::Equal(_, _) => unreachable!(),
            }
            i += 1;
        }
        let pairs = dels.len().min(ins.len());
        for k in 0..pairs {
            let l = display_line(&a[dels[k]], opts);
            let r = display_line(&b[ins[k]], opts);
            writeln!(
                out,
                "{} | {}",
                pad_column(&l, col_width, opts.tabsize),
                truncate_column(&r, col_width, opts.tabsize)
            )?;
        }
        for &ai in &dels[pairs..] {
            let l = display_line(&a[ai], opts);
            writeln!(out, "{} <", pad_column(&l, col_width, opts.tabsize))?;
        }
        for &bi in &ins[pairs..] {
            let r = display_line(&b[bi], opts);
            writeln!(
                out,
                "{} > {}",
                " ".repeat(col_width),
                truncate_column(&r, col_width, opts.tabsize)
            )?;
        }
    }
    Ok(())
}

struct Hunk {
    old_start: usize,
    old_count: usize,
    new_start: usize,
    new_count: usize,
    first_change_old: usize,
    /// (tag, text, is_change_block_member)
    lines: Vec<(char, String, bool)>,
}

fn build_hunks(
    edits: &[Edit],
    spans: &[(usize, usize)],
    a: &[String],
    b: &[String],
    ctx: usize,
    opts: &Options,
) -> Vec<Hunk> {
    if spans.is_empty() {
        return Vec::new();
    }

    // Merge spans whose context windows overlap
    let mut groups: Vec<(usize, usize, usize)> = Vec::new(); // (win_s, win_e, first_change_edit_idx)
    for &(s, e) in spans {
        let win_s = s.saturating_sub(ctx);
        let win_e = e.saturating_add(ctx).min(edits.len());
        if let Some(last) = groups.last_mut() {
            if win_s <= last.1 {
                last.1 = win_e;
                continue;
            }
        }
        groups.push((win_s, win_e, s));
    }

    let (old_at, new_at) = precompute_positions(edits);

    let mut hunks = Vec::new();
    for (gs, ge, first_ch) in groups {
        let old_count = old_at[ge] - old_at[gs];
        let new_count = new_at[ge] - new_at[gs];
        let old_start = if old_count == 0 {
            old_at[gs]
        } else {
            old_at[gs] + 1
        };
        let new_start = if new_count == 0 {
            new_at[gs]
        } else {
            new_at[gs] + 1
        };
        let mut lines = Vec::with_capacity(ge - gs);
        let mut idx = gs;
        while idx < ge {
            if let Edit::Equal(ai, _) = edits[idx] {
                lines.push((' ', display_line(&a[ai], opts), false));
                idx += 1;
            } else {
                let blk_s = idx;
                let mut has_del = false;
                let mut has_ins = false;
                while idx < ge && !matches!(edits[idx], Edit::Equal(_, _)) {
                    match edits[idx] {
                        Edit::Delete(_) => has_del = true,
                        Edit::Insert(_) => has_ins = true,
                        Edit::Equal(_, _) => {}
                    }
                    idx += 1;
                }
                let both = has_del && has_ins;
                for &ed in &edits[blk_s..idx] {
                    match ed {
                        Edit::Delete(ai) => lines.push(('-', display_line(&a[ai], opts), both)),
                        Edit::Insert(bi) => lines.push(('+', display_line(&b[bi], opts), both)),
                        Edit::Equal(_, _) => {}
                    }
                }
            }
        }
        hunks.push(Hunk {
            old_start,
            old_count,
            new_start,
            new_count,
            first_change_old: old_at[first_ch],
            lines,
        });
    }
    hunks
}

fn fmt_unified_range(start: usize, count: usize) -> String {
    if count == 1 {
        format!("{start}")
    } else {
        format!("{start},{count}")
    }
}

fn emit_unified(
    out: &mut impl Write,
    hdr1: &str,
    hdr2: &str,
    hunks: &[Hunk],
    a: &[String],
    opts: &Options,
) -> io::Result<()> {
    write_colored(out, "1", &format!("--- {hdr1}"), opts.color)?;
    write_colored(out, "1", &format!("+++ {hdr2}"), opts.color)?;
    for h in hunks {
        let mut hdr = format!(
            "@@ -{} +{} @@",
            fmt_unified_range(h.old_start, h.old_count),
            fmt_unified_range(h.new_start, h.new_count)
        );
        if opts.show_c_function {
            if let Some(func) = find_c_function(a, h.first_change_old) {
                hdr.push(' ');
                hdr.push_str(&func);
            }
        }
        write_colored(out, "36", &hdr, opts.color)?;
        for (tag, line, _) in &h.lines {
            let full = format!("{tag}{line}");
            match tag {
                '+' => write_colored(out, "32", &full, opts.color)?,
                '-' => write_colored(out, "31", &full, opts.color)?,
                _ => writeln!(out, "{full}")?,
            }
        }
    }
    Ok(())
}

fn emit_context(
    out: &mut impl Write,
    hdr1: &str,
    hdr2: &str,
    hunks: &[Hunk],
    a: &[String],
    opts: &Options,
) -> io::Result<()> {
    write_colored(out, "1", &format!("*** {hdr1}"), opts.color)?;
    write_colored(out, "1", &format!("--- {hdr2}"), opts.color)?;
    for h in hunks {
        if opts.show_c_function {
            if let Some(func) = find_c_function(a, h.first_change_old) {
                writeln!(out, "*************** {func}")?;
            } else {
                writeln!(out, "***************")?;
            }
        } else {
            writeln!(out, "***************")?;
        }
        let old_end = if h.old_count == 0 {
            h.old_start
        } else {
            h.old_start + h.old_count - 1
        };
        let new_end = if h.new_count == 0 {
            h.new_start
        } else {
            h.new_start + h.new_count - 1
        };
        if h.old_start == old_end {
            writeln!(out, "*** {} ****", h.old_start)?;
        } else {
            writeln!(out, "*** {},{} ****", h.old_start, old_end)?;
        }
        if h.lines.iter().any(|(t, _, _)| *t == '-') {
            for (tag, line, both) in &h.lines {
                match tag {
                    '-' => {
                        let pfx = if *both { '!' } else { '-' };
                        write_colored(out, "31", &format!("{pfx} {line}"), opts.color)?;
                    }
                    ' ' => writeln!(out, "  {line}")?,
                    _ => {}
                }
            }
        }
        if h.new_start == new_end {
            writeln!(out, "--- {} ----", h.new_start)?;
        } else {
            writeln!(out, "--- {},{} ----", h.new_start, new_end)?;
        }
        if h.lines.iter().any(|(t, _, _)| *t == '+') {
            for (tag, line, both) in &h.lines {
                match tag {
                    '+' => {
                        let pfx = if *both { '!' } else { '+' };
                        write_colored(out, "32", &format!("{pfx} {line}"), opts.color)?;
                    }
                    ' ' => writeln!(out, "  {line}")?,
                    _ => {}
                }
            }
        }
    }
    Ok(())
}

fn format_json_file(lbl1: &str, lbl2: &str, hunks: &[Hunk]) -> String {
    let mut s = format!(
        "  {{\"file1\":{},\"file2\":{},\"hunks\":[",
        json_quote(lbl1),
        json_quote(lbl2)
    );
    for (hi, h) in hunks.iter().enumerate() {
        if hi > 0 {
            s.push(',');
        }
        s.push_str(&format!(
            "{{\"old_start\":{},\"old_count\":{},\"new_start\":{},\"new_count\":{},\"lines\":[",
            h.old_start, h.old_count, h.new_start, h.new_count
        ));
        for (li, (tag, text, _)) in h.lines.iter().enumerate() {
            if li > 0 {
                s.push(',');
            }
            let op = match tag {
                '+' => "add",
                '-' => "del",
                _ => "ctx",
            };
            s.push_str(&format!(
                "{{\"op\":{},\"text\":{}}}",
                json_quote(op),
                json_quote(text)
            ));
        }
        s.push_str("]}");
    }
    s.push_str("]}");
    s
}

fn diff_files(
    p1: &Path,
    p2: &Path,
    opts: &Options,
    out: &mut impl Write,
    json_out: &mut Vec<String>,
) -> Result<bool, String> {
    let lbl1 = opts
        .labels
        .first()
        .cloned()
        .unwrap_or_else(|| p1.to_string_lossy().into_owned());
    let lbl2 = opts
        .labels
        .get(1)
        .cloned()
        .unwrap_or_else(|| p2.to_string_lossy().into_owned());

    let hdr1 = if opts.labels.first().is_some() {
        lbl1.clone()
    } else {
        format!("{}{}", lbl1, format_timestamp(p1))
    };
    let hdr2 = if opts.labels.get(1).is_some() {
        lbl2.clone()
    } else {
        format!("{}{}", lbl2, format_timestamp(p2))
    };

    if opts.no_dereference {
        let m1 = fs::symlink_metadata(p1);
        let m2 = fs::symlink_metadata(p2);
        if let (Ok(meta1), Ok(meta2)) = (m1, m2) {
            let s1 = meta1.file_type().is_symlink();
            let s2 = meta2.file_type().is_symlink();
            if s1 && s2 {
                let t1 = fs::read_link(p1).map_err(|e| format!("{}: {}", p1.display(), fmt_io_err(&e)))?;
                let t2 = fs::read_link(p2).map_err(|e| format!("{}: {}", p2.display(), fmt_io_err(&e)))?;
                if t1 == t2 {
                    if opts.report_identical && !opts.json {
                        let _ = writeln!(out, "Files {lbl1} and {lbl2} are identical");
                    }
                    return Ok(false);
                }
                if !opts.json {
                    let _ = writeln!(out, "Symbolic links {lbl1} and {lbl2} differ");
                }
                return Ok(true);
            } else if s1 != s2 {
                if !opts.json {
                    let kind1 = if s1 { "symbolic link" } else { "file" };
                    let kind2 = if s2 { "symbolic link" } else { "file" };
                    let _ = writeln!(out, "File {lbl1} is a {kind1} while file {lbl2} is a {kind2}");
                }
                return Ok(true);
            }
        }
    }

    // With -N, if BOTH files are missing, report an error.
    let e1_exists = p1 == Path::new("-") || fs::metadata(p1).is_ok();
    let e2_exists = p2 == Path::new("-") || fs::metadata(p2).is_ok();
    if opts.new_file && !e1_exists && !e2_exists {
        let err = fs::metadata(p1).unwrap_err();
        return Err(format!("{}: {}", p1.display(), fmt_io_err(&err)));
    }

    let b1 = read_input(p1, opts.new_file)
        .map_err(|e| format!("{}: {}", p1.display(), fmt_io_err(&e)))?;
    let b2 = read_input(p2, opts.new_file)
        .map_err(|e| format!("{}: {}", p2.display(), fmt_io_err(&e)))?;

    if !opts.text_mode && (is_binary(&b1) || is_binary(&b2)) {
        if b1 == b2 {
            if opts.report_identical && !opts.json {
                let _ = writeln!(out, "Files {lbl1} and {lbl2} are identical");
            }
            return Ok(false);
        }
        if !opts.json {
            let _ = writeln!(out, "Binary files {lbl1} and {lbl2} differ");
        }
        return Ok(true);
    }

    let (lines1, _nl1) = split_lines(&b1, opts.strip_trailing_cr);
    let (lines2, _nl2) = split_lines(&b2, opts.strip_trailing_cr);
    let norm1: Vec<String> = lines1.iter().map(|l| normalize_line(l, opts)).collect();
    let norm2: Vec<String> = lines2.iter().map(|l| normalize_line(l, opts)).collect();

    let edits = myers_diff(&norm1, &norm2);
    let spans = find_change_spans(&edits, &lines1, &lines2, opts);
    let differs = !spans.is_empty();

    if !differs {
        if opts.report_identical && !opts.json {
            let _ = writeln!(out, "Files {lbl1} and {lbl2} are identical");
        }
        return Ok(false);
    }

    if opts.json {
        let ctx = match opts.format {
            DiffFormat::Unified(c) | DiffFormat::Context(c) => c,
            _ => 3,
        };
        let hunks = build_hunks(&edits, &spans, &lines1, &lines2, ctx, opts);
        json_out.push(format_json_file(&lbl1, &lbl2, &hunks));
        return Ok(true);
    }

    if opts.brief || matches!(opts.format, DiffFormat::Brief) {
        let _ = writeln!(out, "Files {lbl1} and {lbl2} differ");
        return Ok(true);
    }

    let res = match opts.format {
        DiffFormat::Normal => emit_normal(out, &edits, &spans, &lines1, &lines2, opts),
        DiffFormat::Unified(ctx) => {
            let hunks = build_hunks(&edits, &spans, &lines1, &lines2, ctx, opts);
            emit_unified(out, &hdr1, &hdr2, &hunks, &lines1, opts)
        }
        DiffFormat::Context(ctx) => {
            let hunks = build_hunks(&edits, &spans, &lines1, &lines2, ctx, opts);
            emit_context(out, &hdr1, &hdr2, &hunks, &lines1, opts)
        }
        DiffFormat::Ed => emit_ed(out, &edits, &spans, &lines2, false),
        DiffFormat::ForwardEd => emit_ed(out, &edits, &spans, &lines2, true),
        DiffFormat::Rcs => emit_rcs(out, &edits, &spans, &lines2),
        DiffFormat::SideBySide => emit_side_by_side(out, &edits, &lines1, &lines2, opts),
        DiffFormat::Ifdef => emit_ifdef(
            out,
            &edits,
            &lines1,
            &lines2,
            opts.ifdef_name.as_deref().unwrap_or(""),
        ),
        DiffFormat::GroupFormat => emit_group_format(out, &edits, &lines1, &lines2, opts),
        DiffFormat::Brief => unreachable!(),
    };
    if let Err(e) = res {
        if e.kind() != io::ErrorKind::BrokenPipe {
            return Err(fmt_io_err(&e));
        }
    }
    Ok(true)
}

fn same_inode(p1: &Path, p2: &Path) -> bool {
    match (fs::metadata(p1), fs::metadata(p2)) {
        (Ok(m1), Ok(m2)) => m1.dev() == m2.dev() && m1.ino() == m2.ino(),
        _ => false,
    }
}

fn dir_key(name: &OsStr, ignore_case: bool) -> OsString {
    if ignore_case {
        OsString::from(name.to_string_lossy().to_ascii_lowercase())
    } else {
        name.to_os_string()
    }
}

fn diff_dirs(
    d1: &Path,
    d2: &Path,
    opts: &Options,
    out: &mut impl Write,
    json_out: &mut Vec<String>,
    ancestors1: &mut Vec<(u64, u64)>,
    ancestors2: &mut Vec<(u64, u64)>,
) -> Result<bool, String> {
    if same_inode(d1, d2) {
        return Ok(false);
    }
    let id1 = fs::metadata(d1).ok().map(|m| (m.dev(), m.ino()));
    let id2 = fs::metadata(d2).ok().map(|m| (m.dev(), m.ino()));
    if let Some(id) = id1 {
        ancestors1.push(id);
    }
    if let Some(id) = id2 {
        ancestors2.push(id);
    }

    let mut map1: BTreeMap<OsString, OsString> = BTreeMap::new();
    let mut map2: BTreeMap<OsString, OsString> = BTreeMap::new();
    for entry in fs::read_dir(d1).map_err(|e| format!("{}: {}", d1.display(), fmt_io_err(&e)))? {
        if let Ok(ent) = entry {
            let fname = ent.file_name();
            map1.insert(dir_key(&fname, opts.ignore_file_name_case), fname);
        }
    }
    for entry in fs::read_dir(d2).map_err(|e| format!("{}: {}", d2.display(), fmt_io_err(&e)))? {
        if let Ok(ent) = entry {
            let fname = ent.file_name();
            map2.insert(dir_key(&fname, opts.ignore_file_name_case), fname);
        }
    }

    let mut all_keys: Vec<OsString> = map1.keys().chain(map2.keys()).cloned().collect();
    all_keys.sort();
    all_keys.dedup();

    let mut any_diff = false;
    for key in all_keys {
        let n1 = map1.get(&key);
        let n2 = map2.get(&key);
        match (n1, n2) {
            (Some(name1), Some(name2)) => {
                let p1 = d1.join(name1);
                let p2 = d2.join(name2);
                let m1 = if opts.no_dereference {
                    fs::symlink_metadata(&p1).ok()
                } else {
                    fs::metadata(&p1).ok()
                };
                let m2 = if opts.no_dereference {
                    fs::symlink_metadata(&p2).ok()
                } else {
                    fs::metadata(&p2).ok()
                };
                match (m1, m2) {
                    (Some(a), Some(b)) if a.is_dir() && b.is_dir() => {
                        if opts.recursive {
                            let loop1 = ancestors1.contains(&(a.dev(), a.ino()));
                            let loop2 = ancestors2.contains(&(b.dev(), b.ino()));
                            if loop1 {
                                eprintln!("diff: {}: Directory loop detected", p1.display());
                            }
                            if loop2 {
                                eprintln!("diff: {}: Directory loop detected", p2.display());
                            }
                            if !loop1 && !loop2 {
                                any_diff |=
                                    diff_dirs(&p1, &p2, opts, out, json_out, ancestors1, ancestors2)?;
                            }
                        } else if !opts.json {
                            let _ = writeln!(
                                out,
                                "Common subdirectories: {} and {}",
                                p1.display(),
                                p2.display()
                            );
                        }
                    }
                    (Some(_), Some(_)) => {
                        any_diff |= diff_files(&p1, &p2, opts, out, json_out)?;
                    }
                    _ => {}
                }
            }
            (Some(name1), None) => {
                let p1 = d1.join(name1);
                let p2 = d2.join(name1);
                let m1 = fs::metadata(&p1).ok();
                if opts.new_file && m1.as_ref().is_some_and(|a| !a.is_dir()) {
                    any_diff |= diff_files(&p1, &p2, opts, out, json_out)?;
                } else {
                    if !opts.json {
                        let _ = writeln!(
                            out,
                            "Only in {}: {}",
                            d1.display(),
                            name1.to_string_lossy()
                        );
                    }
                    any_diff = true;
                }
            }
            (None, Some(name2)) => {
                let p1 = d1.join(name2);
                let p2 = d2.join(name2);
                let m2 = fs::metadata(&p2).ok();
                if opts.new_file && m2.as_ref().is_some_and(|b| !b.is_dir()) {
                    any_diff |= diff_files(&p1, &p2, opts, out, json_out)?;
                } else {
                    if !opts.json {
                        let _ = writeln!(
                            out,
                            "Only in {}: {}",
                            d2.display(),
                            name2.to_string_lossy()
                        );
                    }
                    any_diff = true;
                }
            }
            (None, None) => {}
        }
    }

    if id1.is_some() {
        ancestors1.pop();
    }
    if id2.is_some() {
        ancestors2.pop();
    }
    Ok(any_diff)
}

pub fn run(args: &[OsString]) -> ExitCode {
    let mut color_mode = ColorMode::Never;
    let mut opts = Options {
        format: DiffFormat::Normal,
        format_set: None,
        brief: false,
        report_identical: false,
        ignore_case: false,
        ignore_space_change: false,
        ignore_all_space: false,
        ignore_blank_lines: false,
        recursive: false,
        new_file: false,
        text_mode: false,
        show_c_function: false,
        strip_trailing_cr: false,
        expand_tabs: false,
        tabsize: 8,
        width: 130,
        suppress_common_lines: false,
        no_dereference: false,
        ignore_file_name_case: false,
        paginate: false,
        ifdef_name: None,
        changed_group_fmt: None,
        old_group_fmt: None,
        new_group_fmt: None,
        unchanged_group_fmt: None,
        labels: Vec::new(),
        color: false,
        json: false,
    };

    let mut files: Vec<PathBuf> = Vec::new();
    let mut i = 0;
    let mut parsing_opts = true;

    while i < args.len() {
        if parsing_opts {
            let b = args[i].as_bytes();
            if b == b"--" {
                parsing_opts = false;
                i += 1;
                continue;
            }
            if b == b"--help" {
                print_help();
                return ExitCode::SUCCESS;
            }
            if b == b"--json" {
                opts.json = true;
                i += 1;
                continue;
            }
            if let Some(s) = args[i].to_str() {
                if s == "--normal" {
                    if let Err(e) = set_format(&mut opts, DiffFormat::Normal) {
                        eprintln!("diff: {e}");
                        return ExitCode::from(2);
                    }
                    i += 1;
                    continue;
                }
                if s == "--brief" {
                    if let Err(e) = set_format(&mut opts, DiffFormat::Brief) {
                        eprintln!("diff: {e}");
                        return ExitCode::from(2);
                    }
                    i += 1;
                    continue;
                }
                if s == "--side-by-side" {
                    if let Err(e) = set_format(&mut opts, DiffFormat::SideBySide) {
                        eprintln!("diff: {e}");
                        return ExitCode::from(2);
                    }
                    i += 1;
                    continue;
                }
                if s == "--suppress-common-lines" {
                    opts.suppress_common_lines = true;
                    i += 1;
                    continue;
                }
                if s == "--strip-trailing-cr" {
                    opts.strip_trailing_cr = true;
                    i += 1;
                    continue;
                }
                if s == "--expand-tabs" {
                    opts.expand_tabs = true;
                    i += 1;
                    continue;
                }
                if s == "--no-dereference" {
                    opts.no_dereference = true;
                    i += 1;
                    continue;
                }
                if s == "--ignore-file-name-case" {
                    opts.ignore_file_name_case = true;
                    i += 1;
                    continue;
                }
                if s == "--show-c-function" {
                    opts.show_c_function = true;
                    i += 1;
                    continue;
                }
                if s == "--color" || s == "--color=auto" {
                    color_mode = ColorMode::Auto;
                    i += 1;
                    continue;
                }
                if s == "--color=always" {
                    color_mode = ColorMode::Always;
                    i += 1;
                    continue;
                }
                if s == "--color=never" {
                    color_mode = ColorMode::Never;
                    i += 1;
                    continue;
                }
                if s == "--label" {
                    if i + 1 >= args.len() {
                        return usage();
                    }
                    i += 1;
                    opts.labels.push(args[i].to_string_lossy().into_owned());
                    i += 1;
                    continue;
                }
                if let Some(lbl) = s.strip_prefix("--label=") {
                    opts.labels.push(lbl.to_string());
                    i += 1;
                    continue;
                }
                if s == "--tabsize" {
                    if i + 1 >= args.len() {
                        return usage();
                    }
                    i += 1;
                    match args[i].to_string_lossy().parse::<usize>() {
                        Ok(n) if n > 0 => opts.tabsize = n,
                        _ => return usage(),
                    }
                    i += 1;
                    continue;
                }
                if let Some(ts) = s.strip_prefix("--tabsize=") {
                    match ts.parse::<usize>() {
                        Ok(n) if n > 0 => opts.tabsize = n,
                        _ => return usage(),
                    }
                    i += 1;
                    continue;
                }
                if let Some(w) = s.strip_prefix("--width=") {
                    match w.parse::<usize>() {
                        Ok(n) if n > 0 => opts.width = n,
                        _ => return usage(),
                    }
                    i += 1;
                    continue;
                }
                if let Some(fmt) = s.strip_prefix("--changed-group-format=") {
                    opts.changed_group_fmt = Some(fmt.to_string());
                    if let Err(e) = set_format(&mut opts, DiffFormat::GroupFormat) {
                        eprintln!("diff: {e}");
                        return ExitCode::from(2);
                    }
                    i += 1;
                    continue;
                }
                if let Some(fmt) = s.strip_prefix("--old-group-format=") {
                    opts.old_group_fmt = Some(fmt.to_string());
                    if let Err(e) = set_format(&mut opts, DiffFormat::GroupFormat) {
                        eprintln!("diff: {e}");
                        return ExitCode::from(2);
                    }
                    i += 1;
                    continue;
                }
                if let Some(fmt) = s.strip_prefix("--new-group-format=") {
                    opts.new_group_fmt = Some(fmt.to_string());
                    if let Err(e) = set_format(&mut opts, DiffFormat::GroupFormat) {
                        eprintln!("diff: {e}");
                        return ExitCode::from(2);
                    }
                    i += 1;
                    continue;
                }
                if let Some(fmt) = s.strip_prefix("--unchanged-group-format=") {
                    opts.unchanged_group_fmt = Some(fmt.to_string());
                    if let Err(e) = set_format(&mut opts, DiffFormat::GroupFormat) {
                        eprintln!("diff: {e}");
                        return ExitCode::from(2);
                    }
                    i += 1;
                    continue;
                }
            }
            if b.len() > 1 && b[0] == b'-' {
                let mut j = 1;
                while j < b.len() {
                    match b[j] {
                        b'u' => {
                            let ctx = if j + 1 < b.len() && b[j + 1].is_ascii_digit() {
                                let val = String::from_utf8_lossy(&b[j + 1..]);
                                let n = match parse_context_num(&val, 0) {
                                    Ok(n) => n,
                                    Err(e) => {
                                        eprintln!("diff: {e}");
                                        return ExitCode::from(2);
                                    }
                                };
                                j = b.len();
                                n
                            } else {
                                3
                            };
                            if let Err(e) = set_format(&mut opts, DiffFormat::Unified(ctx)) {
                                eprintln!("diff: {e}");
                                return ExitCode::from(2);
                            }
                            if j >= b.len() {
                                break;
                            }
                        }
                        b'c' => {
                            let ctx = if j + 1 < b.len() && b[j + 1].is_ascii_digit() {
                                let val = String::from_utf8_lossy(&b[j + 1..]);
                                let n = match parse_context_num(&val, 1) {
                                    Ok(n) => n,
                                    Err(e) => {
                                        eprintln!("diff: {e}");
                                        return ExitCode::from(2);
                                    }
                                };
                                j = b.len();
                                n
                            } else {
                                3
                            };
                            if let Err(e) = set_format(&mut opts, DiffFormat::Context(ctx)) {
                                eprintln!("diff: {e}");
                                return ExitCode::from(2);
                            }
                            if j >= b.len() {
                                break;
                            }
                        }
                        b'e' => {
                            if let Err(e) = set_format(&mut opts, DiffFormat::Ed) {
                                eprintln!("diff: {e}");
                                return ExitCode::from(2);
                            }
                        }
                        b'f' => {
                            if let Err(e) = set_format(&mut opts, DiffFormat::ForwardEd) {
                                eprintln!("diff: {e}");
                                return ExitCode::from(2);
                            }
                        }
                        b'n' => {
                            if let Err(e) = set_format(&mut opts, DiffFormat::Rcs) {
                                eprintln!("diff: {e}");
                                return ExitCode::from(2);
                            }
                        }
                        b'y' => {
                            if let Err(e) = set_format(&mut opts, DiffFormat::SideBySide) {
                                eprintln!("diff: {e}");
                                return ExitCode::from(2);
                            }
                        }
                        b'q' => {
                            if let Err(e) = set_format(&mut opts, DiffFormat::Brief) {
                                eprintln!("diff: {e}");
                                return ExitCode::from(2);
                            }
                        }
                        b's' => opts.report_identical = true,
                        b'i' => opts.ignore_case = true,
                        b'b' => opts.ignore_space_change = true,
                        b'w' => opts.ignore_all_space = true,
                        b'B' => opts.ignore_blank_lines = true,
                        b'r' => opts.recursive = true,
                        b'N' => opts.new_file = true,
                        b'a' => opts.text_mode = true,
                        b'p' => opts.show_c_function = true,
                        b't' => opts.expand_tabs = true,
                        b'l' => opts.paginate = true,
                        b'U' | b'C' | b'L' | b'D' | b'W' | b'A' => {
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
                                b'U' => match parse_context_num(&val, 0) {
                                    Ok(n) => {
                                        if let Err(e) = set_format(&mut opts, DiffFormat::Unified(n))
                                        {
                                            eprintln!("diff: {e}");
                                            return ExitCode::from(2);
                                        }
                                    }
                                    Err(e) => {
                                        eprintln!("diff: {e}");
                                        return ExitCode::from(2);
                                    }
                                },
                                b'C' => match parse_context_num(&val, 1) {
                                    Ok(n) => {
                                        if let Err(e) = set_format(&mut opts, DiffFormat::Context(n))
                                        {
                                            eprintln!("diff: {e}");
                                            return ExitCode::from(2);
                                        }
                                    }
                                    Err(e) => {
                                        eprintln!("diff: {e}");
                                        return ExitCode::from(2);
                                    }
                                },
                                b'L' => opts.labels.push(val),
                                b'D' => {
                                    opts.ifdef_name = Some(val);
                                    if let Err(e) = set_format(&mut opts, DiffFormat::Ifdef) {
                                        eprintln!("diff: {e}");
                                        return ExitCode::from(2);
                                    }
                                }
                                b'W' => match val.parse::<usize>() {
                                    Ok(n) if n > 0 => opts.width = n,
                                    _ => return usage(),
                                },
                                b'A' => {
                                    // Algorithm selection (e.g. -Astone) accepted for FreeBSD compatibility
                                }
                                _ => unreachable!(),
                            }
                            break;
                        }
                        other => {
                            eprintln!("diff: illegal option -- {}", other as char);
                            return usage();
                        }
                    }
                    j += 1;
                }
                i += 1;
                continue;
            }
            parsing_opts = false;
        }
        files.push(PathBuf::from(&args[i]));
        i += 1;
    }

    if files.len() != 2 {
        return usage();
    }

    // -p without an explicit format implies context diff (-c)
    if opts.show_c_function && opts.format_set.is_none() {
        opts.format = DiffFormat::Context(3);
    }

    opts.color = match color_mode {
        ColorMode::Always => true,
        ColorMode::Never => false,
        ColorMode::Auto => stdout_is_tty(),
    };

    let p1 = &files[0];
    let p2 = &files[1];
    let is_dir1 = p1 != Path::new("-") && fs::metadata(p1).map(|m| m.is_dir()).unwrap_or(false);
    let is_dir2 = p2 != Path::new("-") && fs::metadata(p2).map(|m| m.is_dir()).unwrap_or(false);

    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());
    let mut json_out = Vec::new();

    let result = if is_dir1 && is_dir2 {
        let mut anc1 = Vec::new();
        let mut anc2 = Vec::new();
        diff_dirs(p1, p2, &opts, &mut out, &mut json_out, &mut anc1, &mut anc2)
    } else if is_dir1 {
        let target = p1.join(p2.file_name().unwrap_or_default());
        diff_files(&target, p2, &opts, &mut out, &mut json_out)
    } else if is_dir2 {
        let target = p2.join(p1.file_name().unwrap_or_default());
        diff_files(p1, &target, &opts, &mut out, &mut json_out)
    } else {
        diff_files(p1, p2, &opts, &mut out, &mut json_out)
    };

    if opts.json {
        if json_out.is_empty() {
            let _ = writeln!(out, "[]");
        } else {
            let _ = writeln!(out, "[\n{}\n]", json_out.join(",\n"));
        }
    }
    let _ = out.flush();

    match result {
        Ok(false) => ExitCode::SUCCESS,
        Ok(true) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("diff: {e}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn myers_basic_diff() {
        let a: Vec<String> = vec!["a", "b", "c"].into_iter().map(String::from).collect();
        let b: Vec<String> = vec!["a", "x", "c", "d"]
            .into_iter()
            .map(String::from)
            .collect();
        let edits = myers_diff(&a, &b);
        assert!(edits.contains(&Edit::Delete(1)));
        assert!(edits.contains(&Edit::Insert(1)));
        assert!(edits.contains(&Edit::Insert(3)));
    }
}
