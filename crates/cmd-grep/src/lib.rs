use std::collections::VecDeque;
use std::ffi::{CString, OsString};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use regex::{Regex, RegexBuilder};
use robust_core::{enter_sandbox, json_quote, stdout_is_tty};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchMode {
    Bre,
    Ere,
    Fixed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ColorMode {
    Never,
    Auto,
    Always,
}

struct Options {
    mode: MatchMode,
    ignore_case: bool,    // -i
    invert: bool,         // -v
    line_number: bool,    // -n
    count_only: bool,     // -c
    files_with: bool,     // -l
    files_without: bool,  // -L
    quiet: bool,          // -q
    suppress_err: bool,   // -s
    word_match: bool,     // -w
    line_match: bool,     // -x
    only_matching: bool,  // -o
    byte_offset: bool,    // -b
    force_filename: Option<bool>, // -H (Some(true)) / -h (Some(false))
    max_count: Option<usize>,     // -m
    after: usize,         // -A
    before: usize,        // -B
    recursive: bool,      // -r / -R
    follow_links: bool,   // -R
    includes: Vec<String>,
    excludes: Vec<String>,
    exclude_dirs: Vec<String>,
    color: bool,
    json: bool,
}

fn usage(prog: &str) -> ExitCode {
    eprintln!("usage: {prog} [-abcDEFGHhIiLlmnOopqRsUVvwxz] [-A num] [-B num] [-C num]");
    eprintln!("       [-e pattern] [-f file] [-m num] [--color[=when]] [pattern] [file ...]");
    ExitCode::from(2)
}

fn print_help(prog: &str) {
    println!("usage: {prog} [-abcDEFGHhIiLlmnOopqRsUVvwxz] [-A num] [-B num] [-C num]");
    println!("       [-e pattern] [-f file] [-m num] [--color[=when]] [pattern] [file ...]");
    println!();
    println!("ROBUST extensions:");
    println!("  --json                       Output match records as JSON");
    println!("  --help                       Display this help message");
}

/// Convert POSIX BRE pattern into ERE compatible with Rust `regex`.
pub fn bre_to_ere(pat: &str) -> String {
    let chars: Vec<char> = pat.chars().collect();
    let mut out = String::with_capacity(pat.len() + 8);
    let mut i = 0;
    let mut in_bracket = false;

    while i < chars.len() {
        let c = chars[i];
        if in_bracket {
            out.push(c);
            if c == '\\' && i + 1 < chars.len() {
                i += 1;
                out.push(chars[i]);
            } else if c == ']' {
                in_bracket = false;
            }
            i += 1;
            continue;
        }
        match c {
            '[' => {
                in_bracket = true;
                out.push('[');
                if i + 1 < chars.len() && chars[i + 1] == '^' {
                    i += 1;
                    out.push('^');
                }
                if i + 1 < chars.len() && chars[i + 1] == ']' {
                    i += 1;
                    out.push(']');
                }
            }
            '\\' if i + 1 < chars.len() => {
                let next = chars[i + 1];
                match next {
                    '(' | ')' | '{' | '}' | '+' | '?' | '|' => out.push(next),
                    _ => {
                        out.push('\\');
                        out.push(next);
                    }
                }
                i += 1;
            }
            '(' | ')' | '{' | '}' | '+' | '?' | '|' => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
        i += 1;
    }
    out
}

fn build_regex(patterns: &[String], opts: &Options) -> Result<Regex, String> {
    let mut parts = Vec::with_capacity(patterns.len());
    for p in patterns {
        let core = match opts.mode {
            MatchMode::Fixed => regex::escape(p),
            MatchMode::Bre => bre_to_ere(p),
            MatchMode::Ere => p.clone(),
        };
        let wrapped = if opts.line_match {
            format!("^(?:{core})$")
        } else if opts.word_match {
            format!(r"\b(?:{core})\b")
        } else {
            format!("(?:{core})")
        };
        parts.push(wrapped);
    }
    let combined = parts.join("|");
    RegexBuilder::new(&combined)
        .case_insensitive(opts.ignore_case)
        .build()
        .map_err(|e| e.to_string())
}

fn fnmatch_any(name: &str, patterns: &[String]) -> bool {
    let Ok(c_name) = CString::new(name) else {
        return false;
    };
    for pat in patterns {
        if let Ok(c_pat) = CString::new(pat.as_str()) {
            if unsafe { libc::fnmatch(c_pat.as_ptr(), c_name.as_ptr(), 0) } == 0 {
                return true;
            }
        }
    }
    false
}

fn format_colored(line: &str, re: &Regex, color: bool) -> String {
    if !color {
        return line.to_string();
    }
    let mut out = String::with_capacity(line.len() + 16);
    let mut last = 0;
    for m in re.find_iter(line) {
        out.push_str(&line[last..m.start()]);
        out.push_str("\x1b[1;31m");
        out.push_str(m.as_str());
        out.push_str("\x1b[0m");
        last = m.end();
    }
    out.push_str(&line[last..]);
    out
}

fn emit_line(
    out: &mut impl Write,
    label: Option<&str>,
    line_no: usize,
    byte_off: usize,
    text: &str,
    sep: char,
    opts: &Options,
) -> io::Result<()> {
    if let Some(name) = label {
        if opts.color {
            write!(out, "\x1b[35m{name}\x1b[0m\x1b[36m{sep}\x1b[0m")?;
        } else {
            write!(out, "{name}{sep}")?;
        }
    }
    if opts.line_number {
        if opts.color {
            write!(out, "\x1b[32m{line_no}\x1b[0m\x1b[36m{sep}\x1b[0m")?;
        } else {
            write!(out, "{line_no}{sep}")?;
        }
    }
    if opts.byte_offset {
        write!(out, "{byte_off}{sep}")?;
    }
    writeln!(out, "{text}")
}

fn grep_reader<R: BufRead>(
    mut reader: R,
    label: Option<&str>,
    re: &Regex,
    opts: &Options,
    out: &mut impl Write,
    json_entries: &mut Vec<String>,
) -> io::Result<bool> {
    let mut line_buf = Vec::new();
    let mut line_no = 0usize;
    let mut byte_off = 0usize;
    let mut match_count = 0usize;
    let mut before_buf: VecDeque<(usize, usize, String)> = VecDeque::new();
    let mut after_rem = 0usize;
    let mut last_printed_line = 0usize;
    let mut any_printed_context = false;

    loop {
        line_buf.clear();
        let n = reader.read_until(b'\n', &mut line_buf)?;
        if n == 0 {
            break;
        }
        line_no += 1;
        let cur_off = byte_off;
        byte_off += n;

        let trimmed = if line_buf.ends_with(b"\n") {
            let mut end = line_buf.len() - 1;
            if end > 0 && line_buf[end - 1] == b'\r' {
                end -= 1;
            }
            &line_buf[..end]
        } else {
            &line_buf[..]
        };
        let line = String::from_utf8_lossy(trimmed);
        let raw_match = re.is_match(&line);
        let matched = if opts.invert { !raw_match } else { raw_match };

        if matched {
            match_count += 1;
            if opts.quiet {
                return Ok(true);
            }
            if opts.files_with {
                if let Some(name) = label {
                    writeln!(out, "{name}")?;
                }
                return Ok(true);
            }
            if !opts.count_only && !opts.files_without {
                if opts.json {
                    let (col_start, col_end) = re
                        .find(&line)
                        .map(|m| (m.start(), m.end()))
                        .unwrap_or((0, 0));
                    let file_json = match label {
                        Some(f) => json_quote(f),
                        None => "null".to_string(),
                    };
                    json_entries.push(format!(
                        "  {{\"file\":{},\"line\":{},\"byte_offset\":{},\"match_start\":{},\"match_end\":{},\"text\":{}}}",
                        file_json,
                        line_no,
                        cur_off,
                        col_start,
                        col_end,
                        json_quote(&line)
                    ));
                } else if opts.only_matching && !opts.invert {
                    for m in re.find_iter(&line) {
                        let txt = if opts.color {
                            format!("\x1b[1;31m{}\x1b[0m", m.as_str())
                        } else {
                            m.as_str().to_string()
                        };
                        emit_line(out, label, line_no, cur_off + m.start(), &txt, ':', opts)?;
                    }
                } else {
                    // Print buffered -B context lines
                    if opts.before > 0 && !before_buf.is_empty() {
                        if any_printed_context
                            && before_buf.front().unwrap().0 > last_printed_line + 1
                        {
                            writeln!(out, "--")?;
                        }
                        while let Some((bno, boff, btext)) = before_buf.pop_front() {
                            if bno > last_printed_line {
                                emit_line(out, label, bno, boff, &btext, '-', opts)?;
                                last_printed_line = bno;
                            }
                        }
                    } else if any_printed_context
                        && (opts.before > 0 || opts.after > 0)
                        && line_no > last_printed_line + 1
                    {
                        writeln!(out, "--")?;
                    }

                    let rendered = if opts.invert {
                        line.to_string()
                    } else {
                        format_colored(&line, re, opts.color)
                    };
                    emit_line(out, label, line_no, cur_off, &rendered, ':', opts)?;
                    last_printed_line = line_no;
                    any_printed_context = true;
                    after_rem = opts.after;
                }
            }

            if let Some(max) = opts.max_count {
                if match_count >= max {
                    break;
                }
            }
        } else if !opts.count_only && !opts.files_with && !opts.files_without && !opts.quiet && !opts.json {
            if after_rem > 0 {
                emit_line(out, label, line_no, cur_off, &line, '-', opts)?;
                last_printed_line = line_no;
                after_rem -= 1;
            } else if opts.before > 0 {
                if before_buf.len() == opts.before {
                    before_buf.pop_front();
                }
                before_buf.push_back((line_no, cur_off, line.into_owned()));
            }
        }
    }

    if opts.files_without && match_count == 0 {
        if let Some(name) = label {
            writeln!(out, "{name}")?;
        }
    } else if opts.count_only && !opts.quiet && !opts.json {
        if let Some(name) = label {
            writeln!(out, "{name}:{match_count}")?;
        } else {
            writeln!(out, "{match_count}")?;
        }
    }

    Ok(match_count > 0)
}

fn collect_files(path: &Path, opts: &Options, out: &mut Vec<PathBuf>, had_err: &mut bool) {
    let meta = if opts.follow_links {
        fs::metadata(path)
    } else {
        fs::symlink_metadata(path)
    };
    let meta = match meta {
        Ok(m) => m,
        Err(e) => {
            if !opts.suppress_err {
                eprintln!("grep: {}: {e}", path.display());
            }
            *had_err = true;
            return;
        }
    };

    if meta.is_dir() {
        if !opts.recursive {
            if !opts.suppress_err {
                eprintln!("grep: {}: Is a directory", path.display());
            }
            *had_err = true;
            return;
        }
        if let Some(name) = path.file_name().and_then(|s| s.to_str()) {
            if !opts.exclude_dirs.is_empty() && fnmatch_any(name, &opts.exclude_dirs) {
                return;
            }
        }
        match fs::read_dir(path) {
            Ok(rd) => {
                let mut entries: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|x| x.path())).collect();
                entries.sort();
                for ent in entries {
                    collect_files(&ent, opts, out, had_err);
                }
            }
            Err(e) => {
                if !opts.suppress_err {
                    eprintln!("grep: {}: {e}", path.display());
                }
                *had_err = true;
            }
        }
        return;
    }

    if let Some(name) = path.file_name().and_then(|s| s.to_str()) {
        if !opts.includes.is_empty() && !fnmatch_any(name, &opts.includes) {
            return;
        }
        if !opts.excludes.is_empty() && fnmatch_any(name, &opts.excludes) {
            return;
        }
    }
    out.push(path.to_path_buf());
}

