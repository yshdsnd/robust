use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::ExitCode;

use regex::bytes::Regex;
use robust_core::{CmdResult, os_str_bytes};

const EX_USAGE: u8 = 64;
const EX_DATAERR: u8 = 65;
const EX_NOINPUT: u8 = 66;
const EX_IOERR: u8 = 74;

const DEFAULT_LINES: u64 = 1000;

enum SplitMode {
    Lines(u64),
    Bytes(u64),
    Chunks(u64),
    Pattern(Regex),
}

struct Options {
    mode: SplitMode,
    clobber: bool,
    decimal: bool,
    sufflen: usize,
    autosfx: bool,
    input: Option<OsString>,
    prefix: String,
}

fn expand_positive_number(s: &str) -> Option<u64> {
    let s = s.trim();
    if s.is_empty() || s.starts_with('-') {
        return None;
    }
    let bytes = s.as_bytes();
    let num_end = bytes
        .iter()
        .position(|b| !b.is_ascii_digit())
        .unwrap_or(bytes.len());
    if num_end == 0 {
        return None;
    }
    let base: u64 = s[..num_end].parse().ok()?;
    let mult: u64 = match s[num_end..].to_ascii_lowercase().as_str() {
        "" | "b" => 1,
        "k" | "kb" => 1u64 << 10,
        "m" | "mb" => 1u64 << 20,
        "g" | "gb" => 1u64 << 30,
        "t" | "tb" => 1u64 << 40,
        "p" | "pb" => 1u64 << 50,
        "e" | "eb" => 1u64 << 60,
        _ => return None,
    };
    let val = base.checked_mul(mult)?;
    if val == 0 { None } else { Some(val) }
}

