use std::ffi::OsString;
use std::fs::{self, Metadata};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::Path;
use std::process::ExitCode;

use robust_core::{init_locale_time, json_quote};

const DEFAULT_TIME_FMT: &str = "%b %e %T %Y";
const DEF_FORMAT: &str = "%d %i %Sp %l %Su %Sg %r %z \"%Sa\" \"%Sm\" \"%Sc\" \"%SB\" %k %b %f %N";
const RAW_FORMAT: &str = "%d %i %#p %l %u %g %r %z %a %m %c %B %k %b %f %N";
const LS_FORMAT: &str = "%Sp %l %Su %Sg %Z %Sm %N%SY";
const LSF_FORMAT: &str = "%Sp %l %Su %Sg %Z %Sm %N%T%SY";
const SHELL_FORMAT: &str = "st_dev=%d st_ino=%i st_mode=%#p st_nlink=%l st_uid=%u st_gid=%g st_rdev=%r st_size=%z st_atime=%a st_mtime=%m st_ctime=%c st_birthtime=%B st_blksize=%k st_blocks=%b st_flags=%f";
const LINUX_FORMAT: &str = "  File: \"%N\"%n  Size: %-11z  FileType: %HT%n  Mode: (%OMp%03OLp/%.10Sp)         Uid: (%5u/%8Su)  Gid: (%5g/%8Sg)%nDevice: %Hd,%Ld   Inode: %i    Links: %l%nAccess: %Sa%nModify: %Sm%nChange: %Sc%n Birth: %SB";

fn usage_stat() -> ExitCode {
    eprintln!("usage: stat [-FLnq] [-f format | -l | -r | -s | -x] [-t timefmt] [file ...]");
    ExitCode::FAILURE
}

fn usage_readlink() -> ExitCode {
    eprintln!("usage: readlink [-fn] [file ...]");
    ExitCode::FAILURE
}

fn print_help_stat() {
    println!("usage: stat [-FLnq] [-f format | -l | -r | -s | -x] [-t timefmt] [file ...]");
    println!();
    println!("ROBUST extensions:");
    println!("  --json    Output file metadata as JSON");
    println!("  --help    Display this help message");
}

#[cfg(target_os = "freebsd")]
fn get_flags(meta: &Metadata) -> u64 {
    use std::os::freebsd::fs::MetadataExt as FreeBsdMetadataExt;
    u64::from(meta.st_flags())
}

#[cfg(not(target_os = "freebsd"))]
fn get_flags(_meta: &Metadata) -> u64 {
    0
}

#[cfg(target_os = "freebsd")]
fn format_flags_str(flags: u64) -> String {
    if flags == 0 {
        return "-".to_string();
    }
    let mut parts = Vec::new();
    let table: &[(u64, &str)] = &[
        (libc::UF_NODUMP as u64, "nodump"),
        (libc::UF_IMMUTABLE as u64, "uchg"),
        (libc::UF_APPEND as u64, "uappnd"),
        (libc::UF_OPAQUE as u64, "opaque"),
        (libc::UF_NOUNLINK as u64, "uunlnk"),
        (libc::UF_SYSTEM as u64, "usystem"),
        (libc::UF_SPARSE as u64, "usparse"),
        (libc::UF_OFFLINE as u64, "uoffline"),
        (libc::UF_REPARSE as u64, "ureparse"),
        (libc::UF_ARCHIVE as u64, "uarch"),
        (libc::UF_READONLY as u64, "urdonly"),
        (libc::UF_HIDDEN as u64, "uhidden"),
        (libc::SF_ARCHIVED as u64, "arch"),
        (libc::SF_IMMUTABLE as u64, "schg"),
        (libc::SF_APPEND as u64, "sappnd"),
        (libc::SF_NOUNLINK as u64, "sunlnk"),
        (libc::SF_SNAPSHOT as u64, "snapshot"),
    ];
    for &(bit, name) in table {
        if (flags & bit) != 0 {
            parts.push(name);
        }
    }
    if parts.is_empty() {
        format!("{flags:#o}")
    } else {
        parts.join(",")
    }
}

