use std::collections::HashMap;
use std::ffi::{CStr, CString, OsString};
use std::fs::{self, Metadata};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use robust_core::{init_locale_time, json_quote, stdout_is_tty};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layout {
    SingleColumn, // -1
    Long,         // -l
    MultiCol,     // -C (vertical)
    Across,       // -x (horizontal)
    Comma,        // -m
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SortBy {
    Name,
    Time,
    Size,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TimeField {
    Mtime,
    Atime, // -u
    Ctime, // -c
    Btime, // -U
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ColorMode {
    Never,
    Auto,
    Always,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NameEscape {
    Raw,      // -w / -v
    Question, // -q
    Octal,    // -B
    CEscape,  // -b
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GroupDirs {
    None,
    First,
    Last,
}

struct Options {
    all: bool,             // -a
    almost_all: bool,      // -A
    no_implicit_a: bool,   // -I
    dir_itself: bool,      // -d
    recursive: bool,       // -R
    follow_links: bool,    // -L
    follow_cmdline: bool,  // -H
    no_follow: bool,       // -P
    layout: Layout,
    show_inode: bool,      // -i
    show_blocks: bool,     // -s
    kilo_blocks: bool,     // -k
    numeric_ids: bool,     // -n
    human: bool,           // -h
    thousands: bool,       // -,
    classify: bool,        // -F
    slash_dirs: bool,      // -p
    full_time: bool,       // -T
    time_fmt: Option<String>, // -D format
    show_flags: bool,      // -o
    time_field: TimeField,
    sort_by: SortBy,
    group_dirs: GroupDirs, // --group-directories=
    reverse: bool,         // -r
    name_escape: NameEscape, // -q / -w / -B / -b / -v
    color: bool,
    json: bool,
}

struct LsEntry {
    name: String,
    path: PathBuf,
    meta: Metadata,
    symlink_target: Option<String>,
}

fn usage() -> ExitCode {
    eprintln!("usage: ls [-ABCFGHILPRSTUWabcdfghiklmnopqrstuvwxy1,] [--color=when] [-D format] [--group-directories=] [file ...]");
    ExitCode::FAILURE
}

fn print_help() {
    println!("usage: ls [-ABCFGHILPRSTUWabcdfghiklmnopqrstuvwxy1,] [--color=when] [-D format] [--group-directories=] [file ...]");
    println!();
    println!("ROBUST extensions:");
    println!("  --json    Output directory listing as JSON");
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
fn format_flags(flags: u64) -> String {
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
        (libc::SF_ARCHIVED as u64, "arch"),
        (libc::SF_IMMUTABLE as u64, "schg"),
        (libc::SF_APPEND as u64, "sappnd"),
        (libc::SF_NOUNLINK as u64, "sunlnk"),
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
fn format_flags(_flags: u64) -> String {
    "-".to_string()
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

fn entry_time(meta: &Metadata, tf: TimeField) -> i64 {
    match tf {
        TimeField::Mtime => meta.mtime(),
        TimeField::Atime => meta.atime(),
        TimeField::Ctime => meta.ctime(),
        TimeField::Btime => get_birthtime(meta),
    }
}

fn term_width() -> usize {
    let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ as _, &mut ws) };
    if rc == 0 && ws.ws_col > 0 {
        ws.ws_col as usize
    } else {
        std::env::var("COLUMNS")
            .ok()
            .and_then(|s| s.parse().ok())
            .filter(|&w| w > 0)
            .unwrap_or(80)
    }
}

fn format_mode_str(mode: u32) -> String {
    let ft = match mode & (libc::S_IFMT as u32) {
        x if x == libc::S_IFDIR as u32 => 'd',
        x if x == libc::S_IFLNK as u32 => 'l',
        x if x == libc::S_IFCHR as u32 => 'c',
        x if x == libc::S_IFBLK as u32 => 'b',
        x if x == libc::S_IFIFO as u32 => 'p',
        x if x == libc::S_IFSOCK as u32 => 's',
        _ => '-',
    };
    let mut s = String::with_capacity(10);
    s.push(ft);
    s.push(if mode & 0o400 != 0 { 'r' } else { '-' });
    s.push(if mode & 0o200 != 0 { 'w' } else { '-' });
    s.push(match (mode & 0o100 != 0, mode & 0o4000 != 0) {
        (true, true) => 's',
        (false, true) => 'S',
        (true, false) => 'x',
        (false, false) => '-',
    });
    s.push(if mode & 0o040 != 0 { 'r' } else { '-' });
    s.push(if mode & 0o020 != 0 { 'w' } else { '-' });
    s.push(match (mode & 0o010 != 0, mode & 0o2000 != 0) {
        (true, true) => 's',
        (false, true) => 'S',
        (true, false) => 'x',
        (false, false) => '-',
    });
    s.push(if mode & 0o004 != 0 { 'r' } else { '-' });
    s.push(if mode & 0o002 != 0 { 'w' } else { '-' });
    s.push(match (mode & 0o001 != 0, mode & 0o1000 != 0) {
        (true, true) => 't',
        (false, true) => 'T',
        (true, false) => 'x',
        (false, false) => '-',
    });
    s
}

fn format_human(bytes: u64) -> String {
    const UNITS: &[&str] = &["B", "K", "M", "G", "T", "P"];
    let mut val = bytes as f64;
    let mut idx = 0;
    while val >= 1024.0 && idx + 1 < UNITS.len() {
        val /= 1024.0;
        idx += 1;
    }
    if idx == 0 {
        format!("{bytes}B")
    } else if val < 10.0 {
        format!("{:.1}{}", val, UNITS[idx])
    } else {
        format!("{:.0}{}", val, UNITS[idx])
    }
}

fn format_thousands(n: u64) -> String {
    let s = n.to_string();
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(b as char);
    }
    out
}

fn format_name(name: &str, mode: NameEscape) -> String {
    match mode {
        NameEscape::Raw => name.to_string(),
        NameEscape::Question => name
            .chars()
            .map(|c| if c.is_control() { '?' } else { c })
            .collect(),
        NameEscape::Octal => {
            let mut out = String::with_capacity(name.len());
            for c in name.chars() {
                if c.is_control() {
                    let mut buf = [0u8; 4];
                    for &b in c.encode_utf8(&mut buf).as_bytes() {
                        out.push_str(&format!("\\{:03o}", b));
                    }
                } else {
                    out.push(c);
                }
            }
            out
        }
        NameEscape::CEscape => {
            let mut out = String::with_capacity(name.len());
            for c in name.chars() {
                match c {
                    '\x07' => out.push_str("\\a"),
                    '\x08' => out.push_str("\\b"),
                    '\x0c' => out.push_str("\\f"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    '\x0b' => out.push_str("\\v"),
                    c if c.is_control() => {
                        let mut buf = [0u8; 4];
                        for &b in c.encode_utf8(&mut buf).as_bytes() {
                            out.push_str(&format!("\\{:03o}", b));
                        }
                    }
                    _ => out.push(c),
                }
            }
            out
        }
    }
}

fn format_time(sec: i64, now_sec: i64, full_time: bool, custom_fmt: Option<&str>) -> String {
    let t = sec as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
        return sec.to_string();
    }
    let six_months = 180 * 86400;
    let fmt = if let Some(cf) = custom_fmt {
        cf
    } else if full_time {
        "%b %e %T %Y"
    } else if (now_sec - sec).abs() > six_months {
        "%b %e  %Y"
    } else {
        "%b %e %H:%M"
    };
    let Ok(c_fmt) = CString::new(fmt) else {
        return sec.to_string();
    };
    let mut buf = [0u8; 128];
    let n = unsafe {
        libc::strftime(
            buf.as_mut_ptr() as *mut libc::c_char,
            buf.len(),
            c_fmt.as_ptr(),
            &tm,
        )
    };
    String::from_utf8_lossy(&buf[..n]).into_owned()
}

fn uid_name(uid: u32, numeric: bool, cache: &mut HashMap<u32, String>) -> String {
    if numeric {
        return uid.to_string();
    }
    if let Some(s) = cache.get(&uid) {
        return s.clone();
    }
    let name = unsafe {
        let pw = libc::getpwuid(uid as libc::uid_t);
        if !pw.is_null() && !(*pw).pw_name.is_null() {
            CStr::from_ptr((*pw).pw_name).to_string_lossy().into_owned()
        } else {
            uid.to_string()
        }
    };
    cache.insert(uid, name.clone());
    name
}

fn gid_name(gid: u32, numeric: bool, cache: &mut HashMap<u32, String>) -> String {
    if numeric {
        return gid.to_string();
    }
    if let Some(s) = cache.get(&gid) {
        return s.clone();
    }
    let name = unsafe {
        let gr = libc::getgrgid(gid as libc::gid_t);
        if !gr.is_null() && !(*gr).gr_name.is_null() {
            CStr::from_ptr((*gr).gr_name).to_string_lossy().into_owned()
        } else {
            gid.to_string()
        }
    };
    cache.insert(gid, name.clone());
    name
}

fn indicator(meta: &Metadata, opts: &Options) -> &'static str {
    let ft = meta.file_type();
    if opts.classify {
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
    } else if opts.slash_dirs && ft.is_dir() {
        "/"
    } else {
        ""
    }
}

fn colorize(name: &str, meta: &Metadata, enabled: bool) -> String {
    if !enabled {
        return name.to_string();
    }
    let ft = meta.file_type();
    let code = if ft.is_dir() {
        "1;34" // bold blue
    } else if ft.is_symlink() {
        "35" // magenta
    } else if ft.is_socket() {
        "32" // green
    } else if ft.is_fifo() {
        "33" // yellow
    } else if ft.is_block_device() || ft.is_char_device() {
        "1;33"
    } else if ft.is_file() && (meta.mode() & 0o111 != 0) {
        "31" // red (BSD executable color)
    } else {
        return name.to_string();
    };
    format!("\x1b[{code}m{name}\x1b[0m")
}

fn filetype_label(meta: &Metadata) -> &'static str {
    let ft = meta.file_type();
    if ft.is_dir() {
        "directory"
    } else if ft.is_symlink() {
        "symlink"
    } else if ft.is_fifo() {
        "fifo"
    } else if ft.is_socket() {
        "socket"
    } else if ft.is_block_device() {
        "block"
    } else if ft.is_char_device() {
        "char"
    } else {
        "file"
    }
}

fn sort_entries(entries: &mut [LsEntry], opts: &Options) {
    if opts.sort_by == SortBy::None {
        return;
    }
    entries.sort_by(|a, b| {
        let dir_ord = match opts.group_dirs {
            GroupDirs::None => std::cmp::Ordering::Equal,
            GroupDirs::First => b.meta.is_dir().cmp(&a.meta.is_dir()),
            GroupDirs::Last => a.meta.is_dir().cmp(&b.meta.is_dir()),
        };
        if dir_ord != std::cmp::Ordering::Equal {
            return dir_ord;
        }
        let ord = match opts.sort_by {
            SortBy::None => std::cmp::Ordering::Equal,
            SortBy::Name => a.name.cmp(&b.name),
            SortBy::Size => b
                .meta
                .size()
                .cmp(&a.meta.size())
                .then_with(|| a.name.cmp(&b.name)),
            SortBy::Time => entry_time(&b.meta, opts.time_field)
                .cmp(&entry_time(&a.meta, opts.time_field))
                .then_with(|| a.name.cmp(&b.name)),
        };
        if opts.reverse { ord.reverse() } else { ord }
    });
}

fn display_entries(
    entries: &[LsEntry],
    show_total: bool,
    opts: &Options,
    now_sec: i64,
    uid_cache: &mut HashMap<u32, String>,
    gid_cache: &mut HashMap<u32, String>,
    json_out: &mut Vec<String>,
) {
    if opts.json {
        for e in entries {
            let user = uid_name(e.meta.uid(), false, uid_cache);
            let group = gid_name(e.meta.gid(), false, gid_cache);
            let flags_s = format_flags(get_flags(&e.meta));
            let sym_json = match &e.symlink_target {
                Some(t) => json_quote(t),
                None => "null".to_string(),
            };
            json_out.push(format!(
                "  {{\"name\":{},\"path\":{},\"type\":{},\"mode\":{},\"mode_str\":{},\"nlink\":{},\"uid\":{},\"user\":{},\"gid\":{},\"group\":{},\"size\":{},\"blocks\":{},\"ino\":{},\"mtime\":{},\"flags\":{},\"symlink_target\":{}}}",
                json_quote(&e.name),
                json_quote(&e.path.to_string_lossy()),
                json_quote(filetype_label(&e.meta)),
                e.meta.mode(),
                json_quote(&format_mode_str(e.meta.mode())),
                e.meta.nlink(),
                e.meta.uid(),
                json_quote(&user),
                e.meta.gid(),
                json_quote(&group),
                e.meta.size(),
                e.meta.blocks(),
                e.meta.ino(),
                entry_time(&e.meta, opts.time_field),
                json_quote(&flags_s),
                sym_json
            ));
        }
        return;
    }

    if entries.is_empty() {
        return;
    }

    if opts.layout == Layout::Long {
        if show_total {
            let total_blocks: u64 = entries.iter().map(|e| e.meta.blocks()).sum();
            let disp = if opts.kilo_blocks {
                total_blocks.div_ceil(2)
            } else {
                total_blocks
            };
            println!("total {disp}");
        }
        let mut rows = Vec::with_capacity(entries.len());
        let mut w_ino = 0;
        let mut w_blk = 0;
        let mut w_nlink = 0;
        let mut w_user = 0;
        let mut w_group = 0;
        let mut w_flags = 0;
        let mut w_size = 0;

        for e in entries {
            let ino_s = e.meta.ino().to_string();
            let blk_s = if opts.kilo_blocks {
                e.meta.blocks().div_ceil(2).to_string()
            } else {
                e.meta.blocks().to_string()
            };
            let mode_s = format_mode_str(e.meta.mode());
            let nlink_s = e.meta.nlink().to_string();
            let user_s = uid_name(e.meta.uid(), opts.numeric_ids, uid_cache);
            let group_s = gid_name(e.meta.gid(), opts.numeric_ids, gid_cache);
            let flags_s = if opts.show_flags {
                format_flags(get_flags(&e.meta))
            } else {
                String::new()
            };
            let size_s = if opts.human {
                format_human(e.meta.size())
            } else if opts.thousands {
                format_thousands(e.meta.size())
            } else {
                e.meta.size().to_string()
            };
            let time_s = format_time(
                entry_time(&e.meta, opts.time_field),
                now_sec,
                opts.full_time,
                opts.time_fmt.as_deref(),
            );

            w_ino = w_ino.max(ino_s.len());
            w_blk = w_blk.max(blk_s.len());
            w_nlink = w_nlink.max(nlink_s.len());
            w_user = w_user.max(user_s.len());
            w_group = w_group.max(group_s.len());
            w_flags = w_flags.max(flags_s.len());
            w_size = w_size.max(size_s.len());

            rows.push((e, ino_s, blk_s, mode_s, nlink_s, user_s, group_s, flags_s, size_s, time_s));
        }

        for (e, ino_s, blk_s, mode_s, nlink_s, user_s, group_s, flags_s, size_s, time_s) in rows {
            let mut line = String::new();
            if opts.show_inode {
                line.push_str(&format!("{ino_s:>w_ino$} "));
            }
            if opts.show_blocks {
                line.push_str(&format!("{blk_s:>w_blk$} "));
            }
            line.push_str(&format!(
                "{mode_s} {nlink_s:>w_nlink$} {user_s:<w_user$}  {group_s:<w_group$}  "
            ));
            if opts.show_flags {
                line.push_str(&format!("{flags_s:<w_flags$} "));
            }
            let disp_name = format_name(&e.name, opts.name_escape);
            let colored = colorize(&disp_name, &e.meta, opts.color);
            let ind = indicator(&e.meta, opts);
            line.push_str(&format!("{size_s:>w_size$} {time_s} {colored}{ind}"));
            if let Some(ref target) = e.symlink_target {
                line.push_str(&format!(" -> {target}"));
            }
            println!("{line}");
        }
        return;
    }

    let labels: Vec<(String, usize)> = entries
        .iter()
        .map(|e| {
            let mut pre = String::new();
            if opts.show_inode {
                pre.push_str(&format!("{} ", e.meta.ino()));
            }
            if opts.show_blocks {
                let blk = if opts.kilo_blocks {
                    e.meta.blocks().div_ceil(2)
                } else {
                    e.meta.blocks()
                };
                pre.push_str(&format!("{blk} "));
            }
            let disp_name = format_name(&e.name, opts.name_escape);
            let ind = indicator(&e.meta, opts);
            let plain_len = pre.len() + disp_name.chars().count() + ind.len();
            let rendered = format!("{pre}{}{ind}", colorize(&disp_name, &e.meta, opts.color));
            (rendered, plain_len)
        })
        .collect();

    match opts.layout {
        Layout::SingleColumn => {
            for (s, _) in labels {
                println!("{s}");
            }
        }
        Layout::Comma => {
            let joined: Vec<&str> = labels.iter().map(|(s, _)| s.as_str()).collect();
            println!("{}", joined.join(", "));
        }
        Layout::MultiCol | Layout::Across => {
            let width = term_width();
            let max_len = labels.iter().map(|(_, l)| *l).max().unwrap_or(1);
            let col_w = max_len + 2;
            let ncols = (width / col_w).max(1);
            let nrows = labels.len().div_ceil(ncols);

            if opts.layout == Layout::MultiCol {
                for r in 0..nrows {
                    let mut line = String::new();
                    for c in 0..ncols {
                        let idx = c * nrows + r;
                        if idx < labels.len() {
                            let (ref s, plen) = labels[idx];
                            line.push_str(s);
                            if c + 1 < ncols && (c + 1) * nrows + r < labels.len() {
                                let pad = col_w.saturating_sub(plen);
                                line.push_str(&" ".repeat(pad));
                            }
                        }
                    }
                    println!("{line}");
                }
            } else {
                for chunk in labels.chunks(ncols) {
                    let mut line = String::new();
                    for (c, (s, plen)) in chunk.iter().enumerate() {
                        line.push_str(s);
                        if c + 1 < chunk.len() {
                            let pad = col_w.saturating_sub(*plen);
                            line.push_str(&" ".repeat(pad));
                        }
                    }
                    println!("{line}");
                }
            }
        }
        Layout::Long => unreachable!(),
    }
}

fn read_dir_entries(dir: &Path, opts: &Options) -> Result<Vec<LsEntry>, std::io::Error> {
    let mut out = Vec::new();
    if opts.all {
        for special in [".", ".."] {
            let p = dir.join(special);
            if let Ok(m) = fs::symlink_metadata(&p) {
                out.push(LsEntry {
                    name: special.to_string(),
                    path: p,
                    meta: m,
                    symlink_target: None,
                });
            }
        }
    }
    for ent in fs::read_dir(dir)? {
        let ent = ent?;
        let name = ent.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') && !opts.all && !opts.almost_all {
            continue;
        }
        let path = ent.path();
        let meta = if opts.follow_links {
            fs::metadata(&path).or_else(|_| fs::symlink_metadata(&path))
        } else {
            fs::symlink_metadata(&path)
        };
        let Ok(meta) = meta else { continue };
        let symlink_target = if meta.file_type().is_symlink() {
            fs::read_link(&path)
                .ok()
                .map(|t| t.to_string_lossy().into_owned())
        } else {
            None
        };
        out.push(LsEntry {
            name,
            path,
            meta,
            symlink_target,
        });
    }
    sort_entries(&mut out, opts);
    Ok(out)
}

fn list_dir_recursive(
    dir: &Path,
    print_header: bool,
    first_section: &mut bool,
    opts: &Options,
    now_sec: i64,
    uid_cache: &mut HashMap<u32, String>,
    gid_cache: &mut HashMap<u32, String>,
    json_out: &mut Vec<String>,
    had_err: &mut bool,
) {
    let entries = match read_dir_entries(dir, opts) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("ls: {}: {e}", dir.display());
            *had_err = true;
            return;
        }
    };

    if !opts.json {
        if print_header {
            if !*first_section {
                println!();
            }
            println!("{}:", dir.display());
        }
        *first_section = false;
    }

    display_entries(&entries, true, opts, now_sec, uid_cache, gid_cache, json_out);

    if opts.recursive {
        for e in &entries {
            if e.meta.is_dir() && e.name != "." && e.name != ".." {
                list_dir_recursive(
                    &e.path,
                    true,
                    first_section,
                    opts,
                    now_sec,
                    uid_cache,
                    gid_cache,
                    json_out,
                    had_err,
                );
            }
        }
    }
}