fn parse_args(args: &[OsString]) -> Result<Options, Option<String>> {
    let mut numlines: Option<u64> = None;
    let mut bytecnt: Option<u64> = None;
    let mut chunks: Option<u64> = None;
    let mut pattern: Option<Regex> = None;
    let mut clobber = true;
    let mut decimal = false;
    let mut sufflen: usize = 2;
    let mut autosfx = true;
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
                let ch = bytes[j];
                match ch {
                    b'0'..=b'9' => {
                        if numlines.is_some() {
                            return Err(None);
                        }
                        let s = std::str::from_utf8(&bytes[j..]).map_err(|_| None)?;
                        let v: u64 = s
                            .parse()
                            .map_err(|_| Some(format!("{s}: line count is invalid")))?;
                        if v == 0 {
                            return Err(Some(format!("{s}: line count is invalid")));
                        }
                        numlines = Some(v);
                        break;
                    }
                    b'c' => {
                        clobber = false;
                        j += 1;
                    }
                    b'd' => {
                        decimal = true;
                        j += 1;
                    }
                    b'a' | b'b' | b'l' | b'n' | b'p' => {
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
                        match ch {
                            b'a' => {
                                let v: usize = val_str
                                    .parse()
                                    .map_err(|_| Some(format!("{val_str}: suffix length is invalid")))?;
                                if v == 0 {
                                    sufflen = 2;
                                    autosfx = true;
                                } else {
                                    sufflen = v;
                                    autosfx = false;
                                }
                            }
                            b'b' => {
                                let v = expand_positive_number(&val_str)
                                    .ok_or_else(|| Some(format!("{val_str}: byte count is invalid")))?;
                                bytecnt = Some(v);
                            }
                            b'l' => {
                                if numlines.is_some() {
                                    return Err(None);
                                }
                                let v: u64 = val_str
                                    .parse()
                                    .map_err(|_| Some(format!("{val_str}: line count is invalid")))?;
                                if v == 0 {
                                    return Err(Some(format!("{val_str}: line count is invalid")));
                                }
                                numlines = Some(v);
                            }
                            b'n' => {
                                let v: u64 = val_str
                                    .parse()
                                    .map_err(|_| Some(format!("{val_str}: number of chunks is invalid")))?;
                                if v == 0 {
                                    return Err(Some(format!("{val_str}: number of chunks is invalid")));
                                }
                                chunks = Some(v);
                            }
                            b'p' => {
                                let re = Regex::new(&val_str)
                                    .map_err(|e| Some(format!("{val_str}: regex is invalid: {e}")))?;
                                pattern = Some(re);
                            }
                            _ => unreachable!(),
                        }
                        break;
                    }
                    other => {
                        eprintln!("split: illegal option -- {}", other as char);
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
    if rest.len() > 2 {
        return Err(None);
    }
    let input = rest.first().cloned();
    let prefix = rest
        .get(1)
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "x".to_string());

    let mode_count = usize::from(numlines.is_some())
        + usize::from(bytecnt.is_some())
        + usize::from(chunks.is_some())
        + usize::from(pattern.is_some());
    if mode_count > 1 {
        return Err(None);
    }

    let mode = if let Some(b) = bytecnt {
        SplitMode::Bytes(b)
    } else if let Some(c) = chunks {
        SplitMode::Chunks(c)
    } else if let Some(re) = pattern {
        SplitMode::Pattern(re)
    } else {
        SplitMode::Lines(numlines.unwrap_or(DEFAULT_LINES))
    };

    Ok(Options {
        mode,
        clobber,
        decimal,
        sufflen,
        autosfx,
        input,
        prefix,
    })
}

struct OutputFiles {
    base_prefix: String,
    decimal: bool,
    clobber: bool,
    sufflen: usize,
    autosfx: bool,
    fnum: u64,
    last_suffix: String,
}

impl OutputFiles {
    fn new(opts: &Options) -> Self {
        Self {
            base_prefix: opts.prefix.clone(),
            decimal: opts.decimal,
            clobber: opts.clobber,
            sufflen: opts.sufflen,
            autosfx: opts.autosfx,
            fnum: 0,
            last_suffix: String::new(),
        }
    }

    fn next_file(&mut self) -> Result<File, (u8, String)> {
        let (beg, base): (u8, u64) = if self.decimal { (b'0', 10) } else { (b'a', 26) };

        loop {
            if !self.decimal
                && self.autosfx
                && self.last_suffix.len() == self.sufflen
                && self.last_suffix.starts_with('y')
                && self.last_suffix[1..].bytes().all(|b| b == b'z')
            {
                self.base_prefix.push('z');
                self.sufflen += 1;
                self.fnum = 0;
                self.last_suffix.clear();
            }

            let maxfiles = base.checked_pow(self.sufflen as u32).unwrap_or(u64::MAX);
            if self.fnum >= maxfiles {
                return Err((EX_DATAERR, "too many files".to_string()));
            }

            let mut tfnum = self.fnum;
            let mut sfx = vec![beg; self.sufflen];
            for idx in (0..self.sufflen).rev() {
                sfx[idx] = beg + (tfnum % base) as u8;
                tfnum /= base;
            }
            let sfx_str = String::from_utf8(sfx).unwrap();
            let path = format!("{}{}", self.base_prefix, sfx_str);
            self.last_suffix = sfx_str;
            self.fnum += 1;

            let mut oo = OpenOptions::new();
            oo.write(true);
            if self.clobber {
                oo.create(true).truncate(true);
            } else {
                oo.create_new(true);
            }

            match oo.open(&path) {
                Ok(f) => return Ok(f),
                Err(e) if !self.clobber && e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err((EX_IOERR, format!("{path}: {e}"))),
            }
        }
    }
}

fn split_bytes<R: Read>(
    mut reader: R,
    files: &mut OutputFiles,
    bytecnt: u64,
    max_chunks: Option<u64>,
) -> Result<(), (u8, String)> {
    let mut buf = [0u8; 64 * 1024];
    let mut cur: Option<File> = None;
    let mut bcnt: u64 = 0;
    let mut nfiles: u64 = 0;

    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| (EX_IOERR, format!("read: {e}")))?;
        if n == 0 {
            break;
        }
        let mut slice = &buf[..n];
        while !slice.is_empty() {
            if cur.is_none() {
                if max_chunks.map_or(true, |m| nfiles < m) {
                    cur = Some(files.next_file()?);
                    nfiles += 1;
                }
            }
            let can_rotate = max_chunks.map_or(true, |m| nfiles < m);
            let write_len = if can_rotate {
                let rem = (bytecnt - bcnt) as usize;
                rem.min(slice.len())
            } else {
                slice.len()
            };
            cur.as_mut()
                .unwrap()
                .write_all(&slice[..write_len])
                .map_err(|e| (EX_IOERR, format!("write: {e}")))?;
            bcnt += write_len as u64;
            slice = &slice[write_len..];
            if can_rotate && bcnt >= bytecnt {
                cur = None;
                bcnt = 0;
            }
        }
    }

    Ok(())
}

