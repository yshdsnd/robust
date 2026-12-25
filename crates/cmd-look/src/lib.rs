use std::cmp::Ordering;
use std::ffi::OsString;
use std::fs;
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::process::ExitCode;

use robust_core::{CmdResult, os_str_bytes};

const DEFAULT_DICT: &str = "/usr/share/dict/words";

struct Options {
    dflag: bool,
    fflag: bool,
    termchar: Option<char>,
    search: String,
    files: Vec<OsString>,
}

fn parse_args(args: &[OsString]) -> Result<Options, Option<&'static str>> {
    let mut dflag = false;
    let mut fflag = false;
    let mut termchar: Option<char> = None;
    let mut i = 0;

    while i < args.len() {
        let bytes = os_str_bytes(&args[i]);
        if bytes.as_ref() == b"--" {
            i += 1;
            break;
        }
        if bytes.starts_with(b"--") {
            let s = args[i].to_str().ok_or(None)?;
            if s == "--alternative" {
                // compatibility no-op
            } else if s == "--alphanum" {
                dflag = true;
            } else if s == "--ignore-case" {
                fflag = true;
            } else if let Some(val) = s.strip_prefix("--terminate=") {
                let mut chars = val.chars();
                let ch = chars.next().ok_or(Some("invalid termination character"))?;
                if chars.next().is_some() {
                    return Err(Some("invalid termination character"));
                }
                termchar = Some(ch);
            } else if s == "--terminate" {
                i += 1;
                if i >= args.len() {
                    return Err(None);
                }
                let val = args[i].to_str().ok_or(Some("invalid termination character"))?;
                let mut chars = val.chars();
                let ch = chars.next().ok_or(Some("invalid termination character"))?;
                if chars.next().is_some() {
                    return Err(Some("invalid termination character"));
                }
                termchar = Some(ch);
            } else {
                return Err(None);
            }
            i += 1;
            continue;
        }

        if bytes.len() > 1 && bytes[0] == b'-' {
            let mut j = 1;
            while j < bytes.len() {
                match bytes[j] {
                    b'a' => j += 1,
                    b'd' => {
                        dflag = true;
                        j += 1;
                    }
                    b'f' => {
                        fflag = true;
                        j += 1;
                    }
                    b't' => {
                        let val = if j + 1 < bytes.len() {
                            std::str::from_utf8(&bytes[j + 1..])
                                .map_err(|_| Some("invalid termination character"))?
                        } else {
                            i += 1;
                            if i >= args.len() {
                                return Err(None);
                            }
                            args[i]
                                .to_str()
                                .ok_or(Some("invalid termination character"))?
                        };
                        let mut chars = val.chars();
                        let ch = chars.next().ok_or(Some("invalid termination character"))?;
                        if chars.next().is_some() {
                            return Err(Some("invalid termination character"));
                        }
                        termchar = Some(ch);
                        break;
                    }
                    other => {
                        eprintln!("look: illegal option -- {}", other as char);
                        return Err(None)
                    }
                }
            }
            i += 1;
        } else {
            break;
        }
    }

    let rest = &args[i..];
    if rest.is_empty() {
        return Err(None);
    }

    let search = rest[0].to_string_lossy().into_owned();
    let files = if rest.len() == 1 {
        dflag = true;
        fflag = true;
        vec![OsString::from(DEFAULT_DICT)]
    } else {
        rest[1..].to_vec()
    };

    Ok(Options {
        dflag,
        fflag,
        termchar,
        search,
        files,
    })
}

fn prep_key(s: &str, dflag: bool, fflag: bool, termchar: Option<char>) -> Vec<char> {
    let mut key = Vec::new();
    for ch in s.chars() {
        let c = if fflag {
            ch.to_lowercase().next().unwrap_or(ch)
        } else {
            ch
        };
        if !dflag || c.is_alphanumeric() {
            key.push(c);
        }
    }
    if let Some(tc) = termchar {
        if let Some(pos) = key.iter().position(|&c| c == tc) {
            key.truncate(pos + 1);
        }
    }
    key
}

