use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::process::ExitStatusExt;
use std::process::{Child, Command, ExitCode};
use std::thread;
use std::time::Duration;

use robust_core::CmdResult;

struct Options {
    null_sep: bool,
    eof_str: Option<String>,
    replace_i: Option<String>,
    replace_limit: Option<usize>,
    replace_j: Option<String>,
    max_lines: Option<usize>,
    max_args: Option<usize>,
    max_chars: usize,
    max_procs: usize,
    no_run_if_empty: bool,
    trace: bool,
    interactive: bool,
    utility: OsString,
    util_args: Vec<OsString>,
}

fn usage() -> ExitCode {
    eprintln!(
        "usage: xargs [-0prtx] [-E eofstr] [-I replstr] [-J replstr] [-L number] \
[-n number] [-P maxprocs] [-s size] [utility [argument ...]]"
    );
    ExitCode::FAILURE
}

fn parse_args(args: &[OsString]) -> Result<Options, ExitCode> {
    let mut null_sep = false;
    let mut eof_str: Option<String> = None;
    let mut replace_i: Option<String> = None;
    let mut replace_limit: Option<usize> = Some(5);
    let mut replace_j: Option<String> = None;
    let mut max_lines: Option<usize> = None;
    let mut max_args: Option<usize> = None;
    let mut max_chars: usize = 128 * 1024;
    let mut max_procs: usize = 1;
    let mut no_run_if_empty = false;
    let mut trace = false;
    let mut interactive = false;

    let mut i = 0;
    while i < args.len() {
        let s = args[i].to_string_lossy();
        if s == "--" {
            i += 1;
            break;
        }
        if !s.starts_with('-') || s == "-" {
            break;
        }
        if s.starts_with("--") {
            if s == "--null" {
                null_sep = true;
            } else if s == "--no-run-if-empty" {
                no_run_if_empty = true;
            } else if s == "--verbose" {
                trace = true;
            } else if s == "--interactive" {
                interactive = true;
                trace = true;
            } else if s == "--exit" {
                // accepted
            } else if let Some(v) = s.strip_prefix("--max-args=") {
                max_args = Some(v.parse().map_err(|_| usage())?);
            } else if let Some(v) = s.strip_prefix("--max-procs=") {
                max_procs = v.parse().map_err(|_| usage())?;
            } else if let Some(v) = s.strip_prefix("--max-chars=") {
                max_chars = v.parse().map_err(|_| usage())?;
            } else {
                return Err(usage());
            }
            i += 1;
            continue;
        }

        let chars: Vec<char> = s[1..].chars().collect();
        let mut idx = 0;
        while idx < chars.len() {
            match chars[idx] {
                '0' => null_sep = true,
                'r' => no_run_if_empty = true,
                't' => trace = true,
                'p' => {
                    interactive = true;
                    trace = true;
                }
                'x' | 'o' => {}
                'E' | 'I' | 'J' | 'L' | 'n' | 'P' | 's' | 'R' | 'S' => {
                    let flag = chars[idx];
                    let rest: String = chars[idx + 1..].iter().collect();
                    let val = if !rest.is_empty() {
                        rest
                    } else {
                        i += 1;
                        if i >= args.len() {
                            return Err(usage());
                        }
                        args[i].to_string_lossy().into_owned()
                    };
                    match flag {
                        'E' => {
                            eof_str = if val.is_empty() { None } else { Some(val) };
                        }
                        'I' => {
                            replace_i = Some(val);
                            max_lines = Some(1);
                        }
                        'J' => {
                            replace_j = Some(val);
                        }
                        'L' => {
                            let n: usize = val.parse().map_err(|_| usage())?;
                            if n == 0 {
                                return Err(usage());
                            }
                            max_lines = Some(n);
                        }
                        'n' => {
                            let n: usize = val.parse().map_err(|_| usage())?;
                            if n == 0 {
                                return Err(usage());
                            }
                            let arg_max = unsafe { libc::sysconf(libc::_SC_ARG_MAX) };
                            if arg_max > 0 && n > arg_max as usize {
                                eprintln!("xargs: maxargs {val}: too large");
                                return Err(ExitCode::FAILURE);
                            }
                            max_args = Some(n);
                        }
                        'P' => {
                            let n: usize = val.parse().map_err(|_| usage())?;
                            max_procs = if n == 0 { 64 } else { n };
                        }
                        's' => {
                            let n: usize = val.parse().map_err(|_| usage())?;
                            if n == 0 {
                                return Err(usage());
                            }
                            max_chars = n;
                        }
                        'R' => {
                            let n: isize = val.parse().map_err(|_| usage())?;
                            replace_limit = if n <= 0 { None } else { Some(n as usize) };
                        }
                        'S' => {}
                        _ => unreachable!(),
                    }
                    break;
                }
                other => {
                    eprintln!("xargs: illegal option -- {other}");
                    return Err(usage())
                }
            }
            idx += 1;
        }
        i += 1;
    }

    let (utility, util_args) = if i < args.len() {
        (args[i].clone(), args[i + 1..].to_vec())
    } else {
        (OsString::from("/bin/echo"), Vec::new())
    };

    Ok(Options {
        null_sep,
        eof_str,
        replace_i,
        replace_limit,
        replace_j,
        max_lines,
        max_args,
        max_chars,
        max_procs,
        no_run_if_empty,
        trace,
        interactive,
        utility,
        util_args,
    })
}

