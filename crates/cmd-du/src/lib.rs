use std::collections::HashSet;
use std::ffi::{CString, OsString};
use std::fs::{self, Metadata};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use robust_core::json_quote;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SymlinkMode {
    Physical,    // -P (default)
    CommandLine, // -H
    Logical,     // -L
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UnitMode {
    Blocks(u64), // block size in bytes (default 512, -k 1024, -m 1M, -g 1G, -B N)
    Human1024,   // -h
    Human1000,   // --si
}

struct Options {
    all_files: bool,         // -a
    summary_only: bool,      // -s
    max_depth: Option<usize>, // -d
    grand_total: bool,       // -c
    apparent_size: bool,     // -A
    unit: UnitMode,
    symlink_mode: SymlinkMode,
    one_fs: bool,            // -x
    ignore_nodump: bool,     // -n
    count_links: bool,       // -l
    excludes: Vec<String>,   // -I
    threshold: Option<i64>,  // -t
    json: bool,              // --json
}

fn parse_threshold(s: &str) -> Option<i64> {
    let (neg, rest) = match s.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    };
    if rest.is_empty() {
        return None;
    }
    let last = rest.as_bytes()[rest.len() - 1];
    let (num_str, mult): (&str, i64) = match last {
        b'k' | b'K' => (&rest[..rest.len() - 1], 1024),
        b'm' | b'M' => (&rest[..rest.len() - 1], 1024 * 1024),
        b'g' | b'G' => (&rest[..rest.len() - 1], 1024 * 1024 * 1024),
        b't' | b'T' => (&rest[..rest.len() - 1], 1024i64.pow(4)),
        b'b' | b'B' => (&rest[..rest.len() - 1], 512),
        _ => (rest, 1),
    };
    let n: i64 = num_str.parse().ok()?;
    let total = n.checked_mul(mult)?;
    Some(if neg { -total } else { total })
}

struct Entry {
    path: PathBuf,
    bytes: u64,
    blocks_512: u64,
}

fn usage() -> ExitCode {
    eprintln!("usage: du [-A | -H | -L | -P] [-a | -s | -d depth] [-B blocksize] [-cghklmnx] [-I mask] [file ...]");
    ExitCode::FAILURE
}

fn print_help() {
    println!("usage: du [-A | -H | -L | -P] [-a | -s | -d depth] [-B blocksize] [-cghklmnx] [-I mask] [file ...]");
    println!();
    println!("ROBUST extensions:");
    println!("  --json    Output disk usage entries as JSON");
    println!("  --help    Display this help message");
}

#[cfg(target_os = "freebsd")]
fn is_nodump(meta: &Metadata) -> bool {
    use std::os::freebsd::fs::MetadataExt as FreeBsdMetadataExt;
    (u64::from(meta.st_flags()) & (libc::UF_NODUMP as u64)) != 0
}

#[cfg(not(target_os = "freebsd"))]
fn is_nodump(_meta: &Metadata) -> bool {
    false
}

fn matches_exclude(name: &str, patterns: &[String]) -> bool {
    if patterns.is_empty() {
        return false;
    }
    let Ok(c_name) = CString::new(name) else {
        return false;
    };
    for pat in patterns {
        if let Ok(c_pat) = CString::new(pat.as_str()) {
            let rc = unsafe { libc::fnmatch(c_pat.as_ptr(), c_name.as_ptr(), 0) };
            if rc == 0 {
                return true;
            }
        }
    }
    false
}

fn format_human(bytes: u64, base: u64) -> String {
    robust_core::human::format_human(bytes, base)
}

fn format_size(bytes: u64, blocks_512: u64, apparent: bool, unit: UnitMode) -> String {
    let effective_bytes = if apparent { bytes } else { blocks_512 * 512 };
    match unit {
        UnitMode::Human1024 => format_human(effective_bytes, 1024),
        UnitMode::Human1000 => format_human(effective_bytes, 1000),
        UnitMode::Blocks(bs) => {
            if bs == 0 {
                effective_bytes.to_string()
            } else {
                effective_bytes.div_ceil(bs).to_string()
            }
        }
    }
}