pub fn run(args: &[OsString]) -> ExitCode {
    init_locale_time();

    let is_tty = stdout_is_tty();
    let clicolor = std::env::var("CLICOLOR").is_ok();
    let mut color_mode = if clicolor {
        ColorMode::Auto
    } else {
        ColorMode::Never
    };

    let mut opts = Options {
        all: false,
        almost_all: false,
        no_implicit_a: false,
        dir_itself: false,
        recursive: false,
        follow_links: false,
        follow_cmdline: false,
        no_follow: false,
        layout: if is_tty {
            Layout::MultiCol
        } else {
            Layout::SingleColumn
        },
        show_inode: false,
        show_blocks: false,
        kilo_blocks: false,
        numeric_ids: false,
        human: false,
        thousands: false,
        classify: false,
        slash_dirs: false,
        full_time: false,
        time_fmt: None,
        show_flags: false,
        time_field: TimeField::Mtime,
        sort_by: SortBy::Name,
        group_dirs: GroupDirs::None,
        reverse: false,
        name_escape: if is_tty {
            NameEscape::Question
        } else {
            NameEscape::Raw
        },
        color: false,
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
            if let Some(s) = args[i].to_str() {
                if s == "--color" || s == "--color=auto" {
                    color_mode = ColorMode::Auto;
                    i += 1;
                    continue;
                }
                if s == "--color=always" {
                    color_mode = ColorMode::Always;
                    i += 1;
                    continue;
                }
                if s == "--color=never" {
                    color_mode = ColorMode::Never;
                    i += 1;
                    continue;
                }
                if s == "--group-directories-first" || s == "--group-directories=first" {
                    opts.group_dirs = GroupDirs::First;
                    i += 1;
                    continue;
                }
                if s == "--group-directories=last" {
                    opts.group_dirs = GroupDirs::Last;
                    i += 1;
                    continue;
                }
                if s == "--group-directories=none" {
                    opts.group_dirs = GroupDirs::None;
                    i += 1;
                    continue;
                }
                if s.starts_with("--") {
                    eprintln!("ls: unrecognized option `{s}'");
                    return usage();
                }
            }
            if b.len() > 1 && b[0] == b'-' {
                let mut j = 1;
                while j < b.len() {
                    match b[j] {
                        b'a' => opts.all = true,
                        b'A' => opts.almost_all = true,
                        b'I' => opts.no_implicit_a = true,
                        b'd' => opts.dir_itself = true,
                        b'R' => opts.recursive = true,
                        b'L' => {
                            opts.follow_links = true;
                            opts.no_follow = false;
                        }
                        b'H' => {
                            opts.follow_cmdline = true;
                            opts.no_follow = false;
                        }
                        b'P' => {
                            opts.follow_links = false;
                            opts.follow_cmdline = false;
                            opts.no_follow = true;
                        }
                        b'l' => opts.layout = Layout::Long,
                        b'1' => opts.layout = Layout::SingleColumn,
                        b'C' => opts.layout = Layout::MultiCol,
                        b'x' | b'y' => opts.layout = Layout::Across,
                        b'm' => opts.layout = Layout::Comma,
                        b'i' => opts.show_inode = true,
                        b's' => opts.show_blocks = true,
                        b'k' => opts.kilo_blocks = true,
                        b'n' => {
                            opts.numeric_ids = true;
                            opts.layout = Layout::Long;
                        }
                        b'g' => {} // BSD compatibility no-op
                        b'h' => opts.human = true,
                        b',' => opts.thousands = true,
                        b'F' => opts.classify = true,
                        b'p' => opts.slash_dirs = true,
                        b'T' => opts.full_time = true,
                        b'D' => {
                            let fmt = if j + 1 < b.len() {
                                String::from_utf8_lossy(&b[j + 1..]).into_owned()
                            } else {
                                i += 1;
                                if i >= args.len() {
                                    return usage();
                                }
                                args[i].to_string_lossy().into_owned()
                            };
                            opts.time_fmt = Some(fmt);
                            break;
                        }
                        b'o' => opts.show_flags = true,
                        b'c' => opts.time_field = TimeField::Ctime,
                        b'u' => opts.time_field = TimeField::Atime,
                        b'U' => opts.time_field = TimeField::Btime,
                        b't' => opts.sort_by = SortBy::Time,
                        b'S' => opts.sort_by = SortBy::Size,
                        b'r' => opts.reverse = true,
                        b'f' => {
                            opts.sort_by = SortBy::None;
                            opts.all = true;
                        }
                        b'G' => color_mode = ColorMode::Auto,
                        b'q' => opts.name_escape = NameEscape::Question,
                        b'w' | b'v' => opts.name_escape = NameEscape::Raw,
                        b'B' => opts.name_escape = NameEscape::Octal,
                        b'b' => opts.name_escape = NameEscape::CEscape,
                        other => {
                            eprintln!("ls: illegal option -- {}", other as char);
                            return usage();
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

    if !opts.no_implicit_a && unsafe { libc::geteuid() } == 0 {
        opts.almost_all = true;
    }

    opts.color = match color_mode {
        ColorMode::Always => true,
        ColorMode::Never => false,
        ColorMode::Auto => is_tty,
    };

    if targets.is_empty() {
        targets.push(PathBuf::from("."));
    }

    let now_sec = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    let mut uid_cache = HashMap::new();
    let mut gid_cache = HashMap::new();
    let mut json_out = Vec::new();
    let mut had_err = false;

    let mut file_entries = Vec::new();
    let mut dir_targets = Vec::new();

    for path in &targets {
        let follow = !opts.no_follow
            && (opts.follow_links
                || opts.follow_cmdline
                || (!opts.dir_itself && opts.layout != Layout::Long));
        let meta = if follow {
            fs::metadata(path).or_else(|_| fs::symlink_metadata(path))
        } else {
            fs::symlink_metadata(path)
        };
        match meta {
            Ok(m) => {
                if m.is_dir() && !opts.dir_itself {
                    dir_targets.push(path.clone());
                } else {
                    let symlink_target = if m.file_type().is_symlink() {
                        fs::read_link(path)
                            .ok()
                            .map(|t| t.to_string_lossy().into_owned())
                    } else {
                        None
                    };
                    file_entries.push(LsEntry {
                        name: path.to_string_lossy().into_owned(),
                        path: path.clone(),
                        meta: m,
                        symlink_target,
                    });
                }
            }
            Err(e) => {
                eprintln!("ls: {}: {e}", path.display());
                had_err = true;
            }
        }
    }

    sort_entries(&mut file_entries, &opts);
    let mut first_section = true;

    if !file_entries.is_empty() {
        display_entries(
            &file_entries,
            false,
            &opts,
            now_sec,
            &mut uid_cache,
            &mut gid_cache,
            &mut json_out,
        );
        first_section = false;
    }

    let multiple = targets.len() > 1 || opts.recursive;
    for dir in &dir_targets {
        list_dir_recursive(
            dir,
            multiple,
            &mut first_section,
            &opts,
            now_sec,
            &mut uid_cache,
            &mut gid_cache,
            &mut json_out,
            &mut had_err,
        );
    }

    if opts.json {
        if json_out.is_empty() {
            println!("[]");
        } else {
            println!("[\n{}\n]", json_out.join(",\n"));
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
    fn mode_and_human_formatting() {
        assert_eq!(format_mode_str((libc::S_IFDIR as u32) | 0o755), "drwxr-xr-x");
        assert_eq!(format_human(1536), "1.5K");
    }
}