fn read_items_null<R: Read>(reader: R) -> io::Result<Vec<String>> {
    let mut br = BufReader::new(reader);
    let mut items = Vec::new();
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let n = br.read_until(b'\0', &mut buf)?;
        if n == 0 {
            break;
        }
        if buf.last() == Some(&b'\0') {
            buf.pop();
        }
        items.push(String::from_utf8_lossy(&buf).into_owned());
    }
    Ok(items)
}

fn read_lines_mode<R: Read>(reader: R, eof_str: Option<&str>) -> io::Result<Vec<String>> {
    let mut br = BufReader::new(reader);
    let mut lines = Vec::new();
    let mut line = String::new();
    loop {
        line.clear();
        let n = br.read_line(&mut line)?;
        if n == 0 {
            break;
        }
        let trimmed = line.trim_end_matches(['\n', '\r']);
        if let Some(eof) = eof_str {
            if trimmed == eof {
                break;
            }
        }
        let s = trimmed.trim_start_matches([' ', '\t']);
        if !s.is_empty() {
            lines.push(s.to_string());
        }
    }
    Ok(lines)
}

fn read_items_whitespace<R: Read>(mut reader: R, eof_str: Option<&str>) -> io::Result<Vec<Vec<String>>> {
    let mut content = String::new();
    reader.read_to_string(&mut content)?;

    let mut all_lines = Vec::new();
    let mut line_tokens = Vec::new();
    let mut cur = String::new();
    let mut in_word = false;
    let mut in_single = false;
    let mut in_double = false;
    let mut hit_eof = false;
    let chars: Vec<char> = content.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else {
                cur.push(ch);
            }
        } else if in_double {
            if ch == '"' {
                in_double = false;
            } else {
                cur.push(ch);
            }
        } else {
            match ch {
                ' ' | '\t' | '\r' => {
                    if in_word {
                        let tok = std::mem::take(&mut cur);
                        if eof_str.is_some_and(|e| e == tok) {
                            hit_eof = true;
                            break;
                        }
                        line_tokens.push(tok);
                        in_word = false;
                    }
                }
                '\n' => {
                    if in_word {
                        let tok = std::mem::take(&mut cur);
                        if eof_str.is_some_and(|e| e == tok) {
                            hit_eof = true;
                            break;
                        }
                        line_tokens.push(tok);
                        in_word = false;
                    }
                    if !line_tokens.is_empty() {
                        all_lines.push(std::mem::take(&mut line_tokens));
                    }
                }
                '\'' => {
                    in_single = true;
                    in_word = true;
                }
                '"' => {
                    in_double = true;
                    in_word = true;
                }
                '\\' => {
                    in_word = true;
                    if i + 1 < chars.len() {
                        i += 1;
                        cur.push(chars[i]);
                    }
                }
                _ => {
                    in_word = true;
                    cur.push(ch);
                }
            }
        }
        i += 1;
    }

    if in_word && !hit_eof {
        let tok = std::mem::take(&mut cur);
        if !eof_str.is_some_and(|e| e == tok) {
            line_tokens.push(tok);
        }
    }
    if !line_tokens.is_empty() {
        all_lines.push(line_tokens);
    }

    Ok(all_lines)
}

