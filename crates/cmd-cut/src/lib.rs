use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::path::Path;
use std::process::ExitCode;

use robust_core::{CmdResult, os_str_bytes};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CutMode {
    Bytes,
    Chars,
    Fields,
}

#[derive(Debug, Clone)]
pub struct Positions {
    selected: Vec<bool>, // 1-indexed (index 0 unused)
    autostop: bool,
}

impl Positions {
    pub fn parse(spec: &str) -> Result<Self, &'static str> {
        let mut ranges: Vec<(usize, Option<usize>)> = Vec::new();
        let mut max_pos: usize = 0;
        let mut autostop = false;

        for part in spec.split([',', ' ', '\t']) {
            if part.is_empty() {
                return Err("[-bcf] list: illegal list value");
            }
            if let Some(rest) = part.strip_prefix('-') {
                let stop: usize = rest
                    .parse()
                    .map_err(|_| "[-bcf] list: illegal list value")?;
                if stop == 0 {
                    return Err("[-bcf] list: values may not include zero");
                }
                max_pos = max_pos.max(stop);
                ranges.push((1, Some(stop)));
            } else if let Some((a, b)) = part.split_once('-') {
                let start: usize = a.parse().map_err(|_| "[-bcf] list: illegal list value")?;
                if start == 0 {
                    return Err("[-bcf] list: values may not include zero");
                }
                if b.is_empty() {
                    autostop = true;
                    max_pos = max_pos.max(start);
                    ranges.push((start, None));
                } else {
                    let stop: usize = b.parse().map_err(|_| "[-bcf] list: illegal list value")?;
                    if stop == 0 {
                        return Err("[-bcf] list: values may not include zero");
                    }
                    max_pos = max_pos.max(start).max(stop);
                    ranges.push((start, Some(stop)));
                }
            } else {
                let val: usize = part
                    .parse()
                    .map_err(|_| "[-bcf] list: illegal list value")?;
                if val == 0 {
                    return Err("[-bcf] list: values may not include zero");
                }
                max_pos = max_pos.max(val);
                ranges.push((val, Some(val)));
            }
        }

        let mut selected = vec![false; max_pos + 1];
        for (start, stop) in ranges {
            let end = stop.unwrap_or(max_pos);
            for idx in start..=end.min(max_pos) {
                selected[idx] = true;
            }
        }

        Ok(Self { selected, autostop })
    }

    #[inline]
    pub fn contains(&self, pos: usize) -> bool {
        if pos == 0 {
            return false;
        }
        if pos < self.selected.len() {
            self.selected[pos]
        } else {
            self.autostop
        }
    }
}

struct Options {
    mode: CutMode,
    positions: Positions,
    delim: char,
    output_delim: Option<String>,
    complement: bool,
    help: bool,
    sflag: bool,
    nflag: bool,
    wflag: bool,
    files: Vec<OsString>,
}

fn print_help() {
    println!("usage: cut -b list [-n] [file ...]");
    println!("       cut -c list [file ...]");
    println!("       cut -f list [-s] [-w | -d delim] [file ...]");
    println!();
    println!("ROBUST extensions:");
    println!("  --complement                Invert the set of selected bytes, characters, or fields");
    println!("  --output-delimiter=STRING   Use STRING as the output field delimiter");
    println!("  --help                      Display this help message");
}

