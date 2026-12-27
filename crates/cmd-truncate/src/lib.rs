use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io;
use std::path::Path;
use std::process::ExitCode;

use robust_core::{CmdResult, os_str_bytes};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SizeSpec {
    Exact(u64),
    Relative(i64),
    RoundUp(u64),
    RoundDown(u64),
    Reference,
}

struct Options {
    no_create: bool,
    size_spec: SizeSpec,
    ref_file: Option<OsString>,
    files: Vec<OsString>,
}

fn expand_size(s: &str) -> Option<u64> {
    let s = s.trim();
    if s.is_empty() {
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
    base.checked_mul(mult).filter(|&v| v <= i64::MAX as u64)
}

fn parse_size_arg(s: &str) -> Result<SizeSpec, String> {
    if let Some(rest) = s.strip_prefix('+') {
        let v = expand_size(rest).ok_or_else(|| format!("invalid size argument `{s}'"))?;
        Ok(SizeSpec::Relative(v as i64))
    } else if let Some(rest) = s.strip_prefix('-') {
        let v = expand_size(rest).ok_or_else(|| format!("invalid size argument `{s}'"))?;
        Ok(SizeSpec::Relative(-(v as i64)))
    } else if let Some(rest) = s.strip_prefix('%') {
        let v = expand_size(rest).ok_or_else(|| format!("invalid size argument `{s}'"))?;
        if v == 0 {
            return Err(format!("invalid size argument `{s}'"));
        }
        Ok(SizeSpec::RoundUp(v))
    } else if let Some(rest) = s.strip_prefix('/') {
        let v = expand_size(rest).ok_or_else(|| format!("invalid size argument `{s}'"))?;
        if v == 0 {
            return Err(format!("invalid size argument `{s}'"));
        }
        Ok(SizeSpec::RoundDown(v))
    } else {
        let v = expand_size(s).ok_or_else(|| format!("invalid size argument `{s}'"))?;
        Ok(SizeSpec::Exact(v))
    }
}

fn parse_args(args: &[OsString]) -> Result<Options, Option<String>> {
    let mut no_create = false;
    let mut size_spec: Option<SizeSpec> = None;
    let mut ref_file: Option<OsString> = None;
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
                    b'c' => {
                        no_create = true;
                        j += 1;
                    }
                    b'r' => {
                        let val: OsString = if j + 1 < bytes.len() {
                            #[cfg(unix)]
                            {
                                use std::os::unix::ffi::OsStringExt;
                                OsString::from_vec(bytes[j + 1..].to_vec())
                            }
                            #[cfg(not(unix))]
                            {
                                OsString::from(String::from_utf8_lossy(&bytes[j + 1..]).into_owned())
                            }
                        } else {
                            i += 1;
                            if i >= args.len() {
                                return Err(None);
                            }
                            args[i].clone()
                        };
                        ref_file = Some(val);
                        break;
                    }
                    b's' => {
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
                        size_spec = Some(parse_size_arg(&val_str).map_err(Some)?);
                        break;
                    }
                    other => {
                        eprintln!("truncate: illegal option -- {}", other as char);
                        return Err(None)
                    }
                }
            }
            i += 1;
        } else {
            break;
        }
    }

    let files = args[i..].to_vec();
    if files.is_empty() {
        return Err(None);
    }

    let final_spec = match (ref_file.is_some(), size_spec) {
        (true, None) => SizeSpec::Reference,
        (false, Some(spec)) => spec,
        _ => return Err(None),
    };

    Ok(Options {
        no_create,
        size_spec: final_spec,
        ref_file,
        files,
    })
}

fn compute_target_size(cur: u64, spec: SizeSpec, ref_size: u64) -> u64 {
    match spec {
        SizeSpec::Exact(sz) => sz,
        SizeSpec::Reference => ref_size,
        SizeSpec::Relative(delta) => {
            if delta >= 0 {
                cur.saturating_add(delta as u64)
            } else {
                cur.saturating_sub((-delta) as u64)
            }
        }
        SizeSpec::RoundUp(m) => {
            if cur % m == 0 {
                cur
            } else {
                ((cur / m) + 1) * m
            }
        }
        SizeSpec::RoundDown(m) => (cur / m) * m,
    }
}

pub fn run(args: &[OsString]) -> CmdResult {
    let opts = match parse_args(args) {
        Ok(o) => o,
        Err(Some(msg)) => {
            eprintln!("truncate: {msg}");
            return ExitCode::FAILURE;
        }
        Err(None) => {
            eprintln!("usage: truncate [-c] -s [+|-|%|/]size[K|k|M|m|G|g|T|t] file ...");
            eprintln!("       truncate [-c] -r rfile file ...");
            eprintln!("       truncate [-c] -d [-o offset[K|k|M|m|G|g|T|t]] -l length[K|k|M|m|G|g|T|t] file ...");
            return ExitCode::FAILURE;
        }
    };

    let fmt_io_err = |e: &io::Error| -> String {
        let s = e.to_string();
        if let Some(idx) = s.rfind(" (os error ") {
            s[..idx].to_string()
        } else {
            s
        }
    };

    let ref_size = if let Some(ref rf) = opts.ref_file {
        match fs::metadata(Path::new(rf)) {
            Ok(m) => m.len(),
            Err(e) => {
                eprintln!("truncate: {}: {}", Path::new(rf).display(), fmt_io_err(&e));
                return ExitCode::FAILURE;
            }
        }
    } else {
        0
    };

    let mut exit_code = ExitCode::SUCCESS;
    for arg in &opts.files {
        let path = Path::new(arg);
        let mut oo = OpenOptions::new();
        oo.write(true);
        if !opts.no_create {
            oo.create(true);
        }
        let file = match oo.open(path) {
            Ok(f) => f,
            Err(e) if opts.no_create && e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => {
                eprintln!("truncate: {}: {}", path.display(), fmt_io_err(&e));
                exit_code = ExitCode::FAILURE;
                continue;
            }
        };

        let cur = match file.metadata() {
            Ok(m) => m.len(),
            Err(e) => {
                eprintln!("truncate: {}: {}", path.display(), fmt_io_err(&e));
                exit_code = ExitCode::FAILURE;
                continue;
            }
        };

        let target = compute_target_size(cur, opts.size_spec, ref_size);
        if let Err(e) = file.set_len(target) {
            eprintln!("truncate: {}: {}", path.display(), fmt_io_err(&e));
            exit_code = ExitCode::FAILURE;
        }
    }

    exit_code
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_calculations() {
        assert_eq!(compute_target_size(100, SizeSpec::Exact(50), 0), 50);
        assert_eq!(compute_target_size(100, SizeSpec::Relative(25), 0), 125);
        assert_eq!(compute_target_size(100, SizeSpec::Relative(-150), 0), 0);
        assert_eq!(compute_target_size(10, SizeSpec::RoundUp(4), 0), 12);
        assert_eq!(compute_target_size(10, SizeSpec::RoundDown(4), 0), 8);
    }
}