fn run_with_mode(args: &[OsString], default_mode: MatchMode) -> ExitCode {
    let prog = match default_mode {
        MatchMode::Bre => "grep",
        MatchMode::Ere => "egrep",
        MatchMode::Fixed => "fgrep",
    };
    let mut color_mode = ColorMode::Never;
    let mut opts = Options {
        mode: default_mode,
        ignore_case: false,
        invert: false,
        line_number: false,
        count_only: false,
        files_with: false,
        files_without: false,
        quiet: false,
        suppress_err: false,
        word_match: false,
        line_match: false,
        only_matching: false,
        byte_offset: false,
        force_filename: None,
        max_count: None,
        after: 0,
        before: 0,
        recursive: false,
        follow_links: false,
        includes: Vec::new(),
        excludes: Vec::new(),
        exclude_dirs: Vec::new(),
        color: false,
        json: false,
    };

    let mut patterns: Vec<String> = Vec::new();
    let mut positional: Vec<OsString> = Vec::new();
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
                print_help(prog);
                return ExitCode::SUCCESS;
            }
            if b == b"--json" {
                opts.json = true;
                i += 1;
                continue;
            }
            if let Some(s) = args[i].to_str() {
                if s == "--color" || s == "--color=auto" || s == "--colour" || s == "--colour=auto" {
                    color_mode = ColorMode::Auto;
                    i += 1;
                    continue;
                }
                if s == "--color=always" || s == "--colour=always" {
                    color_mode = ColorMode::Always;
                    i += 1;
                    continue;
                }
                if s == "--color=never" || s == "--colour=never" {
                    color_mode = ColorMode::Never;
                    i += 1;
                    continue;
                }
                if let Some(v) = s.strip_prefix("--include=") {
                    opts.includes.push(v.to_string());
                    i += 1;
                    continue;
                }
                if let Some(v) = s.strip_prefix("--exclude=") {
                    opts.excludes.push(v.to_string());
                    i += 1;
                    continue;
                }
                if let Some(v) = s.strip_prefix("--exclude-dir=") {
                    opts.exclude_dirs.push(v.to_string());
                    i += 1;
                    continue;
                }
            }
            if b.len() > 1 && b[0] == b'-' {
                let mut j = 1;
                while j < b.len() {
                    match b[j] {
                        b'E' => opts.mode = MatchMode::Ere,
                        b'F' => opts.mode = MatchMode::Fixed,
                        b'G' => opts.mode = MatchMode::Bre,
                        b'i' => opts.ignore_case = true,
                        b'v' => opts.invert = true,
                        b'n' => opts.line_number = true,
                        b'c' => opts.count_only = true,
                        b'l' => opts.files_with = true,
                        b'L' => opts.files_without = true,
                        b'q' => opts.quiet = true,
                        b's' => opts.suppress_err = true,
                        b'w' => opts.word_match = true,
                        b'x' => opts.line_match = true,
                        b'o' => opts.only_matching = true,
                        b'b' => opts.byte_offset = true,
                        b'H' => opts.force_filename = Some(true),
                        b'h' => opts.force_filename = Some(false),
                        b'r' => opts.recursive = true,
                        b'R' => {
                            opts.recursive = true;
                            opts.follow_links = true;
                        }
                        b'a' | b'I' => {}
                        b'e' | b'f' | b'm' | b'A' | b'B' | b'C' => {
                            let opt = b[j];
                            let val = if j + 1 < b.len() {
                                String::from_utf8_lossy(&b[j + 1..]).into_owned()
                            } else if i + 1 < args.len() {
                                i += 1;
                                args[i].to_string_lossy().into_owned()
                            } else {
                                return usage(prog);
                            };
                            match opt {
                                b'e' => {
                                    for line in val.split('\n') {
                                        patterns.push(line.to_string());
                                    }
                                }
                                b'f' => match fs::read_to_string(&val) {
                                    Ok(content) => {
                                        for line in content.lines() {
                                            patterns.push(line.to_string());
                                        }
                                    }
                                    Err(e) => {
                                        eprintln!("grep: {val}: {e}");
                                        return ExitCode::from(2);
                                    }
                                },
                                b'm' => match val.parse::<usize>() {
                                    Ok(n) => opts.max_count = Some(n),
                                    Err(_) => {
                                        eprintln!("grep: invalid max count: {val}");
                                        return ExitCode::from(2);
                                    }
                                },
                                b'A' => match val.parse::<usize>() {
                                    Ok(n) => opts.after = n,
                                    Err(_) => {
                                        eprintln!("grep: invalid context length: {val}");
                                        return ExitCode::from(2);
                                    }
                                },
                                b'B' => match val.parse::<usize>() {
                                    Ok(n) => opts.before = n,
                                    Err(_) => {
                                        eprintln!("grep: invalid context length: {val}");
                                        return ExitCode::from(2);
                                    }
                                },
                                b'C' => match val.parse::<usize>() {
                                    Ok(n) => {
                                        opts.before = n;
                                        opts.after = n;
                                    }
                                    Err(_) => {
                                        eprintln!("grep: invalid context length: {val}");
                                        return ExitCode::from(2);
                                    }
                                },
                                _ => unreachable!(),
                            }
                            break;
                        }
                        other => {
                            eprintln!("grep: illegal option -- {}", other as char);
                            return usage(prog);
                        }
                    }
                    j += 1;
                }
                i += 1;
                continue;
            }
            parsing_opts = false;
        }
        positional.push(args[i].clone());
        i += 1;
    }

    if patterns.is_empty() {
        if positional.is_empty() {
            return usage(prog);
        }
        let p = positional.remove(0).to_string_lossy().into_owned();
        for line in p.split('\n') {
            patterns.push(line.to_string());
        }
    }

    opts.color = match color_mode {
        ColorMode::Always => true,
        ColorMode::Never => false,
        ColorMode::Auto => stdout_is_tty(),
    };

    let re = match build_regex(&patterns, &opts) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("grep: {e}");
            return ExitCode::from(2);
        }
    };

    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());
    let mut json_entries = Vec::new();
    let mut any_match = false;
    let mut had_err = false;

    if positional.is_empty() && !opts.recursive {
        let _ = enter_sandbox();
        let label = if opts.force_filename == Some(true) {
            Some("(standard input)")
        } else {
            None
        };
        match grep_reader(
            BufReader::new(io::stdin().lock()),
            label,
            &re,
            &opts,
            &mut out,
            &mut json_entries,
        ) {
            Ok(m) => any_match |= m,
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => {}
            Err(e) => {
                if !opts.suppress_err {
                    eprintln!("grep: stdin: {e}");
                }
                had_err = true;
            }
        }
    } else {
        let roots: Vec<PathBuf> = if positional.is_empty() {
            vec![PathBuf::from(".")]
        } else {
            positional.into_iter().map(PathBuf::from).collect()
        };

        let mut files = Vec::new();
        for r in &roots {
            if r == Path::new("-") {
                files.push(r.clone());
            } else {
                collect_files(r, &opts, &mut files, &mut had_err);
            }
        }

        let show_filename = match opts.force_filename {
            Some(b) => b,
            None => files.len() > 1 || opts.recursive,
        };

        for path in &files {
            if path == Path::new("-") {
                let lbl = if show_filename {
                    Some("(standard input)")
                } else {
                    None
                };
                match grep_reader(
                    BufReader::new(io::stdin().lock()),
                    lbl,
                    &re,
                    &opts,
                    &mut out,
                    &mut json_entries,
                ) {
                    Ok(m) => {
                        any_match |= m;
                        if m && opts.quiet {
                            break;
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::BrokenPipe => break,
                    Err(e) => {
                        if !opts.suppress_err {
                            eprintln!("grep: stdin: {e}");
                        }
                        had_err = true;
                    }
                }
                continue;
            }

            let path_str = path.to_string_lossy();
            let lbl = if show_filename || opts.files_with || opts.files_without || opts.json {
                Some(path_str.as_ref())
            } else {
                None
            };
            match File::open(path) {
                Ok(f) => match grep_reader(
                    BufReader::new(f),
                    lbl,
                    &re,
                    &opts,
                    &mut out,
                    &mut json_entries,
                ) {
                    Ok(m) => {
                        any_match |= m;
                        if m && opts.quiet {
                            break;
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::BrokenPipe => break,
                    Err(e) => {
                        if !opts.suppress_err {
                            eprintln!("grep: {}: {e}", path.display());
                        }
                        had_err = true;
                    }
                },
                Err(e) => {
                    if !opts.suppress_err {
                        eprintln!("grep: {}: {e}", path.display());
                    }
                    had_err = true;
                }
            }
        }
    }

    if opts.json && !opts.quiet {
        if json_entries.is_empty() {
            let _ = writeln!(out, "[]");
        } else {
            let _ = writeln!(out, "[\n{}\n]", json_entries.join(",\n"));
        }
    }
    let _ = out.flush();

    if had_err && !opts.quiet {
        ExitCode::from(2)
    } else if any_match {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

pub fn run(args: &[OsString]) -> ExitCode {
    run_with_mode(args, MatchMode::Bre)
}

pub fn run_egrep(args: &[OsString]) -> ExitCode {
    run_with_mode(args, MatchMode::Ere)
}

pub fn run_fgrep(args: &[OsString]) -> ExitCode {
    run_with_mode(args, MatchMode::Fixed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bre_conversion() {
        assert_eq!(bre_to_ere(r"\(foo\|bar\)\+"), "(foo|bar)+");
        assert_eq!(bre_to_ere("a+b(c)"), r"a\+b\(c\)");
    }
}
