use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::process::ExitCode;

use robust_core::enter_sandbox;

fn usage() -> ExitCode {
    eprintln!("usage: rs [-[csCS][x][kKgGw][N]tTeEnyjhHmz] [rows [cols]]");
    ExitCode::FAILURE
}

pub fn run(args: &[OsString]) -> ExitCode {
    let mut transpose = false;     // -t
    let mut pure_transpose = false; // -T
    let mut right_align = false;   // -j
    let mut squeeze_cols = false;  // -z
    let mut width = 80usize;       // -w
    let mut gutter = 2usize;       // -g
    let mut in_sep: Option<char> = None;  // -c / -s
    let mut out_sep: Option<String> = None; // -C / -S
    let mut skip_lines = 0usize;   // -k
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
                        'n' | 'm' | 'e' | 'E' | 'y' | 'h' | 'H' => {}
                        'c' | 's' => {
                            if j + 1 < chars.len() {
                                in_sep = Some(chars[j + 1]);
                                j += 1;
                            } else {
                                in_sep = Some('\t');
                            }
                        }
                        'C' | 'S' => {
                            if j + 1 < chars.len() {
                                out_sep = Some(chars[j + 1].to_string());
                                j += 1;
                            } else {
                                out_sep = Some("\t".to_string());
                            }
                        }
                        'w' | 'g' | 'k' => {
                            let opt = chars[j];
                            let mut num = String::new();
                            while j + 1 < chars.len() && chars[j + 1].is_ascii_digit() {
                                j += 1;
                                num.push(chars[j]);
                            }
                            if num.is_empty() && i + 1 < args.len() {
                                i += 1;
                                num = args[i].to_string_lossy().into_owned();
                            }
                            let Ok(n) = num.parse::<usize>() else {
                                return usage();
                            };
                            match opt {
                                'w' => width = n.max(1),
                                'g' => gutter = n,
                                'k' => skip_lines = n,
                                other => {
                                    eprintln!("rs: illegal option -- {other}");
                                    unreachable!()
                                }
                            }
                        }
                        other => {
                            eprintln!("rs: illegal option -- {other}");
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

    let lines: Vec<&str> = input.lines().skip(skip_lines).collect();
    if lines.is_empty() {
        return ExitCode::SUCCESS;
    }

    let mut elems: Vec<String> = Vec::new();
    let mut orig_cols = 0usize;
    for l in &lines {
        let parts: Vec<String> = match in_sep {
            Some(ch) => l.split(ch).map(String::from).collect(),
            None => l.split_whitespace().map(String::from).collect(),
        };
        if orig_cols == 0 {
            orig_cols = parts.len();
        }
        elems.extend(parts);
    }

    if elems.is_empty() {
        return ExitCode::SUCCESS;
    }

    let n = elems.len();
    let max_elem_w = elems.iter().map(|s| s.chars().count()).max().unwrap_or(1);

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
        let c = (width / (max_elem_w + gutter)).max(1);
        (n.div_ceil(c), c)
    };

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

    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());
    let sep = out_sep.unwrap_or_else(|| " ".repeat(gutter));

    for row in &grid {
        let mut line = String::new();
        for (c, cell) in row.iter().enumerate() {
            if c > 0 {
                line.push_str(&sep);
            }
            if c + 1 == cols && !right_align {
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
            }
        }
        let _ = writeln!(out, "{}", line.trim_end());
    }
    let _ = out.flush();
    ExitCode::SUCCESS
}