#[cfg(not(target_os = "freebsd"))]
fn format_flags_str(_flags: u64) -> String {
    "-".to_string()
}

fn format_holes(path: &Path, size: u64) -> Result<String, std::io::Error> {
    use std::os::unix::io::AsRawFd;
    let file = fs::File::open(path)?;
    let fd = file.as_raw_fd();
    let mut parts: Vec<String> = Vec::new();
    let mut pos: i64 = 0;
    let end = size as i64;

    #[cfg(any(target_os = "freebsd", target_os = "linux", target_os = "macos"))]
    while pos < end {
        let hole = unsafe { libc::lseek(fd, pos as libc::off_t, libc::SEEK_HOLE) } as i64;
        if hole < 0 || hole >= end {
            break;
        }
        let data = unsafe { libc::lseek(fd, hole as libc::off_t, libc::SEEK_DATA) } as i64;
        let hole_end = if data < 0 { end } else { data.min(end) };
        if hole_end > hole {
            parts.push(format!("{hole}-{}", hole_end - 1));
        }
        if data < 0 || data >= end {
            break;
        }
        pos = data;
    }

    parts.push(size.to_string());
    Ok(format!("{} {}", parts.join(","), path.display()))
}

#[cfg(target_os = "freebsd")]
fn get_birthtime(meta: &Metadata) -> i64 {
    use std::os::freebsd::fs::MetadataExt as FreeBsdMetadataExt;
    meta.st_birthtime()
}

#[cfg(not(target_os = "freebsd"))]
fn get_birthtime(meta: &Metadata) -> i64 {
    meta.ctime()
}

use robust_core::mode::format_mode_str;
use robust_core::user::{gid_name, uid_name};

fn filetype_name(meta: &Metadata) -> &'static str {
    let ft = meta.file_type();
    if ft.is_dir() {
        "Directory"
    } else if ft.is_symlink() {
        "Symbolic Link"
    } else if ft.is_fifo() {
        "Fifo File"
    } else if ft.is_socket() {
        "Socket"
    } else if ft.is_block_device() {
        "Block Device"
    } else if ft.is_char_device() {
        "Character Device"
    } else {
        "Regular File"
    }
}

fn filetype_indicator(meta: &Metadata) -> &'static str {
    let ft = meta.file_type();
    if ft.is_dir() {
        "/"
    } else if ft.is_symlink() {
        "@"
    } else if ft.is_fifo() {
        "|"
    } else if ft.is_socket() {
        "="
    } else if ft.is_file() && (meta.mode() & 0o111 != 0) {
        "*"
    } else {
        ""
    }
}

fn format_time(sec: i64, fmt: &str) -> String {
    robust_core::time::format_local(sec, fmt).unwrap_or_else(|| sec.to_string())
}

fn major_dev(dev: u64) -> u64 {
    (dev >> 8) & 0xff
}

fn minor_dev(dev: u64) -> u64 {
    dev & 0xff
}

fn format_int(val: i128, base: char, sharp: bool) -> String {
    match base {
        'O' => {
            if sharp && val != 0 {
                format!("0{:o}", val as u128)
            } else {
                format!("{:o}", val as u128)
            }
        }
        'X' => {
            if sharp && val != 0 {
                format!("0x{:x}", val as u128)
            } else {
                format!("{:x}", val as u128)
            }
        }
        'U' => format!("{}", val as u128),
        _ => format!("{val}"),
    }
}

fn apply_width(s: String, width: Option<usize>, left: bool, zero_pad: bool) -> String {
    let Some(w) = width else {
        return s;
    };
    if s.len() >= w {
        return s;
    }
    let pad = w - s.len();
    if left {
        format!("{s}{}", " ".repeat(pad))
    } else if zero_pad {
        format!("{}{s}", "0".repeat(pad))
    } else {
        format!("{}{s}", " ".repeat(pad))
    }
}