fn confirm_prompt() -> bool {
    let Ok(tty) = File::open("/dev/tty") else {
        return false;
    };
    let mut br = BufReader::new(tty);
    let mut resp = String::new();
    if br.read_line(&mut resp).is_ok() {
        resp.starts_with('y') || resp.starts_with('Y')
    } else {
        false
    }
}

fn update_exit(worst: &mut u8, status: std::process::ExitStatus) {
    if let Some(code) = status.code() {
        if code == 255 {
            *worst = (*worst).max(124);
        } else if code != 0 {
            *worst = (*worst).max(1);
        }
    } else if status.signal().is_some() {
        *worst = (*worst).max(125);
    }
}

fn reap_children(children: &mut Vec<Child>, max_procs: usize, wait_all: bool, worst: &mut u8) {
    loop {
        let mut idx = 0;
        while idx < children.len() {
            match children[idx].try_wait() {
                Ok(Some(st)) => {
                    update_exit(worst, st);
                    children.swap_remove(idx);
                }
                Ok(None) => idx += 1,
                Err(_) => {
                    children.swap_remove(idx);
                }
            }
        }
        if wait_all {
            if children.is_empty() {
                break;
            }
        } else if children.len() < max_procs {
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
}

fn invoke_batch(
    opts: &Options,
    cmd_args: &[OsString],
    children: &mut Vec<Child>,
    worst: &mut u8,
) {
    if opts.trace {
        let mut line = opts.utility.to_string_lossy().into_owned();
        for a in cmd_args {
            line.push(' ');
            line.push_str(&a.to_string_lossy());
        }
        if opts.interactive {
            eprint!("{line}?...");
            let _ = io::stderr().flush();
            if !confirm_prompt() {
                return;
            }
        } else {
            eprintln!("{line}");
        }
    }

    reap_children(children, opts.max_procs, false, worst);

    match Command::new(&opts.utility).args(cmd_args).spawn() {
        Ok(child) => children.push(child),
        Err(e) => {
            eprintln!("xargs: {}: {e}", opts.utility.to_string_lossy());
            let code = if e.kind() == io::ErrorKind::NotFound {
                127
            } else {
                126
            };
            *worst = (*worst).max(code);
        }
    }
}

pub fn run(args: &[OsString]) -> CmdResult {
    let opts = match parse_args(args) {
        Ok(o) => o,
        Err(code) => return code,
    };

    let stdin = io::stdin();
    let mut children: Vec<Child> = Vec::new();
    let mut worst: u8 = 0;

    // -I replstr mode: one command invocation per input line/item, replacing replstr
    if let Some(ref repl) = opts.replace_i {
        let items = if opts.null_sep {
            read_items_null(stdin.lock())
        } else {
            read_lines_mode(stdin.lock(), opts.eof_str.as_deref())
        };
        let items = match items {
            Ok(v) => v,
            Err(e) => {
                eprintln!("xargs: {e}");
                return ExitCode::FAILURE;
            }
        };
        for item in items {
            let mut replaced_args = 0usize;
            let expanded: Vec<OsString> = opts
                .util_args
                .iter()
                .map(|a| {
                    let s = a.to_string_lossy();
                    let can_replace = opts
                        .replace_limit
                        .is_none_or(|lim| replaced_args < lim);
                    if can_replace && s.contains(repl.as_str()) {
                        replaced_args += 1;
                        OsString::from(s.replace(repl.as_str(), &item))
                    } else {
                        a.clone()
                    }
                })
                .collect();
            invoke_batch(&opts, &expanded, &mut children, &mut worst);
        }
        reap_children(&mut children, opts.max_procs, true, &mut worst);
        return ExitCode::from(worst);
    }

    // Read batches of tokens
    let batches: Vec<Vec<String>> = if opts.null_sep {
        let items = match read_items_null(stdin.lock()) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("xargs: {e}");
                return ExitCode::FAILURE;
            }
        };
        items
            .into_iter()
            .map(|s| if s.is_empty() { Vec::new() } else { vec![s] })
            .collect()
    } else {
        match read_items_whitespace(stdin.lock(), opts.eof_str.as_deref()) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("xargs: {e}");
                return ExitCode::FAILURE;
            }
        }
    };

    if batches.is_empty() {
        if !opts.no_run_if_empty {
            invoke_batch(&opts, &opts.util_args, &mut children, &mut worst);
            reap_children(&mut children, opts.max_procs, true, &mut worst);
        }
        return ExitCode::from(worst);
    }

    let base_chars: usize = opts.utility.len()
        + opts.util_args.iter().map(|a| a.len() + 1).sum::<usize>();

    let mut cur_batch: Vec<String> = Vec::new();
    let mut cur_chars = base_chars;
    let mut cur_lines = 0usize;

    let flush_batch = |batch: &mut Vec<String>,
                       children: &mut Vec<Child>,
                       worst: &mut u8| {
        if batch.is_empty() {
            return;
        }
        let mut final_args = Vec::with_capacity(opts.util_args.len() + batch.len());
        if let Some(ref jrepl) = opts.replace_j {
            let mut replaced = false;
            for a in &opts.util_args {
                if !replaced && a.to_string_lossy() == jrepl.as_str() {
                    for b in batch.iter() {
                        final_args.push(OsString::from(b));
                    }
                    replaced = true;
                } else {
                    final_args.push(a.clone());
                }
            }
            if !replaced {
                for b in batch.iter() {
                    final_args.push(OsString::from(b));
                }
            }
        } else {
            final_args.extend(opts.util_args.iter().cloned());
            for b in batch.iter() {
                final_args.push(OsString::from(b));
            }
        }
        batch.clear();
        invoke_batch(&opts, &final_args, children, worst);
    };

    for line_tokens in batches {
        for tok in line_tokens {
            let tok_len = tok.len() + 1;
            let hit_args = opts.max_args.is_some_and(|m| cur_batch.len() >= m);
            let hit_chars = !cur_batch.is_empty() && cur_chars + tok_len > opts.max_chars;
            if hit_args || hit_chars {
                flush_batch(&mut cur_batch, &mut children, &mut worst);
                cur_chars = base_chars;
                cur_lines = 0;
            }
            cur_chars += tok_len;
            cur_batch.push(tok);
        }
        cur_lines += 1;
        if let Some(ml) = opts.max_lines {
            if cur_lines >= ml {
                flush_batch(&mut cur_batch, &mut children, &mut worst);
                cur_chars = base_chars;
                cur_lines = 0;
            }
        }
    }

    if !cur_batch.is_empty() {
        flush_batch(&mut cur_batch, &mut children, &mut worst);
    }

    reap_children(&mut children, opts.max_procs, true, &mut worst);
    ExitCode::from(worst)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_whitespace_and_quotes() {
        let lines = read_items_whitespace(&b"a 'b c' \"d e\"\nf\\ g\n"[..], None).unwrap();
        assert_eq!(lines, vec![vec!["a", "b c", "d e"], vec!["f g"]]);
    }
}
