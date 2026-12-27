use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::path::Path;
use std::process::ExitCode;

use robust_core::CmdResult;

struct Options {
    termwidth: usize,
    tflag: bool,
    xflag: bool,
    sep: String,
    max_cols: Option<usize>,
    files: Vec<OsString>,
}

fn usage() -> ExitCode {
    eprintln!("usage: column [-tx] [-c columns] [-s sep] [file ...]");
    ExitCode::FAILURE
}

fn detect_termwidth() -> usize {
    robust_core::term::stdout_cols(true, 80)
}

fn parse_args(args: &[OsString]) -> Result<Options, ExitCode> {
    let mut termwidth = detect_termwidth();
    let mut tflag = false;
    let mut xflag = false;
    let mut sep = "\t ".to_string();
    let mut max_cols: Option<usize> = None;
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
        let chars: Vec<char> = s[1..].chars().collect();
        let mut idx = 0;
        while idx < chars.len() {
            match chars[idx] {
                't' => tflag = true,
                'x' => xflag = true,
                'c' | 'l' | 's' => {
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
                        'c' => {
                            termwidth = val.parse().map_err(|_| usage())?;
                        }
                        'l' => {
                            let n: usize = val.parse().map_err(|_| usage())?;
                            if n == 0 {
                                return Err(usage());
                            }
                            max_cols = Some(n);
                        }
                        's' => sep = val,
                        _ => unreachable!(),
                    }
                    break;
                }
                other => {
                    eprintln!("column: illegal option -- {other}");
                    return Err(usage())
                }
            }
            idx += 1;
        }
        i += 1;
    }

    Ok(Options {
        termwidth,
        tflag,
        xflag,
        sep,
        max_cols,
        files: args[i..].to_vec(),
    })
}

fn read_lines<R: Read>(reader: R, lines: &mut Vec<String>) -> io::Result<()> {
    let mut br = BufReader::new(reader);
    let mut line = String::new();
    loop {
        line.clear();
        if br.read_line(&mut line)? == 0 {
            break;
        }
        let trimmed = line.trim_end_matches(['\n', '\r']);
        if !trimmed.is_empty() {
            lines.push(trimmed.to_string());
        }
    }
    Ok(())
}

fn print_table<W: Write>(
    out: &mut W,
    lines: &[String],
    sep: &str,
    max_cols: Option<usize>,
) -> io::Result<()> {
    let sep_chars: Vec<char> = sep.chars().collect();
    let mut rows: Vec<Vec<String>> = Vec::with_capacity(lines.len());
    let mut widths: Vec<usize> = Vec::new();

    for line in lines {
        let mut cols: Vec<String> = Vec::new();
        if let Some(limit) = max_cols {
            let mut rest = line.trim_start_matches(|c| sep_chars.contains(&c));
            while !rest.is_empty() {
                if cols.len() + 1 >= limit {
                    cols.push(rest.to_string());
                    break;
                }
                if let Some(pos) = rest.find(|c| sep_chars.contains(&c)) {
                    cols.push(rest[..pos].to_string());
                    rest = rest[pos..].trim_start_matches(|c| sep_chars.contains(&c));
                } else {
                    cols.push(rest.to_string());
                    break;
                }
            }
        } else {
            cols = line
                .split(|c| sep_chars.contains(&c))
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect();
        }
        if cols.is_empty() {
            continue;
        }
        for (i, col) in cols.iter().enumerate() {
            let w = col.chars().count();
            if i >= widths.len() {
                widths.push(w);
            } else if w > widths[i] {
                widths[i] = w;
            }
        }
        rows.push(cols);
    }

    for row in rows {
        for (i, col) in row.iter().enumerate() {
            out.write_all(col.as_bytes())?;
            if i + 1 < row.len() {
                let pad = widths[i].saturating_sub(col.chars().count()) + 2;
                for _ in 0..pad {
                    out.write_all(b" ")?;
                }
            }
        }
        out.write_all(b"\n")?;
    }
    out.flush()
}

fn print_columns<W: Write>(
    out: &mut W,
    lines: &[String],
    termwidth: usize,
    row_first: bool,
) -> io::Result<()> {
    if lines.is_empty() {
        return Ok(());
    }
    let maxlen = lines.iter().map(|s| s.chars().count()).max().unwrap_or(0);
    let col_width = ((maxlen / 8) + 1) * 8;
    let numcols = (termwidth / col_width).max(1);
    let numrows = lines.len().div_ceil(numcols);

    if row_first {
        for (idx, item) in lines.iter().enumerate() {
            let is_last_in_row = (idx + 1) % numcols == 0 || idx + 1 == lines.len();
            out.write_all(item.as_bytes())?;
            if is_last_in_row {
                out.write_all(b"\n")?;
            } else {
                let len = item.chars().count();
                let tabs = (col_width - len).div_ceil(8);
                for _ in 0..tabs {
                    out.write_all(b"\t")?;
                }
            }
        }
    } else {
        for row in 0..numrows {
            for col in 0..numcols {
                let idx = col * numrows + row;
                if idx >= lines.len() {
                    break;
                }
                let item = &lines[idx];
                out.write_all(item.as_bytes())?;
                let next_idx = (col + 1) * numrows + row;
                if col + 1 < numcols && next_idx < lines.len() {
                    let len = item.chars().count();
                    let tabs = (col_width - len).div_ceil(8);
                    for _ in 0..tabs {
                        out.write_all(b"\t")?;
                    }
                }
            }
            out.write_all(b"\n")?;
        }
    }
    out.flush()
}

pub fn run(args: &[OsString]) -> CmdResult {
    let opts = match parse_args(args) {
        Ok(o) => o,
        Err(code) => return code,
    };

    let mut lines = Vec::new();
    let mut exit_code = ExitCode::SUCCESS;

    if opts.files.is_empty() {
        let stdin = io::stdin();
        if let Err(e) = read_lines(stdin.lock(), &mut lines) {
            eprintln!("column: stdin: {e}");
            return ExitCode::FAILURE;
        }
    } else {
        for arg in &opts.files {
            match File::open(Path::new(arg)) {
                Ok(f) => {
                    if let Err(e) = read_lines(f, &mut lines) {
                        eprintln!("column: {}: {e}", arg.to_string_lossy());
                        exit_code = ExitCode::FAILURE;
                    }
                }
                Err(e) => {
                    eprintln!("column: {}: {e}", arg.to_string_lossy());
                    exit_code = ExitCode::FAILURE;
                }
            }
        }
    }

    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());
    let res = if opts.tflag {
        print_table(&mut out, &lines, &opts.sep, opts.max_cols)
    } else {
        print_columns(&mut out, &lines, opts.termwidth, opts.xflag)
    };
    if let Err(e) = res {
        eprintln!("column: stdout: {e}");
        return ExitCode::FAILURE;
    }

    exit_code
}
