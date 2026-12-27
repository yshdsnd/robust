use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use robust_core::color::ColorMode;
use robust_core::{json_quote, stdout_is_tty};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiffFormat {
    Normal,
    Unified(usize),
    Context(usize),
}

struct Options {
    format: DiffFormat,
    brief: bool,             // -q
    report_identical: bool,  // -s
    ignore_case: bool,       // -i
    ignore_space_change: bool, // -b
    ignore_all_space: bool,  // -w
    ignore_blank_lines: bool, // -B
    recursive: bool,         // -r
    new_file: bool,          // -N
    text_mode: bool,         // -a
    labels: Vec<String>,     // -L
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
    eprintln!("usage: diff [-abBiNqrsUw] [-c | -u | -C num | -U num] [-L label] [--color[=when]] file1 file2");
    ExitCode::from(2)
}

fn print_help() {
    println!("usage: diff [-abBiNqrsUw] [-c | -u | -C num | -U num] [-L label] [--color[=when]] file1 file2");
    println!();
    println!("ROBUST extensions:");
    println!("  --json                       Output diff hunks as JSON");
    println!("  --help                       Display this help message");
}

fn normalize_line(line: &str, opts: &Options) -> String {
    let mut s = if opts.ignore_all_space {
        line.chars().filter(|c| !c.is_whitespace()).collect::<String>()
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
        let prev_x = if d == 0 { 0 } else { v_prev[(prev_k + offset) as usize] };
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

fn split_lines(bytes: &[u8]) -> (Vec<String>, bool) {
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
        .map(|l| String::from_utf8_lossy(l).into_owned())
        .collect();
    (lines, trailing_nl)
}

fn is_binary(bytes: &[u8]) -> bool {
    let check_len = bytes.len().min(8192);
    bytes[..check_len].contains(&0)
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

fn has_meaningful_diff(edits: &[Edit], a: &[String], b: &[String], opts: &Options) -> bool {
    for &e in edits {
        match e {
            Edit::Equal(_, _) => {}
            Edit::Delete(i) => {
                if !opts.ignore_blank_lines || !a[i].trim().is_empty() {
                    return true;
                }
            }
            Edit::Insert(j) => {
                if !opts.ignore_blank_lines || !b[j].trim().is_empty() {
                    return true;
                }
            }
        }
    }
    false
}

fn write_colored(out: &mut impl Write, code: &str, text: &str, color: bool) -> io::Result<()> {
    if color {
        writeln!(out, "\x1b[{code}m{text}\x1b[0m")
    } else {
        writeln!(out, "{text}")
    }
}

fn emit_normal(
    out: &mut impl Write,
    edits: &[Edit],
    a: &[String],
    b: &[String],
    opts: &Options,
) -> io::Result<()> {
    let mut i = 0;
    let mut a_pos = 0usize;
    let mut b_pos = 0usize;
    while i < edits.len() {
        if let Edit::Equal(_, _) = edits[i] {
            a_pos += 1;
            b_pos += 1;
            i += 1;
            continue;
        }
        let a_start = a_pos;
        let b_start = b_pos;
        let mut dels = Vec::new();
        let mut ins = Vec::new();
        while i < edits.len() && !matches!(edits[i], Edit::Equal(_, _)) {
            match edits[i] {
                Edit::Delete(idx) => {
                    dels.push(idx);
                    a_pos += 1;
                }
                Edit::Insert(idx) => {
                    ins.push(idx);
                    b_pos += 1;
                }
                Edit::Equal(_, _) => unreachable!(),
            }
            i += 1;
        }
        let fmt_range = |start: usize, count: usize| -> String {
            if count <= 1 {
                format!("{}", start + 1)
            } else {
                format!("{},{}", start + 1, start + count)
            }
        };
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
            write_colored(out, "31", &format!("< {}", a[idx]), opts.color)?;
        }
        if !dels.is_empty() && !ins.is_empty() {
            writeln!(out, "---")?;
        }
        for &idx in &ins {
            write_colored(out, "32", &format!("> {}", b[idx]), opts.color)?;
        }
    }
    Ok(())
}

struct Hunk {
    old_start: usize,
    old_count: usize,
    new_start: usize,
    new_count: usize,
    lines: Vec<(char, String)>,
}

fn build_unified_hunks(
    edits: &[Edit],
    a: &[String],
    b: &[String],
    ctx: usize,
) -> Vec<Hunk> {
    // Find ranges of non-equal edits
    let mut change_spans: Vec<(usize, usize)> = Vec::new();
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
        change_spans.push((start, i));
    }
    if change_spans.is_empty() {
        return Vec::new();
    }

    // Merge spans whose context windows overlap
    let mut groups: Vec<(usize, usize)> = Vec::new();
    for (s, e) in change_spans {
        let win_s = s.saturating_sub(ctx);
        let win_e = (e + ctx).min(edits.len());
        if let Some(last) = groups.last_mut() {
            if win_s <= last.1 {
                last.1 = win_e;
                continue;
            }
        }
        groups.push((win_s, win_e));
    }

    // Precompute (old_line_before, new_line_before) for each edit index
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

    let mut hunks = Vec::new();
    for (gs, ge) in groups {
        let old_count = old_at[ge] - old_at[gs];
        let new_count = new_at[ge] - new_at[gs];
        let old_start = if old_count == 0 { old_at[gs] } else { old_at[gs] + 1 };
        let new_start = if new_count == 0 { new_at[gs] } else { new_at[gs] + 1 };
        let mut lines = Vec::with_capacity(ge - gs);
        for &ed in &edits[gs..ge] {
            match ed {
                Edit::Equal(ai, _) => lines.push((' ', a[ai].clone())),
                Edit::Delete(ai) => lines.push(('-', a[ai].clone())),
                Edit::Insert(bi) => lines.push(('+', b[bi].clone())),
            }
        }
        hunks.push(Hunk {
            old_start,
            old_count,
            new_start,
            new_count,
            lines,
        });
    }
    hunks
}

fn emit_unified(
    out: &mut impl Write,
    lbl1: &str,
    lbl2: &str,
    hunks: &[Hunk],
    opts: &Options,
) -> io::Result<()> {
    write_colored(out, "1", &format!("--- {lbl1}"), opts.color)?;
    write_colored(out, "1", &format!("+++ {lbl2}"), opts.color)?;
    for h in hunks {
        let hdr = format!(
            "@@ -{},{} +{},{} @@",
            h.old_start, h.old_count, h.new_start, h.new_count
        );
        write_colored(out, "36", &hdr, opts.color)?;
        for (tag, line) in &h.lines {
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
    lbl1: &str,
    lbl2: &str,
    hunks: &[Hunk],
    opts: &Options,
) -> io::Result<()> {
    write_colored(out, "1", &format!("*** {lbl1}"), opts.color)?;
    write_colored(out, "1", &format!("--- {lbl2}"), opts.color)?;
    for h in hunks {
        writeln!(out, "***************")?;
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
        writeln!(out, "*** {},{} ****", h.old_start, old_end)?;
        if h.lines.iter().any(|(t, _)| *t == '-') {
            for (tag, line) in &h.lines {
                match tag {
                    '-' => write_colored(out, "31", &format!("- {line}"), opts.color)?,
                    ' ' => writeln!(out, "  {line}")?,
                    _ => {}
                }
            }
        }
        writeln!(out, "--- {},{} ----", h.new_start, new_end)?;
        if h.lines.iter().any(|(t, _)| *t == '+') {
            for (tag, line) in &h.lines {
                match tag {
                    '+' => write_colored(out, "32", &format!("+ {line}"), opts.color)?,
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
        for (li, (tag, text)) in h.lines.iter().enumerate() {
            if li > 0 {
                s.push(',');
            }
            let op = match tag {
                '+' => "add",
                '-' => "del",
                _ => "ctx",
            };
            s.push_str(&format!("{{\"op\":{},\"text\":{}}}", json_quote(op), json_quote(text)));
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
    let b1 = read_input(p1, opts.new_file).map_err(|e| format!("{}: {e}", p1.display()))?;
    let b2 = read_input(p2, opts.new_file).map_err(|e| format!("{}: {e}", p2.display()))?;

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

    if !opts.text_mode && (is_binary(&b1) || is_binary(&b2)) {
        if b1 == b2 {
            if opts.report_identical && !opts.json {
                let _ = writeln!(out, "Files {} and {} are identical", p1.display(), p2.display());
            }
            return Ok(false);
        }
        if !opts.json {
            let _ = writeln!(out, "Binary files {} and {} differ", p1.display(), p2.display());
        }
        return Ok(true);
    }

    let (lines1, _nl1) = split_lines(&b1);
    let (lines2, _nl2) = split_lines(&b2);
    let norm1: Vec<String> = lines1.iter().map(|l| normalize_line(l, opts)).collect();
    let norm2: Vec<String> = lines2.iter().map(|l| normalize_line(l, opts)).collect();

    let edits = myers_diff(&norm1, &norm2);
    let differs = has_meaningful_diff(&edits, &lines1, &lines2, opts);

    if !differs {
        if opts.report_identical && !opts.json {
            let _ = writeln!(out, "Files {} and {} are identical", p1.display(), p2.display());
        }
        return Ok(false);
    }

    if opts.json {
        let ctx = match opts.format {
            DiffFormat::Unified(c) | DiffFormat::Context(c) => c,
            DiffFormat::Normal => 3,
        };
        let hunks = build_unified_hunks(&edits, &lines1, &lines2, ctx);
        json_out.push(format_json_file(&lbl1, &lbl2, &hunks));
        return Ok(true);
    }

    if opts.brief {
        let _ = writeln!(out, "Files {} and {} differ", p1.display(), p2.display());
        return Ok(true);
    }

    let res = match opts.format {
        DiffFormat::Normal => emit_normal(out, &edits, &lines1, &lines2, opts),
        DiffFormat::Unified(ctx) => {
            let hunks = build_unified_hunks(&edits, &lines1, &lines2, ctx);
            emit_unified(out, &lbl1, &lbl2, &hunks, opts)
        }
        DiffFormat::Context(ctx) => {
            let hunks = build_unified_hunks(&edits, &lines1, &lines2, ctx);
            emit_context(out, &lbl1, &lbl2, &hunks, opts)
        }
    };
    if let Err(e) = res {
        if e.kind() != io::ErrorKind::BrokenPipe {
            return Err(e.to_string());
        }
    }
    Ok(true)
}

fn same_inode(p1: &Path, p2: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (fs::metadata(p1), fs::metadata(p2)) {
        (Ok(m1), Ok(m2)) => m1.dev() == m2.dev() && m1.ino() == m2.ino(),
        _ => false,
    }
}

fn diff_dirs(
    d1: &Path,
    d2: &Path,
    opts: &Options,
    out: &mut impl Write,
    json_out: &mut Vec<String>,
) -> Result<bool, String> {
    if same_inode(d1, d2) {
        return Ok(false);
    }
    let mut names = BTreeSet::new();
    for entry in fs::read_dir(d1).map_err(|e| format!("{}: {e}", d1.display()))? {
        if let Ok(ent) = entry {
            names.insert(ent.file_name());
        }
    }
    for entry in fs::read_dir(d2).map_err(|e| format!("{}: {e}", d2.display()))? {
        if let Ok(ent) = entry {
            names.insert(ent.file_name());
        }
    }

    let mut any_diff = false;
    for name in names {
        let p1 = d1.join(&name);
        let p2 = d2.join(&name);
        let m1 = fs::metadata(&p1).ok();
        let m2 = fs::metadata(&p2).ok();

        match (m1, m2) {
            (Some(a), Some(b)) if a.is_dir() && b.is_dir() => {
                if opts.recursive {
                    any_diff |= diff_dirs(&p1, &p2, opts, out, json_out)?;
                } else if !opts.json {
                    let _ = writeln!(out, "Common subdirectories: {} and {}", p1.display(), p2.display());
                }
            }
            (Some(_), Some(_)) => {
                any_diff |= diff_files(&p1, &p2, opts, out, json_out)?;
            }
            (Some(a), None) => {
                if opts.new_file && !a.is_dir() {
                    any_diff |= diff_files(&p1, &p2, opts, out, json_out)?;
                } else {
                    if !opts.json {
                        let _ = writeln!(out, "Only in {}: {}", d1.display(), name.to_string_lossy());
                    }
                    any_diff = true;
                }
            }
            (None, Some(b)) => {
                if opts.new_file && !b.is_dir() {
                    any_diff |= diff_files(&p1, &p2, opts, out, json_out)?;
                } else {
                    if !opts.json {
                        let _ = writeln!(out, "Only in {}: {}", d2.display(), name.to_string_lossy());
                    }
                    any_diff = true;
                }
            }
            (None, None) => {}
        }
    }
    Ok(any_diff)
}

pub fn run(args: &[OsString]) -> ExitCode {
    let mut color_mode = ColorMode::Never;
    let mut opts = Options {
        format: DiffFormat::Normal,
        brief: false,
        report_identical: false,
        ignore_case: false,
        ignore_space_change: false,
        ignore_all_space: false,
        ignore_blank_lines: false,
        recursive: false,
        new_file: false,
        text_mode: false,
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
                if s == "--brief" {
                    opts.brief = true;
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
                if let Some(lbl) = s.strip_prefix("--label=") {
                    opts.labels.push(lbl.to_string());
                    i += 1;
                    continue;
                }
            }
            if b.len() > 1 && b[0] == b'-' {
                let mut j = 1;
                while j < b.len() {
                    match b[j] {
                        b'u' => opts.format = DiffFormat::Unified(3),
                        b'c' => opts.format = DiffFormat::Context(3),
                        b'q' => opts.brief = true,
                        b's' => opts.report_identical = true,
                        b'i' => opts.ignore_case = true,
                        b'b' => opts.ignore_space_change = true,
                        b'w' => opts.ignore_all_space = true,
                        b'B' => opts.ignore_blank_lines = true,
                        b'r' => opts.recursive = true,
                        b'N' => opts.new_file = true,
                        b'a' => opts.text_mode = true,
                        b'U' | b'C' | b'L' => {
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
                                b'U' => match val.parse::<usize>() {
                                    Ok(n) => opts.format = DiffFormat::Unified(n),
                                    Err(_) => return usage(),
                                },
                                b'C' => match val.parse::<usize>() {
                                    Ok(n) => opts.format = DiffFormat::Context(n),
                                    Err(_) => return usage(),
                                },
                                b'L' => opts.labels.push(val),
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
        diff_dirs(p1, p2, &opts, &mut out, &mut json_out)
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
        let a: Vec<String> = vec!["a", "b", "c", "d"].into_iter().map(String::from).collect();
        let b: Vec<String> = vec!["a", "x", "c", "d", "e"].into_iter().map(String::from).collect();
        let edits = myers_diff(&a, &b);
        assert!(edits.contains(&Edit::Delete(1)));
        assert!(edits.contains(&Edit::Insert(1)));
        assert!(edits.contains(&Edit::Insert(4)));
    }
}
