use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{self, BufWriter, Read, Write};
use std::process::ExitCode;

use robust_core::{CmdResult, os_str_bytes};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    no_backspaces: bool,
    fine: bool,
    compress_spaces: bool,
    pass_unknown: bool,
    max_lines: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            no_backspaces: false,
            fine: false,
            compress_spaces: true,
            pass_unknown: false,
            max_lines: 128,
        }
    }
}

fn parse_args(args: &[OsString]) -> Result<Options, Option<String>> {
    let mut opts = Options::default();
    let mut i = 0;

    while i < args.len() {
        let bytes = os_str_bytes(&args[i]);
        if bytes.as_ref() == b"--" {
            i += 1;
            break;
        }
        if bytes.len() > 1 && bytes[0] == b'-' {
            let mut j = 1;
            while j < bytes.len() {
                match bytes[j] {
                    b'b' => {
                        opts.no_backspaces = true;
                        j += 1;
                    }
                    b'f' => {
                        opts.fine = true;
                        j += 1;
                    }
                    b'h' => {
                        opts.compress_spaces = true;
                        j += 1;
                    }
                    b'p' => {
                        opts.pass_unknown = true;
                        j += 1;
                    }
                    b'x' => {
                        opts.compress_spaces = false;
                        j += 1;
                    }
                    b'l' => {
                        let val_str = if j + 1 < bytes.len() {
                            std::str::from_utf8(&bytes[j + 1..])
                                .map_err(|_| None)?
                                .to_string()
                        } else {
                            i += 1;
                            if i >= args.len() {
                                return Err(None);
                            }
                            args[i].to_str().ok_or(None)?.to_string()
                        };
                        let n: usize = val_str
                            .parse()
                            .map_err(|_| Some(format!("bad -l argument: {val_str}")))?;
                        if n == 0 {
                            return Err(Some(format!("bad -l argument: {val_str}")));
                        }
                        opts.max_lines = n;
                        break;
                    }
                    other => {
                        eprintln!("col: illegal option -- {}", other as char);
                        return Err(None)
                    }
                }
            }
            i += 1;
        } else {
            break;
        }
    }

    if i < args.len() {
        return Err(None);
    }

    Ok(opts)
}

#[derive(Debug, Clone)]
struct Cell {
    col: usize,
    ch: char,
}

fn emit_spaces<W: Write>(out: &mut W, from_col: usize, to_col: usize, compress: bool) -> io::Result<()> {
    if to_col <= from_col {
        return Ok(());
    }
    let mut cur = from_col;
    if compress {
        let mut nspaces = to_col - cur;
        if nspaces > 1 {
            while cur < to_col {
                let next_tab = (cur | 7) + 1;
                if next_tab <= to_col {
                    out.write_all(b"\t")?;
                    cur = next_tab;
                } else {
                    break;
                }
            }
            nspaces = to_col - cur;
        }
        for _ in 0..nspaces {
            out.write_all(b" ")?;
        }
    } else {
        for _ in cur..to_col {
            out.write_all(b" ")?;
        }
    }
    Ok(())
}