fn walk(
    path: &Path,
    depth: usize,
    root_dev: Option<u64>,
    opts: &Options,
    seen: &mut HashSet<(u64, u64)>,
    out: &mut Vec<Entry>,
    had_err: &mut bool,
) -> (u64, u64) {
    let follow = match opts.symlink_mode {
        SymlinkMode::Logical => true,
        SymlinkMode::CommandLine => depth == 0,
        SymlinkMode::Physical => false,
    };

    let meta = if follow {
        fs::metadata(path)
    } else {
        fs::symlink_metadata(path)
    };
    let meta = match meta {
        Ok(m) => m,
        Err(e) => {
            eprintln!("du: {}: {}", path.display(), e);
            *had_err = true;
            return (0, 0);
        }
    };

    if opts.ignore_nodump && is_nodump(&meta) {
        return (0, 0);
    }

    let dev = root_dev.unwrap_or_else(|| meta.dev());
    if opts.one_fs && meta.dev() != dev {
        return (0, 0);
    }

    if !meta.is_dir() {
        if !opts.count_links && meta.nlink() > 1 {
            let key = (meta.dev(), meta.ino());
            if !seen.insert(key) {
                return (0, 0);
            }
        }
        let bytes = if opts.apparent_size {
            meta.size().div_ceil(512) * 512
        } else {
            meta.size()
        };
        let blocks = meta.blocks();
        let should_emit = depth == 0
            || (opts.all_files && !opts.summary_only && opts.max_depth.is_none_or(|d| depth <= d));
        if should_emit {
            out.push(Entry {
                path: path.to_path_buf(),
                bytes,
                blocks_512: blocks,
            });
        }
        return (bytes, blocks);
    }

    let mut total_bytes = if opts.apparent_size {
        meta.size().div_ceil(512) * 512
    } else {
        meta.size()
    };
    let mut total_blocks = meta.blocks();

    match fs::read_dir(path) {
        Ok(entries) => {
            for ent in entries {
                match ent {
                    Ok(e) => {
                        let name = e.file_name();
                        if matches_exclude(&name.to_string_lossy(), &opts.excludes) {
                            continue;
                        }
                        let (cb, cblk) = walk(
                            &e.path(),
                            depth + 1,
                            Some(dev),
                            opts,
                            seen,
                            out,
                            had_err,
                        );
                        total_bytes += cb;
                        total_blocks += cblk;
                    }
                    Err(e) => {
                        eprintln!("du: {}: {}", path.display(), e);
                        *had_err = true;
                    }
                }
            }
        }
        Err(e) => {
            eprintln!("du: {}: {}", path.display(), e);
            *had_err = true;
        }
    }

    let should_emit = if opts.summary_only {
        depth == 0
    } else {
        opts.max_depth.is_none_or(|d| depth <= d)
    };
    if should_emit {
        out.push(Entry {
            path: path.to_path_buf(),
            bytes: total_bytes,
            blocks_512: total_blocks,
        });
    }

    (total_bytes, total_blocks)
}