fn parse_args(args: &[OsString]) -> Result<Options, Option<&'static str>> {
    let mut bflag = false;
    let mut cflag = false;
    let mut fflag = false;
    let mut dflag = false;
    let mut sflag = false;
    let mut nflag = false;
    let mut wflag = false;
    let mut complement = false;
    let mut output_delim: Option<String> = None;
    let mut delim = '\t';
    let mut list_spec: Option<String> = None;
    let mut i = 0;

    while i < args.len() {
        let bytes = os_str_bytes(&args[i]);
        if bytes.as_ref() == b"--" {
            i += 1;
            break;
        }
        if bytes.starts_with(b"--") {
            let s = args[i].to_str().ok_or(None)?;
            if s == "--help" {
                return Ok(Options {
                    mode: CutMode::Fields,
                    positions: Positions {
                        selected: Vec::new(),
                        autostop: false,
                    },
                    delim: '\t',
                    output_delim: None,
                    complement: false,
                    help: true,
                    sflag: false,
                    nflag: false,
                    wflag: false,
                    files: Vec::new(),
                });
            } else if s == "--complement" {
                complement = true;
            } else if let Some(val) = s.strip_prefix("--output-delimiter=") {
                output_delim = Some(val.to_string());
            } else if s == "--output-delimiter" {
                i += 1;
                if i >= args.len() {
                    return Err(None);
                }
                output_delim = Some(args[i].to_string_lossy().into_owned());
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
                    b's' => {
                        sflag = true;
                        j += 1;
                    }
                    b'n' => {
                        nflag = true;
                        j += 1;
                    }
                    b'w' => {
                        wflag = true;
                        j += 1;
                    }
                    b'b' | b'c' | b'f' | b'd' => {
                        let flag = bytes[j];
                        let val_str = if j + 1 < bytes.len() {
                            std::str::from_utf8(&bytes[j + 1..])
                                .map_err(|_| Some("bad delimiter"))?
                                .to_string()
                        } else {
                            i += 1;
                            if i >= args.len() {
                                return Err(None);
                            }
                            args[i]
                                .to_str()
                                .ok_or(Some("bad delimiter"))?
                                .to_string()
                        };
                        match flag {
                            b'b' => {
                                bflag = true;
                                list_spec = Some(val_str);
                            }
                            b'c' => {
                                cflag = true;
                                list_spec = Some(val_str);
                            }
                            b'f' => {
                                fflag = true;
                                list_spec = Some(val_str);
                            }
                            b'd' => {
                                let mut chars = val_str.chars();
                                let ch = chars.next().ok_or(Some("bad delimiter"))?;
                                if chars.next().is_some() {
                                    return Err(Some("bad delimiter"));
                                }
                                delim = ch;
                                dflag = true;
                            }
                            _ => unreachable!(),
                        }
                        break;
                    }
                    other => {
                        eprintln!("cut: illegal option -- {}", other as char);
                        return Err(None)
                    }
                }
            }
            i += 1;
        } else {
            break;
        }
    }

    let mode = if fflag {
        if bflag || cflag || nflag || (wflag && dflag) {
            return Err(None);
        }
        CutMode::Fields
    } else if !(bflag || cflag) || dflag || sflag || wflag {
        return Err(None);
    } else if !bflag && nflag {
        return Err(None);
    } else if cflag {
        CutMode::Chars
    } else {
        CutMode::Bytes
    };

    let spec = list_spec.ok_or(None)?;
    let positions = Positions::parse(&spec).map_err(Some)?;

    Ok(Options {
        mode,
        positions,
        delim,
        output_delim,
        complement,
        help: false,
        sflag,
        nflag,
        wflag,
        files: args[i..].to_vec(),
    })
}

#[inline]
fn is_selected(opts: &Options, pos: usize) -> bool {
    let m = opts.positions.contains(pos);
    if opts.complement { !m } else { m }
}

