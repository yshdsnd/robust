use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::path::Path;
use std::process::ExitCode;

use robust_core::CmdResult;

struct Options {
    center: bool,
    format_dot: bool,
    split_only: bool,
    goal: usize,
    max_width: usize,
    files: Vec<OsString>,
}

fn usage() -> ExitCode {
    eprintln!("usage: fmt [-cmnps] [-d chars] [-l num] [-t num] [goal [maximum] | -width] [file ...]");
    ExitCode::FAILURE
}

fn parse_args(args: &[OsString]) -> Result<Options, ExitCode> {
    let mut center = false;
    let mut format_dot = false;
    let mut split_only = false;
    let mut goal: Option<usize> = None;
    let mut max_width: Option<usize> = None;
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
        let rest = &s[1..];
        if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()) {
            let w: usize = rest.parse().map_err(|_| usage())?;
            if w == 0 {
                return Err(usage());
            }
            goal = Some(w);
            max_width = Some(w);
            i += 1;
            continue;
        }
        let chars: Vec<char> = rest.chars().collect();
        let mut idx = 0;
        while idx < chars.len() {
            match chars[idx] {
                'c' => center = true,
                'h' => {
                    println!("usage: fmt [-cmnps] [-d chars] [-l num] [-t num] [goal [maximum] | -width] [file ...]");
                    return Err(ExitCode::SUCCESS);
                }
                'm' | 'p' => {}
                'n' => format_dot = true,
                's' => split_only = true,
                'd' | 'l' | 't' | 'w' => {
                    let flag = chars[idx];
                    let tail: String = chars[idx + 1..].iter().collect();
                    let val = if !tail.is_empty() {
                        tail
                    } else {
                        i += 1;
                        if i >= args.len() {
                            return Err(usage());
                        }
                        args[i].to_string_lossy().into_owned()
                    };
                    if flag == 'w' {
                        let w: usize = val.parse().map_err(|_| usage())?;
                        if w == 0 {
                            return Err(usage());
                        }
                        goal = Some(w);
                        max_width = Some(w);
                    }
                    break;
                }
                other => {
                    eprintln!("fmt: illegal option -- {other}");
                    return Err(usage())
                }
            }
            idx += 1;
        }
        i += 1;
    }

    // Optional positional goal [maximum] if numeric and not an existing file
    if goal.is_none() && i < args.len() {
        let s = args[i].to_string_lossy();
        if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) && !Path::new(&args[i]).exists() {
            if let Ok(g) = s.parse::<usize>() {
                if g > 0 {
                    goal = Some(g);
                    i += 1;
                    if i < args.len() {
                        let s2 = args[i].to_string_lossy();
                        if !s2.is_empty()
                            && s2.bytes().all(|b| b.is_ascii_digit())
                            && !Path::new(&args[i]).exists()
                        {
                            if let Ok(m) = s2.parse::<usize>() {
                                if m >= g {
                                    max_width = Some(m);
                                    i += 1;
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let g = goal.unwrap_or(65);
    let m = max_width.unwrap_or_else(|| g + 10);

    Ok(Options {
        center,
        format_dot,
        split_only,
        goal: g,
        max_width: m,
        files: args[i..].to_vec(),
    })
}

fn flush_paragraph<W: Write>(
    out: &mut W,
    indent: &str,
    words: &mut Vec<String>,
    goal: usize,
) -> io::Result<()> {
    if words.is_empty() {
        return Ok(());
    }
    let mut line = String::from(indent);
    let mut first = true;
    for w in words.drain(..) {
        if first {
            line.push_str(&w);
            first = false;
        } else if line.chars().count() + 1 + w.chars().count() <= goal {
            line.push(' ');
            line.push_str(&w);
        } else {
            writeln!(out, "{line}")?;
            line.clear();
            line.push_str(indent);
            line.push_str(&w);
        }
    }
    writeln!(out, "{line}")
}

fn fmt_stream<R: Read, W: Write>(reader: R, out: &mut W, opts: &Options) -> io::Result<()> {
    let mut br = BufReader::new(reader);
    let mut line = String::new();
    let mut para_words: Vec<String> = Vec::new();
    let mut para_indent = String::new();

    loop {
        line.clear();
        if br.read_line(&mut line)? == 0 {
            break;
        }
        let body = line.trim_end_matches(['\n', '\r']);

        if opts.center {
            let trimmed = body.trim();
            let len = trimmed.chars().count();
            if len < opts.goal {
                let pad = (opts.goal - len) / 2;
                writeln!(out, "{:pad$}{trimmed}", "")?;
            } else {
                writeln!(out, "{trimmed}")?;
            }
            continue;
        }

        if body.trim().is_empty() || (!opts.format_dot && body.starts_with('.')) {
            flush_paragraph(out, &para_indent, &mut para_words, opts.goal)?;
            writeln!(out, "{body}")?;
            continue;
        }

        let indent_len = body.len() - body.trim_start_matches([' ', '\t']).len();
        let cur_indent = &body[..indent_len];

        if opts.split_only {
            flush_paragraph(out, &para_indent, &mut para_words, opts.goal)?;
            if body.chars().count() <= opts.max_width {
                writeln!(out, "{body}")?;
            } else {
                let mut words: Vec<String> = body.split_whitespace().map(str::to_string).collect();
                flush_paragraph(out, cur_indent, &mut words, opts.goal)?;
            }
            continue;
        }

        if !para_words.is_empty() && cur_indent != para_indent {
            flush_paragraph(out, &para_indent, &mut para_words, opts.goal)?;
        }
        if para_words.is_empty() {
            para_indent = cur_indent.to_string();
        }
        for w in body.split_whitespace() {
            para_words.push(w.to_string());
        }
    }

    flush_paragraph(out, &para_indent, &mut para_words, opts.goal)?;
    out.flush()
}

pub fn run(args: &[OsString]) -> CmdResult {
    let opts = match parse_args(args) {
        Ok(o) => o,
        Err(code) => return code,
    };

    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());

    if opts.files.is_empty() {
        let stdin = io::stdin();
        if let Err(e) = fmt_stream(stdin.lock(), &mut out, &opts) {
            eprintln!("fmt: stdin: {e}");
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }

    let mut exit_code = ExitCode::SUCCESS;
    for arg in &opts.files {
        match File::open(Path::new(arg)) {
            Ok(f) => {
                if let Err(e) = fmt_stream(f, &mut out, &opts) {
                    eprintln!("fmt: {}: {e}", arg.to_string_lossy());
                    exit_code = ExitCode::FAILURE;
                }
            }
            Err(e) => {
                eprintln!("fmt: {}: {e}", arg.to_string_lossy());
                exit_code = ExitCode::FAILURE;
            }
        }
    }
    exit_code
}
