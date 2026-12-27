use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::process::ExitCode;

use robust_core::enter_sandbox;

fn usage() -> ExitCode {
    eprintln!("usage: rs [-[csCS][x][kKgGw][N]tTeEnyjhHmz] [rows [cols]]");
    ExitCode::FAILURE
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InSep {
    Whitespace,
    Single(char),   // -c
    Multiple(char), // -s
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutSep {
    Spaces,         // default
    Single(char),   // -C (appended after every element, including end of line)
    Gutter(char),   // -S (replaces gutter space character)
}

pub fn run(args: &[OsString]) -> ExitCode {
    let mut transpose = false;      // -t
    let mut pure_transpose = false; // -T
    let mut right_align = false;    // -j
    let mut squeeze_cols = false;   // -z
    let mut keep_excess = false;    // -m
    let mut line_is_elem = false;   // -e
    let mut pad_nulls = false;      // -n
    let mut recycle = false;        // -y
    let mut shape_only = false;     // -h
    let mut shape_lines = false;    // -H
    let mut width = 80usize;        // -w
    let mut gutter = 2usize;        // -g
    let mut gutter_pct = 0usize;    // -G
    let mut in_sep = InSep::Whitespace;
    let mut out_sep = OutSep::Spaces;
    let mut skip_lines = 0usize;    // -k
    let mut print_skip = 0usize;    // -K
    let mut any_flag = false;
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
                any_flag = true;
                let s = args[i].to_string_lossy();
                let chars: Vec<char> = s[1..].chars().collect();
                let mut j = 0;
                while j < chars.len() {
                    match chars[j] {
                        't' => transpose = true,
                        'T' => {
                            pure_transpose = true;
                            transpose = true;
                        }
                        'j' => right_align = true,
                        'z' => squeeze_cols = true,
                        'm' => keep_excess = true,
                        'e' => line_is_elem = true,
                        'E' => {}
                        'n' => pad_nulls = true,
                        'y' => recycle = true,
                        'h' => shape_only = true,
                        'H' => {
                            shape_only = true;
                            shape_lines = true;
                        }
                        'c' | 's' => {
                            let is_single = chars[j] == 'c';
                            let ch = if j + 1 < chars.len() {
                                j += 1;
                                chars[j]
                            } else {
                                '\t'
                            };
                            in_sep = if is_single {
                                InSep::Single(ch)
                            } else {
                                InSep::Multiple(ch)
                            };
                        }
                        'C' | 'S' => {
                            let is_single = chars[j] == 'C';
                            let ch = if j + 1 < chars.len() {
                                j += 1;
                                chars[j]
                            } else {
                                '\t'
                            };
                            out_sep = if is_single {
                                OutSep::Single(ch)
                            } else {
                                OutSep::Gutter(ch)
                            };
                        }
                        'w' | 'g' | 'G' | 'k' | 'K' => {
                            let opt = chars[j];
                            let mut num = String::new();
                            while j + 1 < chars.len() && chars[j + 1].is_ascii_digit() {
                                j += 1;
                                num.push(chars[j]);
                            }
                            if num.is_empty() {
                                if i + 1 < args.len() {
                                    i += 1;
                                    num = args[i].to_string_lossy().into_owned();
                                } else {
                                    eprintln!("rs: option requires an argument -- {opt}");
                                    return usage();
                                }
                            }
                            let Ok(n) = num.parse::<usize>() else {
                                eprintln!("rs: invalid number: {num}");
                                return usage();
                            };
                            match opt {
                                'w' => width = n.max(1),
                                'g' => gutter = n,
                                'G' => gutter_pct = n,
                                'k' => skip_lines = n,
                                'K' => print_skip = n,
                                _ => unreachable!(),
                            }
                        }
                        other => {
                            eprintln!("rs: illegal option -- {other}");
                            return usage();
                        }
                    }
                    j += 1;
                }
                i += 1;
                continue;
            }
            parsing = false;
        }
        operands.push(args[i].to_string_lossy().into_owned());
        i += 1;
    }

    let req_rows: usize = operands
        .first()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let req_cols: usize = operands
        .get(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);

    let _ = enter_sandbox();

    let mut input = String::new();
    if let Err(e) = io::stdin().read_to_string(&mut input) {
        eprintln!("rs: stdin: {e}");
        return ExitCode::FAILURE;
    }

    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());

    let raw_lines: Vec<&str> = input.lines().collect();

    // Handle -K (skip and print initial lines) and -k (skip without printing)
    let mut start_line = 0usize;
    if print_skip > 0 {
        let take = print_skip.min(raw_lines.len());
        for l in &raw_lines[..take] {
            let _ = writeln!(out, "{l}");
        }
        if raw_lines.is_empty() {
            let _ = writeln!(out);
            let _ = out.flush();
            return ExitCode::SUCCESS;
        }
        start_line = take;
    }
    if skip_lines > 0 {
        start_line = (start_line + skip_lines).min(raw_lines.len());
    }

    let lines = &raw_lines[start_line..];

    if shape_only {
        if lines.is_empty() {
            if shape_lines {
                let _ = writeln!(out, " 0 line 1");
            }
            let _ = writeln!(out, "1 0");
            let _ = out.flush();
            return ExitCode::SUCCESS;
        }
        let max_len = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0);
        if shape_lines {
            for (idx, l) in lines.iter().enumerate() {
                let _ = writeln!(out, "{:2} line {}", l.chars().count(), idx + 1);
            }
        }
        let _ = writeln!(out, "{} {}", lines.len(), max_len);
        let _ = out.flush();
        return ExitCode::SUCCESS;
    }

    if lines.is_empty() {
        if line_is_elem {
            let _ = writeln!(out);
        }
        let _ = out.flush();
        return ExitCode::SUCCESS;
    }

    // No arguments and no flags: single-space join all tokens on one line (wrapping at width)
    if !any_flag && operands.is_empty() {
        let tokens: Vec<&str> = lines.iter().flat_map(|l| l.split_whitespace()).collect();
        let _ = writeln!(out, "{}", tokens.join(" "));
        let _ = out.flush();
        return ExitCode::SUCCESS;
    }

    let mut row_parts: Vec<Vec<String>> = Vec::with_capacity(lines.len());
    for l in lines {
        let parts: Vec<String> = if line_is_elem {
            vec![(*l).to_string()]
        } else {
            match in_sep {
                InSep::Single(ch) => l.split(ch).map(String::from).collect(),
                InSep::Multiple(ch) => l
                    .split(ch)
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .collect(),
                InSep::Whitespace => l.split_whitespace().map(String::from).collect(),
            }
        };
        row_parts.push(parts);
    }

    let orig_cols = row_parts.iter().map(|r| r.len()).max().unwrap_or(0);
    let pad_cols = if req_cols > 0 { req_cols } else { orig_cols };

    let mut elems: Vec<String> = Vec::new();
    for mut parts in row_parts {
        if pad_nulls && parts.len() < pad_cols {
            parts.resize(pad_cols, String::new());
        }
        elems.extend(parts);
    }

    if elems.is_empty() {
        let _ = out.flush();
        return ExitCode::SUCCESS;
    }

    let n = elems.len();
    let max_elem_w = elems.iter().map(|s| s.chars().count()).max().unwrap_or(1);
    let eff_gutter = gutter + (max_elem_w * gutter_pct) / 100;

    let (rows, cols) = if pure_transpose && req_rows == 0 && req_cols == 0 {
        let c = lines.len().max(1);
        let r = orig_cols.max(1);
        (r, c)
    } else if req_rows > 0 && req_cols > 0 {
        (req_rows, req_cols)
    } else if req_rows > 0 {
        (req_rows, n.div_ceil(req_rows))
    } else if req_cols > 0 {
        (n.div_ceil(req_cols), req_cols)
    } else {
        let c = (width / (max_elem_w + eff_gutter).max(1)).max(1);
        (n.div_ceil(c), c)
    };

    let total_cells = rows * cols;
    if recycle && elems.len() < total_cells {
        let orig_len = elems.len();
        for idx in orig_len..total_cells {
            let val = elems[idx % orig_len].clone();
            elems.push(val);
        }
    }

    // Build grid[r][c]
    let mut grid = vec![vec![String::new(); cols]; rows];
    for (idx, val) in elems.into_iter().enumerate() {
        let (r, c) = if transpose {
            (idx % rows, idx / rows)
        } else {
            (idx / cols, idx % cols)
        };
        if r < rows && c < cols {
            grid[r][c] = val;
        }
    }

    // Column widths
    let mut col_w = vec![max_elem_w; cols];
    if squeeze_cols {
        for c in 0..cols {
            col_w[c] = (0..rows)
                .map(|r| grid[r][c].chars().count())
                .max()
                .unwrap_or(0);
        }
    }

    let gutter_str = match out_sep {
        OutSep::Spaces => " ".repeat(eff_gutter),
        OutSep::Gutter(ch) => ch.to_string().repeat(eff_gutter),
        OutSep::Single(ch) => ch.to_string(),
    };

    for row in &grid {
        let mut line = String::new();
        match out_sep {
            OutSep::Single(_) => {
                for cell in row {
                    line.push_str(cell);
                    line.push_str(&gutter_str);
                }
            }
            OutSep::Spaces | OutSep::Gutter(_) => {
                for (c, cell) in row.iter().enumerate() {
                    if c > 0 {
                        line.push_str(&gutter_str);
                    }
                    let is_last = c + 1 == cols;
                    if is_last && !right_align && !keep_excess {
                        line.push_str(cell);
                    } else {
                        let w = col_w[c];
                        let clen = cell.chars().count();
                        let pad = w.saturating_sub(clen);
                        if right_align {
                            line.push_str(&" ".repeat(pad));
                            line.push_str(cell);
                        } else {
                            line.push_str(cell);
                            line.push_str(&" ".repeat(pad));
                        }
                        if is_last && keep_excess {
                            line.push_str(&gutter_str);
                        }
                    }
                }
            }
        }
        let _ = writeln!(out, "{line}");
    }
    let _ = out.flush();
    ExitCode::SUCCESS
}