fn compare_key_line(key: &[char], line: &[u8], dflag: bool, fflag: bool) -> Ordering {
    let s = String::from_utf8_lossy(line);
    let mut line_chars = s.chars().filter_map(|ch| {
        let c = if fflag {
            ch.to_lowercase().next().unwrap_or(ch)
        } else {
            ch
        };
        if dflag && !c.is_alphanumeric() {
            None
        } else {
            Some(c)
        }
    });

    for &kch in key {
        match line_chars.next() {
            None => return Ordering::Greater,
            Some(lch) => {
                if kch != lch {
                    return kch.cmp(&lch);
                }
            }
        }
    }
    Ordering::Equal
}

pub fn look_bytes<W: Write>(
    data: &[u8],
    key: &[char],
    dflag: bool,
    fflag: bool,
    out: &mut W,
) -> io::Result<bool> {
    if data.is_empty() {
        return Ok(false);
    }

    // Binary search for a line at or before the first matching line.
    let mut front: usize = 0;
    let mut back: usize = data.len();

    let skip_past_nl = |mut p: usize, limit: usize| -> usize {
        while p < limit && data[p] != b'\n' {
            p += 1;
        }
        if p < limit {
            p + 1
        } else {
            limit
        }
    };

    let mut p = skip_past_nl(front + (back - front) / 2, back);
    while p < back && back > front {
        let line_end = data[p..back]
            .iter()
            .position(|&b| b == b'\n')
            .map(|rel| p + rel)
            .unwrap_or(back);
        if compare_key_line(key, &data[p..line_end], dflag, fflag) == Ordering::Greater {
            front = p;
        } else {
            back = p;
        }
        p = skip_past_nl(front + (back - front) / 2, back);
    }

    // Linear scan from front to find first EQUAL line.
    let mut pos = front;
    let mut matched = false;
    while pos < data.len() {
        let line_end = data[pos..]
            .iter()
            .position(|&b| b == b'\n')
            .map(|rel| pos + rel)
            .unwrap_or(data.len());
        match compare_key_line(key, &data[pos..line_end], dflag, fflag) {
            Ordering::Equal => {
                matched = true;
                out.write_all(&data[pos..line_end])?;
                out.write_all(b"\n")?;
            }
            Ordering::Less => break,
            Ordering::Greater => {
                if matched {
                    break;
                }
            }
        }
        pos = if line_end < data.len() {
            line_end + 1
        } else {
            data.len()
        };
    }

    out.flush()?;
    Ok(matched)
}

pub fn run(args: &[OsString]) -> CmdResult {
    let opts = match parse_args(args) {
        Ok(o) => o,
        Err(Some(msg)) => {
            eprintln!("look: {msg}");
            return ExitCode::from(2);
        }
        Err(None) => {
            eprintln!("usage: look [-df] [-t char] string [file ...]");
            return ExitCode::from(2);
        }
    };

    let key = prep_key(&opts.search, opts.dflag, opts.fflag, opts.termchar);
    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());
    let mut any_match = false;

    for file_arg in &opts.files {
        let path = Path::new(file_arg);
        let data = match fs::read(path) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("look: {}: {e}", path.display());
                return ExitCode::from(2);
            }
        };
        match look_bytes(&data, &key, opts.dflag, opts.fflag, &mut out) {
            Ok(found) => any_match |= found,
            Err(e) => {
                eprintln!("look: stdout: {e}");
                return ExitCode::from(2);
            }
        }
    }

    if any_match {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binary_search_prefix_match() {
        let data = b"apple\napricot\nbanana\nberry\ncherry\n";
        let mut out = Vec::new();
        let key = prep_key("ap", false, false, None);
        assert!(look_bytes(data, &key, false, false, &mut out).unwrap());
        assert_eq!(out, b"apple\napricot\n");
    }
}