fn split_lines<R: Read>(
    reader: R,
    files: &mut OutputFiles,
    numlines: u64,
    pattern: Option<&Regex>,
) -> Result<(), (u8, String)> {
    let mut br = BufReader::new(reader);
    let mut line = Vec::new();
    let mut cur: Option<File> = None;
    let mut lcnt: u64 = 0;

    loop {
        line.clear();
        let n = br
            .read_until(b'\n', &mut line)
            .map_err(|e| (EX_IOERR, format!("read: {e}")))?;
        if n == 0 {
            break;
        }

        if let Some(re) = pattern {
            let target = line.strip_suffix(b"\n").unwrap_or(&line);
            if re.is_match(target) {
                cur = Some(files.next_file()?);
            }
        } else if lcnt == numlines {
            cur = Some(files.next_file()?);
            lcnt = 0;
        }

        if cur.is_none() {
            cur = Some(files.next_file()?);
        }

        cur.as_mut()
            .unwrap()
            .write_all(&line)
            .map_err(|e| (EX_IOERR, format!("write: {e}")))?;
        lcnt += 1;
    }

    Ok(())
}

fn print_usage() {
    eprintln!("usage: split [-cd] [-l line_count] [-a suffix_length] [file [prefix]]");
    eprintln!("       split [-cd] -b byte_count[K|k|M|m|G|g] [-a suffix_length] [file [prefix]]");
    eprintln!("       split [-cd] -n chunk_count [-a suffix_length] [file [prefix]]");
    eprintln!("       split [-cd] -p pattern [-a suffix_length] [file [prefix]]");
}

pub fn run(args: &[OsString]) -> CmdResult {
    let opts = match parse_args(args) {
        Ok(o) => o,
        Err(Some(msg)) => {
            eprintln!("split: {msg}");
            return ExitCode::from(EX_USAGE);
        }
        Err(None) => {
            print_usage();
            return ExitCode::from(EX_USAGE);
        }
    };

    let mut out_files = OutputFiles::new(&opts);

    let res = match &opts.mode {
        SplitMode::Chunks(chunks) => {
            let Some(ref p) = opts.input else {
                eprintln!("split: -n requires a regular file");
                return ExitCode::FAILURE;
            };
            if p == "-" {
                eprintln!("split: -n requires a regular file");
                return ExitCode::FAILURE;
            }
            let file = match File::open(Path::new(p)) {
                Ok(f) => f,
                Err(e) => {
                    eprintln!("split: {}: {e}", Path::new(p).display());
                    return ExitCode::from(EX_NOINPUT);
                }
            };
            let size = match file.metadata() {
                Ok(m) => m.len(),
                Err(e) => {
                    eprintln!("split: stat: {e}");
                    return ExitCode::FAILURE;
                }
            };
            if *chunks > size {
                eprintln!("split: can't split into more than {size} files");
                return ExitCode::FAILURE;
            }
            let bcnt = size / *chunks;
            split_bytes(file, &mut out_files, bcnt, Some(*chunks))
        }
        SplitMode::Bytes(bcnt) => {
            let reader: Box<dyn Read> = match opts.input {
                Some(ref p) if p != "-" => match File::open(Path::new(p)) {
                    Ok(f) => Box::new(f),
                    Err(e) => {
                        eprintln!("split: {}: {e}", Path::new(p).display());
                        return ExitCode::from(EX_NOINPUT);
                    }
                },
                _ => Box::new(io::stdin()),
            };
            split_bytes(reader, &mut out_files, *bcnt, None)
        }
        SplitMode::Lines(n) => {
            let reader: Box<dyn Read> = match opts.input {
                Some(ref p) if p != "-" => match File::open(Path::new(p)) {
                    Ok(f) => Box::new(f),
                    Err(e) => {
                        eprintln!("split: {}: {e}", Path::new(p).display());
                        return ExitCode::from(EX_NOINPUT);
                    }
                },
                _ => Box::new(io::stdin()),
            };
            split_lines(reader, &mut out_files, *n, None)
        }
        SplitMode::Pattern(re) => {
            let reader: Box<dyn Read> = match opts.input {
                Some(ref p) if p != "-" => match File::open(Path::new(p)) {
                    Ok(f) => Box::new(f),
                    Err(e) => {
                        eprintln!("split: {}: {e}", Path::new(p).display());
                        return ExitCode::from(EX_NOINPUT);
                    }
                },
                _ => Box::new(io::stdin()),
            };
            split_lines(reader, &mut out_files, DEFAULT_LINES, Some(re))
        }
    };

    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err((code, msg)) => {
            eprintln!("split: {msg}");
            ExitCode::from(code)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_split_flags() {
        let args: Vec<OsString> = ["-d", "-a", "3", "-l", "50"].iter().map(OsString::from).collect();
        let o = parse_args(&args).unwrap();
        assert!(o.decimal);
        assert_eq!(o.sufflen, 3);
        assert!(!o.autosfx);
        assert!(matches!(o.mode, SplitMode::Lines(50)));
    }
}