fn cut_reader<R: Read, W: Write>(reader: R, out: &mut W, opts: &Options) -> io::Result<()> {
    let mut br = BufReader::new(reader);
    let mut line = Vec::new();
    let mut enc = [0u8; 4];

    loop {
        line.clear();
        let n = br.read_until(b'\n', &mut line)?;
        if n == 0 {
            break;
        }
        let body = line.strip_suffix(b"\n").unwrap_or(&line);

        match opts.mode {
            CutMode::Bytes => {
                if opts.nflag {
                    if let Ok(s) = std::str::from_utf8(body) {
                        let mut byte_idx = 1usize;
                        for ch in s.chars() {
                            let clen = ch.len_utf8();
                            if is_selected(opts, byte_idx + clen - 1) {
                                out.write_all(ch.encode_utf8(&mut enc).as_bytes())?;
                            }
                            byte_idx += clen;
                        }
                    } else {
                        for (idx, &b) in body.iter().enumerate() {
                            if is_selected(opts, idx + 1) {
                                out.write_all(&[b])?;
                            }
                        }
                    }
                } else {
                    for (idx, &b) in body.iter().enumerate() {
                        if is_selected(opts, idx + 1) {
                            out.write_all(&[b])?;
                        }
                    }
                }
                out.write_all(b"\n")?;
            }
            CutMode::Chars => {
                if let Ok(s) = std::str::from_utf8(body) {
                    for (idx, ch) in s.chars().enumerate() {
                        if is_selected(opts, idx + 1) {
                            out.write_all(ch.encode_utf8(&mut enc).as_bytes())?;
                        }
                    }
                } else {
                    for (idx, &b) in body.iter().enumerate() {
                        if is_selected(opts, idx + 1) {
                            out.write_all(&[b])?;
                        }
                    }
                }
                out.write_all(b"\n")?;
            }
            CutMode::Fields => {
                let s = String::from_utf8_lossy(body);
                let has_delim = if opts.wflag {
                    s.chars().any(|c| c == ' ' || c == '\t')
                } else {
                    s.contains(opts.delim)
                };

                if !has_delim {
                    if !opts.sflag {
                        out.write_all(&line)?;
                    }
                    continue;
                }

                let fields: Vec<&str> = if opts.wflag {
                    let mut out_fields = Vec::new();
                    let mut cur_start = 0usize;
                    let bytes = s.as_bytes();
                    let mut idx = 0usize;
                    while idx < bytes.len() {
                        if bytes[idx] == b' ' || bytes[idx] == b'\t' {
                            out_fields.push(&s[cur_start..idx]);
                            while idx < bytes.len() && (bytes[idx] == b' ' || bytes[idx] == b'\t') {
                                idx += 1;
                            }
                            cur_start = idx;
                        } else {
                            idx += 1;
                        }
                    }
                    out_fields.push(&s[cur_start..]);
                    out_fields
                } else {
                    s.split(opts.delim).collect()
                };

                let default_delim = opts.delim.encode_utf8(&mut enc);
                let out_delim: &[u8] = match opts.output_delim {
                    Some(ref s) => s.as_bytes(),
                    None => default_delim.as_bytes(),
                };
                let mut printed = false;
                for (idx, field) in fields.iter().enumerate() {
                    if is_selected(opts, idx + 1) {
                        if printed {
                            out.write_all(out_delim)?;
                        }
                        out.write_all(field.as_bytes())?;
                        printed = true;
                    }
                }
                out.write_all(b"\n")?;
            }
        }
    }

    out.flush()
}

pub fn run(args: &[OsString]) -> CmdResult {
    let opts = match parse_args(args) {
        Ok(o) => o,
        Err(Some(msg)) => {
            eprintln!("cut: {msg}");
            return ExitCode::FAILURE;
        }
        Err(None) => {
            eprintln!("usage: cut -b list [-n] [file ...]");
            eprintln!("       cut -c list [file ...]");
            eprintln!("       cut -f list [-s] [-w | -d delim] [file ...]");
            return ExitCode::FAILURE;
        }
    };

    if opts.help {
        print_help();
        return ExitCode::SUCCESS;
    }

    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());

    if opts.files.is_empty() {
        if let Err(e) = robust_core::enter_sandbox() {
            eprintln!("cut: capsicum: {e}");
            return ExitCode::FAILURE;
        }
        let stdin = io::stdin();
        if let Err(e) = cut_reader(stdin.lock(), &mut out, &opts) {
            eprintln!("cut: stdin: {e}");
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }

    let mut exit_code = ExitCode::SUCCESS;
    for arg in &opts.files {
        if arg == "-" {
            let stdin = io::stdin();
            if let Err(e) = cut_reader(stdin.lock(), &mut out, &opts) {
                eprintln!("cut: stdin: {e}");
                exit_code = ExitCode::FAILURE;
            }
            continue;
        }
        let path = Path::new(arg);
        match File::open(path) {
            Ok(file) => {
                if let Err(e) = cut_reader(file, &mut out, &opts) {
                    eprintln!("cut: {}: {e}", path.display());
                    exit_code = ExitCode::FAILURE;
                }
            }
            Err(e) => {
                eprintln!("cut: {}: {e}", path.display());
                exit_code = ExitCode::FAILURE;
            }
        }
    }

    exit_code
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_parsing() {
        let p = Positions::parse("1,3-5,8-").unwrap();
        assert!(p.contains(1));
        assert!(!p.contains(2));
        assert!(p.contains(3) && p.contains(4) && p.contains(5));
        assert!(!p.contains(6) && !p.contains(7));
        assert!(p.contains(8) && p.contains(100));
        assert!(Positions::parse("0").is_err());
    }
}