fn format_stat(
    meta: &Metadata,
    path: &Path,
    fmt: &str,
    timefmt: &str,
    index: usize,
) -> String {
    let bytes = fmt.as_bytes();
    let mut out = String::new();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] != b'%' {
            let ch = fmt[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        i += 1;
        if i >= bytes.len() {
            out.push('%');
            break;
        }

        // Simple escapes
        match bytes[i] {
            b'%' => {
                out.push('%');
                i += 1;
                continue;
            }
            b'n' => {
                out.push('\n');
                i += 1;
                continue;
            }
            b't' => {
                out.push('\t');
                i += 1;
                continue;
            }
            b'@' => {
                out.push_str(&index.to_string());
                i += 1;
                continue;
            }
            _ => {}
        }

        // Flags
        let mut sharp = false;
        let mut left = false;
        let mut zero_pad = false;
        while i < bytes.len() {
            match bytes[i] {
                b'#' => sharp = true,
                b'-' => left = true,
                b'0' => zero_pad = true,
                b' ' | b'+' => {}
                _ => break,
            }
            i += 1;
        }

        // Width
        let mut width: Option<usize> = None;
        let w_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i > w_start {
            width = std::str::from_utf8(&bytes[w_start..i]).ok().and_then(|s| s.parse().ok());
        }

        // Precision
        let mut prec: Option<usize> = None;
        if i < bytes.len() && bytes[i] == b'.' {
            i += 1;
            let p_start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i > p_start {
                prec = std::str::from_utf8(&bytes[p_start..i]).ok().and_then(|s| s.parse().ok());
            }
        }

        // Output format modifier: D, O, U, X, F, S
        let mut ofmt: Option<char> = None;
        if i < bytes.len() && matches!(bytes[i], b'D' | b'O' | b'U' | b'X' | b'F' | b'S') {
            ofmt = Some(bytes[i] as char);
            i += 1;
        }

        // Subfield piece: H, M, L
        let mut piece: Option<char> = None;
        if i < bytes.len() && matches!(bytes[i], b'H' | b'M' | b'L') {
            piece = Some(bytes[i] as char);
            i += 1;
        }

        if i >= bytes.len() {
            break;
        }
        let spec = bytes[i] as char;
        i += 1;

        let piece_str = match spec {
            'd' => {
                let v = match piece {
                    Some('H') => major_dev(meta.dev()),
                    Some('L') => minor_dev(meta.dev()),
                    _ => meta.dev(),
                };
                format_int(v as i128, ofmt.unwrap_or('D'), sharp)
            }
            'i' => format_int(meta.ino() as i128, ofmt.unwrap_or('U'), sharp),
            'p' => {
                if ofmt == Some('S') {
                    format_mode_str(meta.mode())
                } else {
                    let m = meta.mode();
                    let v = match piece {
                        Some('H') => (m >> 12) & 0xf,
                        Some('M') => (m >> 9) & 0o7,
                        Some('L') => m & 0o777,
                        _ => m,
                    };
                    format_int(v as i128, ofmt.unwrap_or('O'), sharp)
                }
            }
            'l' => format_int(meta.nlink() as i128, ofmt.unwrap_or('U'), sharp),
            'u' => {
                if ofmt == Some('S') {
                    uid_name(meta.uid())
                } else {
                    format_int(meta.uid() as i128, ofmt.unwrap_or('U'), sharp)
                }
            }
            'g' => {
                if ofmt == Some('S') {
                    gid_name(meta.gid())
                } else {
                    format_int(meta.gid() as i128, ofmt.unwrap_or('U'), sharp)
                }
            }
            'r' => {
                let v = match piece {
                    Some('H') => major_dev(meta.rdev()),
                    Some('L') => minor_dev(meta.rdev()),
                    _ => meta.rdev(),
                };
                format_int(v as i128, ofmt.unwrap_or('D'), sharp)
            }
            'z' => format_int(meta.size() as i128, ofmt.unwrap_or('D'), sharp),
            'Z' => {
                if meta.file_type().is_char_device() || meta.file_type().is_block_device() {
                    format!("{},{}", major_dev(meta.rdev()), minor_dev(meta.rdev()))
                } else {
                    format_int(meta.size() as i128, ofmt.unwrap_or('D'), sharp)
                }
            }
            'a' => {
                if ofmt == Some('S') {
                    format_time(meta.atime(), timefmt)
                } else if ofmt == Some('F') {
                    let frac = format!("{:09}", meta.atime_nsec().clamp(0, 999_999_999));
                    let d = prec.or(width).unwrap_or(9).min(9);
                    if d == 0 {
                        format!("{}", meta.atime())
                    } else {
                        format!("{}.{}", meta.atime(), &frac[..d])
                    }
                } else {
                    format_int(meta.atime() as i128, ofmt.unwrap_or('D'), sharp)
                }
            }
            'm' => {
                if ofmt == Some('S') {
                    format_time(meta.mtime(), timefmt)
                } else if ofmt == Some('F') {
                    let frac = format!("{:09}", meta.mtime_nsec().clamp(0, 999_999_999));
                    let d = prec.or(width).unwrap_or(9).min(9);
                    if d == 0 {
                        format!("{}", meta.mtime())
                    } else {
                        format!("{}.{}", meta.mtime(), &frac[..d])
                    }
                } else {
                    format_int(meta.mtime() as i128, ofmt.unwrap_or('D'), sharp)
                }
            }
            'c' => {
                if ofmt == Some('S') {
                    format_time(meta.ctime(), timefmt)
                } else if ofmt == Some('F') {
                    let frac = format!("{:09}", meta.ctime_nsec().clamp(0, 999_999_999));
                    let d = prec.or(width).unwrap_or(9).min(9);
                    if d == 0 {
                        format!("{}", meta.ctime())
                    } else {
                        format!("{}.{}", meta.ctime(), &frac[..d])
                    }
                } else {
                    format_int(meta.ctime() as i128, ofmt.unwrap_or('D'), sharp)
                }
            }
            'B' => {
                let bt = get_birthtime(meta);
                if ofmt == Some('S') {
                    format_time(bt, timefmt)
                } else if ofmt == Some('F') {
                    let d = prec.or(width).unwrap_or(9).min(9);
                    if d == 0 {
                        format!("{bt}")
                    } else {
                        format!("{bt}.{}", "0".repeat(d))
                    }
                } else {
                    format_int(bt as i128, ofmt.unwrap_or('D'), sharp)
                }
            }
            'k' => format_int(meta.blksize() as i128, ofmt.unwrap_or('D'), sharp),
            'b' => format_int(meta.blocks() as i128, ofmt.unwrap_or('D'), sharp),
            'f' => {
                if ofmt == Some('S') {
                    format_flags_str(get_flags(meta))
                } else {
                    format_int(get_flags(meta) as i128, ofmt.unwrap_or('U'), sharp)
                }
            }
            'N' => path.to_string_lossy().into_owned(),
            'R' => fs::canonicalize(path)
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|_| path.to_string_lossy().into_owned()),
            'Y' => {
                if meta.file_type().is_symlink() {
                    let target = fs::read_link(path)
                        .map(|p| p.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    if ofmt == Some('S') {
                        format!(" -> {target}")
                    } else {
                        target
                    }
                } else {
                    String::new()
                }
            }
            'T' => {
                if piece == Some('H') {
                    filetype_name(meta).to_string()
                } else {
                    filetype_indicator(meta).to_string()
                }
            }
            other => format!("%{other}"),
        };

        let piece_str = if let Some(p) = prec {
            if ofmt == Some('S') || matches!(spec, 'N' | 'R' | 'Y' | 'T') {
                piece_str.chars().take(p).collect()
            } else {
                piece_str
            }
        } else {
            piece_str
        };

        out.push_str(&apply_width(piece_str, width, left, zero_pad));
    }

    out
}