pub fn run(args: &[OsString]) -> ExitCode {
    let mut opts = Options {
        all_files: false,
        summary_only: false,
        max_depth: None,
        grand_total: false,
        apparent_size: false,
        unit: UnitMode::Blocks(robust_core::human::env_blocksize()),
        symlink_mode: SymlinkMode::Physical,
        one_fs: false,
        ignore_nodump: false,
        count_links: false,
        excludes: Vec::new(),
        threshold: None,
        json: false,
    };

    let mut targets: Vec<PathBuf> = Vec::new();
    let mut i = 0;
    let mut parsing_opts = true;

    while i < args.len() {
        if parsing_opts {
            let b = args[i].as_bytes();
            if b == b"--" {
                parsing_opts = false;
                i += 1;
                continue;
            }
            if b == b"--help" {
                print_help();
                return ExitCode::SUCCESS;
            }
            if b == b"--json" {
                opts.json = true;
                i += 1;
                continue;
            }
            if b == b"--si" {
                opts.unit = UnitMode::Human1000;
                i += 1;
                continue;
            }
            if b.len() > 1 && b[0] == b'-' {
                let mut j = 1;
                while j < b.len() {
                    match b[j] {
                        b'A' => opts.apparent_size = true,
                        b'H' => opts.symlink_mode = SymlinkMode::CommandLine,
                        b'L' => opts.symlink_mode = SymlinkMode::Logical,
                        b'P' => opts.symlink_mode = SymlinkMode::Physical,
                        b'a' => opts.all_files = true,
                        b's' => {
                            opts.summary_only = true;
                            opts.max_depth = Some(0);
                        }
                        b'c' => opts.grand_total = true,
                        b'h' => opts.unit = UnitMode::Human1024,
                        b'k' => opts.unit = UnitMode::Blocks(1024),
                        b'm' => opts.unit = UnitMode::Blocks(1024 * 1024),
                        b'g' => opts.unit = UnitMode::Blocks(1024 * 1024 * 1024),
                        b'l' => opts.count_links = true,
                        b'n' => opts.ignore_nodump = true,
                        b'x' => opts.one_fs = true,
                        b'd' => {
                            let val = if j + 1 < b.len() {
                                String::from_utf8_lossy(&b[j + 1..]).into_owned()
                            } else if i + 1 < args.len() {
                                i += 1;
                                args[i].to_string_lossy().into_owned()
                            } else {
                                return usage();
                            };
                            match val.parse::<usize>() {
                                Ok(d) => opts.max_depth = Some(d),
                                Err(_) => {
                                    eprintln!("du: invalid depth: {val}");
                                    return ExitCode::FAILURE;
                                }
                            }
                            break;
                        }
                        b'B' => {
                            let val = if j + 1 < b.len() {
                                String::from_utf8_lossy(&b[j + 1..]).into_owned()
                            } else if i + 1 < args.len() {
                                i += 1;
                                args[i].to_string_lossy().into_owned()
                            } else {
                                return usage();
                            };
                            match val.parse::<u64>() {
                                Ok(bs) if bs > 0 => opts.unit = UnitMode::Blocks(bs),
                                _ => {
                                    eprintln!("du: invalid blocksize: {val}");
                                    return ExitCode::FAILURE;
                                }
                            }
                            break;
                        }
                        b'I' => {
                            let val = if j + 1 < b.len() {
                                String::from_utf8_lossy(&b[j + 1..]).into_owned()
                            } else if i + 1 < args.len() {
                                i += 1;
                                args[i].to_string_lossy().into_owned()
                            } else {
                                return usage();
                            };
                            opts.excludes.push(val);
                            break;
                        }
                        b't' => {
                            let val = if j + 1 < b.len() {
                                String::from_utf8_lossy(&b[j + 1..]).into_owned()
                            } else if i + 1 < args.len() {
                                i += 1;
                                args[i].to_string_lossy().into_owned()
                            } else {
                                return usage();
                            };
                            match parse_threshold(&val) {
                                Some(t) => opts.threshold = Some(t),
                                None => {
                                    eprintln!("du: invalid threshold: {val}");
                                    return ExitCode::FAILURE;
                                }
                            }
                            break;
                        }
                        other => {
                            eprintln!("du: illegal option -- {}", other as char);
                            return usage()
                        }
                    }
                    j += 1;
                }
                i += 1;
                continue;
            }
            parsing_opts = false;
        }
        targets.push(PathBuf::from(&args[i]));
        i += 1;
    }

    if targets.is_empty() {
        targets.push(PathBuf::from("."));
    }

    let mut seen = HashSet::new();
    let mut entries = Vec::new();
    let mut had_err = false;
    let mut grand_bytes = 0u64;
    let mut grand_blocks = 0u64;

    for target in &targets {
        if let Some(name) = target.file_name() {
            if matches_exclude(&name.to_string_lossy(), &opts.excludes) {
                continue;
            }
        }
        let (b, blk) = walk(target, 0, None, &opts, &mut seen, &mut entries, &mut had_err);
        grand_bytes += b;
        grand_blocks += blk;
    }

    if opts.grand_total {
        entries.push(Entry {
            path: PathBuf::from("total"),
            bytes: grand_bytes,
            blocks_512: grand_blocks,
        });
    }

    if opts.json {
        println!("[");
        for (idx, e) in entries.iter().enumerate() {
            let eff_bytes = if opts.apparent_size {
                e.bytes
            } else {
                e.blocks_512 * 512
            };
            let human = format_human(eff_bytes, 1024);
            let comma = if idx + 1 < entries.len() { "," } else { "" };
            println!(
                "  {{\"path\":{},\"bytes\":{},\"blocks_512\":{},\"human\":{}}}{}",
                json_quote(&e.path.to_string_lossy()),
                eff_bytes,
                e.blocks_512,
                json_quote(&human),
                comma
            );
        }
        println!("]");
    } else {
        let mut stdout = io::stdout().lock();
        for e in &entries {
            if let Some(thresh) = opts.threshold {
                let raw_bytes = if opts.apparent_size {
                    e.bytes
                } else {
                    e.blocks_512 * 512
                };
                let cmp_bytes = match opts.unit {
                    UnitMode::Blocks(bs) => raw_bytes.div_ceil(bs) * bs,
                    UnitMode::Human1024 | UnitMode::Human1000 => raw_bytes,
                };
                if thresh > 0 && cmp_bytes < thresh as u64 {
                    continue;
                }
                if thresh < 0 && cmp_bytes >= (-thresh) as u64 {
                    continue;
                }
            }
            let sz = format_size(e.bytes, e.blocks_512, opts.apparent_size, opts.unit);
            if let Err(err) = writeln!(stdout, "{sz}\t{}", e.path.display()) {
                eprintln!("du: stdout: {err}");
                return ExitCode::FAILURE;
            }
        }
        if let Err(err) = stdout.flush() {
            eprintln!("du: stdout: {err}");
            return ExitCode::FAILURE;
        }
    }

    if had_err {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn human_sizes() {
        assert_eq!(format_human(512, 1024), "512B");
        assert_eq!(format_human(1536, 1024), "1.5K");
        assert_eq!(format_human(10 * 1024 * 1024, 1024), "10M");
    }
}