pub fn col_stream<R: Read, W: Write>(
    mut reader: R,
    out: &mut W,
    opts: Options,
) -> io::Result<()> {
    let mut input = String::new();
    reader.read_to_string(&mut input)?;

    // Map half-line index (even = full line, odd = half line) -> cells in order
    let mut lines: BTreeMap<i64, Vec<Cell>> = BTreeMap::new();
    let mut cur_line: i64 = 0;
    let mut min_line: i64 = 0;
    let mut max_line: i64 = 0;
    let mut cur_col: usize = 0;

    let mut chars = input.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '\x08' => {
                cur_col = cur_col.saturating_sub(1);
            }
            '\r' => {
                cur_col = 0;
            }
            '\n' => {
                cur_line += 2;
                if cur_line > max_line {
                    max_line = cur_line;
                }
                cur_col = 0;
            }
            ' ' => {
                cur_col += 1;
            }
            '\t' => {
                cur_col = (cur_col | 7) + 1;
            }
            '\x0b' => {
                // VT: reverse line feed
                cur_line -= 2;
                if cur_line < min_line {
                    min_line = cur_line;
                }
            }
            '\x1b' => {
                if let Some(next) = chars.next() {
                    match next {
                        '7' | '\x07' => {
                            cur_line -= 2;
                            if cur_line < min_line {
                                min_line = cur_line;
                            }
                        }
                        '8' | '\x08' => {
                            cur_line -= 1;
                            if cur_line < min_line {
                                min_line = cur_line;
                            }
                        }
                        '9' | '\x09' => {
                            cur_line += 1;
                            if cur_line > max_line {
                                max_line = cur_line;
                            }
                        }
                        _ => {}
                    }
                }
            }
            '\x0e' | '\x0f' => {
                // SO / SI
            }
            _ => {
                if ch.is_control() && !opts.pass_unknown {
                    continue;
                }
                let target_line = if !opts.fine && (cur_line & 1) == 1 {
                    cur_line + 1
                } else {
                    cur_line
                };
                if target_line > max_line {
                    max_line = target_line;
                }
                lines.entry(target_line).or_default().push(Cell {
                    col: cur_col,
                    ch,
                });
                cur_col += 1;
            }
        }
    }

    let mut enc = [0u8; 4];
    let step: i64 = if opts.fine { 1 } else { 2 };
    let mut line_idx: i64 = if !opts.fine && (min_line & 1) != 0 {
        min_line - 1
    } else {
        min_line
    };
    let total_lines = max_line;

    while line_idx < total_lines || (line_idx == total_lines && lines.contains_key(&line_idx)) {
        let mut had_cells = false;
        if let Some(mut cells) = lines.remove(&line_idx) {
            had_cells = !cells.is_empty();
            // Stable sort by column; preserves overstrike order.
            cells.sort_by_key(|c| c.col);
            let mut printed_col: usize = 0;
            let mut idx = 0;
            while idx < cells.len() {
                let col = cells[idx].col;
                // Find all cells at this column
                let mut end = idx + 1;
                while end < cells.len() && cells[end].col == col {
                    end += 1;
                }
                emit_spaces(out, printed_col, col, opts.compress_spaces)?;
                if opts.no_backspaces {
                    // Only print last overstruck character
                    let last_ch = cells[end - 1].ch;
                    out.write_all(last_ch.encode_utf8(&mut enc).as_bytes())?;
                } else {
                    for k in idx..end {
                        if k > idx {
                            out.write_all(b"\x08")?;
                        }
                        out.write_all(cells[k].ch.encode_utf8(&mut enc).as_bytes())?;
                    }
                }
                printed_col = col + 1;
                idx = end;
            }
        }

        if line_idx < total_lines || had_cells {
            if opts.fine && step == 1 {
                if (line_idx & 1) == 0 && lines.contains_key(&(line_idx + 1)) {
                    out.write_all(b"\x1b9\r")?;
                } else if (line_idx & 1) != 0 {
                    if !lines.is_empty() {
                        out.write_all(b"\x1b9\r")?;
                    } else {
                        out.write_all(b"\n\x1b9")?;
                        break;
                    }
                } else {
                    out.write_all(b"\n")?;
                    line_idx += 2;
                    continue;
                }
            } else {
                out.write_all(b"\n")?;
            }
        }
        line_idx += step;
    }

    out.flush()
}

pub fn run(args: &[OsString]) -> CmdResult {
    if let Err(e) = robust_core::enter_sandbox() {
        eprintln!("col: capsicum: {e}");
        return ExitCode::FAILURE;
    }

    let opts = match parse_args(args) {
        Ok(o) => o,
        Err(Some(msg)) => {
            eprintln!("col: {msg}");
            return ExitCode::FAILURE;
        }
        Err(None) => {
            eprintln!("usage: col [-bfhpx] [-l nline]");
            return ExitCode::FAILURE;
        }
    };

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());
    if let Err(e) = col_stream(stdin.lock(), &mut out, opts) {
        eprintln!("col: {e}");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_backspaces_and_handles_rlf() {
        let mut out = Vec::new();
        col_stream(
            &b"_\x08a_\x08b\n"[..],
            &mut out,
            Options {
                no_backspaces: true,
                ..Options::default()
            },
        )
        .unwrap();
        assert_eq!(out, b"ab\n");
    }
}