fn format_stat_json(meta: &Metadata, path: &Path) -> String {
    let symlink_target = if meta.file_type().is_symlink() {
        fs::read_link(path)
            .ok()
            .map(|p| json_quote(&p.to_string_lossy()))
            .unwrap_or_else(|| "null".to_string())
    } else {
        "null".to_string()
    };

    format!(
        "{{\"path\":{},\"type\":{},\"size\":{},\"blocks\":{},\"blksize\":{},\"dev\":{},\"ino\":{},\"mode\":{},\"mode_octal\":{},\"mode_str\":{},\"nlink\":{},\"uid\":{},\"user\":{},\"gid\":{},\"group\":{},\"atime\":{},\"mtime\":{},\"ctime\":{},\"birthtime\":{},\"flags\":{},\"symlink_target\":{}}}",
        json_quote(&path.to_string_lossy()),
        json_quote(filetype_name(meta)),
        meta.size(),
        meta.blocks(),
        meta.blksize(),
        meta.dev(),
        meta.ino(),
        meta.mode(),
        json_quote(&format!("{:04o}", meta.mode() & 0o7777)),
        json_quote(&format_mode_str(meta.mode())),
        meta.nlink(),
        meta.uid(),
        json_quote(&uid_name(meta.uid())),
        meta.gid(),
        json_quote(&gid_name(meta.gid())),
        meta.atime(),
        meta.mtime(),
        meta.ctime(),
        get_birthtime(meta),
        get_flags(meta),
        symlink_target,
    )
}

fn canonicalize_readlink_f(path: &Path) -> std::io::Result<(std::path::PathBuf, bool)> {
    if let Ok(p) = fs::canonicalize(path) {
        return Ok((p, true));
    }
    let mut cur = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    for _ in 0..40 {
        if let Ok(p) = fs::canonicalize(&cur) {
            return Ok((p, true));
        }
        match fs::read_link(&cur) {
            Ok(target) => {
                if target.is_absolute() {
                    cur = target;
                } else {
                    let parent = cur.parent().unwrap_or_else(|| Path::new("/"));
                    cur = parent.join(target);
                }
            }
            Err(_) => break,
        }
    }
    let name = cur
        .file_name()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "not found"))?;
    let parent = cur.parent().unwrap_or_else(|| Path::new("/"));
    let real_parent = fs::canonicalize(parent)?;
    Ok((real_parent.join(name), false))
}

pub fn run_readlink(args: &[OsString]) -> ExitCode {
    let mut canonical = false;
    let mut no_newline = false;
    let mut files: Vec<&Path> = Vec::new();
    let mut parsing_opts = true;

    for arg in args {
        if parsing_opts {
            let b = arg.as_bytes();
            if b == b"--" {
                parsing_opts = false;
                continue;
            }
            if b.len() > 1 && b[0] == b'-' {
                for &ch in &b[1..] {
                    match ch {
                        b'f' => canonical = true,
                        b'n' => no_newline = true,
                        other => {
                            eprintln!("readlink: illegal option -- {}", other as char);
                            return usage_readlink();
                        }
                    }
                }
                continue;
            }
            parsing_opts = false;
        }
        files.push(Path::new(arg));
    }

    if files.is_empty() {
        return ExitCode::SUCCESS;
    }

    let mut rc = ExitCode::SUCCESS;
    for path in files {
        let res = if canonical {
            canonicalize_readlink_f(path)
        } else {
            fs::read_link(path).map(|p| (p, true))
        };
        match res {
            Ok((target, existed)) => {
                if no_newline {
                    print!("{}", target.display());
                } else {
                    println!("{}", target.display());
                }
                if !existed {
                    rc = ExitCode::FAILURE;
                }
            }
            Err(_) => {
                rc = ExitCode::FAILURE;
            }
        }
    }
    rc
}

pub fn run(args: &[OsString]) -> ExitCode {
    init_locale_time();

    let mut follow_links = false;
    let mut no_newline = false;
    let mut quiet = false;
    let mut ls_f = false;
    let mut show_holes = false;
    let mut x_mode = false;
    let mut timefmt_set = false;
    let mut json = false;
    let mut fmt_override: Option<String> = None;
    let mut timefmt = DEFAULT_TIME_FMT.to_string();
    let mut files: Vec<&Path> = Vec::new();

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
                print_help_stat();
                return ExitCode::SUCCESS;
            }
            if b == b"--json" {
                json = true;
                i += 1;
                continue;
            }
            if b.len() > 1 && b[0] == b'-' {
                let mut j = 1;
                while j < b.len() {
                    match b[j] {
                        b'F' => ls_f = true,
                        b'L' => follow_links = true,
                        b'h' => show_holes = true,
                        b'n' => no_newline = true,
                        b'q' => quiet = true,
                        b'l' => fmt_override = Some(LS_FORMAT.to_string()),
                        b'r' => fmt_override = Some(RAW_FORMAT.to_string()),
                        b's' => fmt_override = Some(SHELL_FORMAT.to_string()),
                        b'x' => {
                            x_mode = true;
                            fmt_override = Some(LINUX_FORMAT.to_string());
                        }
                        b'f' => {
                            let val = if j + 1 < b.len() {
                                String::from_utf8_lossy(&b[j + 1..]).into_owned()
                            } else if i + 1 < args.len() {
                                i += 1;
                                args[i].to_string_lossy().into_owned()
                            } else {
                                return usage_stat();
                            };
                            fmt_override = Some(val);
                            break;
                        }
                        b't' => {
                            let val = if j + 1 < b.len() {
                                String::from_utf8_lossy(&b[j + 1..]).into_owned()
                            } else if i + 1 < args.len() {
                                i += 1;
                                args[i].to_string_lossy().into_owned()
                            } else {
                                return usage_stat();
                            };
                            timefmt = val;
                            timefmt_set = true;
                            break;
                        }
                        other => {
                            eprintln!("stat: illegal option -- {}", other as char);
                            return usage_stat();
                        }
                    }
                    j += 1;
                }
                i += 1;
                continue;
            }
            parsing_opts = false;
        }
        files.push(Path::new(&args[i]));
        i += 1;
    }

    if x_mode && !timefmt_set {
        timefmt = "%a %b %e %T %Y".to_string();
    }

    let fmt = match fmt_override {
        Some(f) => f,
        None if ls_f => LSF_FORMAT.to_string(),
        None => DEF_FORMAT.to_string(),
    };

    if files.is_empty() {
        files.push(Path::new("."));
    }

    let mut rc = ExitCode::SUCCESS;
    let mut json_entries = Vec::new();

    for (idx, path) in files.iter().enumerate() {
        let meta = if follow_links {
            fs::metadata(path).or_else(|_| fs::symlink_metadata(path))
        } else {
            fs::symlink_metadata(path)
        };
        match meta {
            Ok(m) => {
                if show_holes {
                    match format_holes(path, m.size()) {
                        Ok(s) => {
                            if no_newline {
                                print!("{s}");
                            } else {
                                println!("{s}");
                            }
                        }
                        Err(e) => {
                            if !quiet {
                                eprintln!("stat: {}: {}", path.display(), e);
                            }
                            rc = ExitCode::FAILURE;
                        }
                    }
                } else if json {
                    json_entries.push(format_stat_json(&m, path));
                } else {
                    let s = format_stat(&m, path, &fmt, &timefmt, idx + 1);
                    if no_newline {
                        print!("{s}");
                    } else {
                        println!("{s}");
                    }
                }
            }
            Err(e) => {
                if !quiet {
                    eprintln!("stat: {}: {}", path.display(), e);
                }
                rc = ExitCode::FAILURE;
            }
        }
    }

    if json {
        if json_entries.len() == 1 {
            println!("{}", json_entries[0]);
        } else {
            println!("[\n  {}\n]", json_entries.join(",\n  "));
        }
    }

    rc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_formatting() {
        assert_eq!(format_mode_str((libc::S_IFREG as u32) | 0o644), "-rw-r--r--");
        assert_eq!(format_mode_str((libc::S_IFDIR as u32) | 0o755), "drwxr-xr-x");
        assert_eq!(format_mode_str((libc::S_IFREG as u32) | 0o4755), "-rwsr-xr-x");
        assert_eq!(format_mode_str((libc::S_IFDIR as u32) | 0o1777), "drwxrwxrwt");
    }
}
