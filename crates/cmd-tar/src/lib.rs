use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, CString, OsString};
use std::fs::{self, File};
use std::io::{self, Cursor, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt, symlink};
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;

use tar::{Archive, Builder, EntryType, Header};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    None,
    Create,  // -c
    Extract, // -x
    List,    // -t
    Append,  // -r
    Update,  // -u
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Compression {
    Auto,
    None,
    Gzip,     // -z
    Bzip2,    // -j
    Xz,       // -J
    Zstd,     // --zstd
    Compress, // -Z
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SymlinkMode {
    NoFollow,       // default
    FollowCli,      // -H
    FollowAll,      // -L / -h
}

#[derive(Debug, Clone)]
enum InputItem {
    Chdir(PathBuf),
    Path(PathBuf),
}

struct Options {
    mode: Mode,
    comp: Compression,
    auto_ext: bool,
    archive_path: Option<PathBuf>,
    verbose: bool,
    keep_old: bool,
    keep_newer: bool,
    unlink_first: bool,
    preserve_perms: bool,
    no_mtime: bool,
    to_stdout: bool,
    no_recursion: bool,
    absolute_paths: bool,
    fast_read: bool,
    ignore_zeros: bool,
    safe_writes: bool,
    numeric_owner: bool,
    null_sep: bool,
    symlink_mode: SymlinkMode,
    strip_components: usize,
    block_factor: Option<usize>,
    excludes: Vec<String>,
    exclude_vcs: bool,
    newer_than: Option<i64>,
    older_than: Option<i64>,
    override_uid: Option<u64>,
    override_uname: Option<String>,
    override_gid: Option<u64>,
    override_gname: Option<String>,
    override_mtime: Option<u64>,
    used_files_from: bool,
    items: Vec<InputItem>,
    initial_chdir: Option<PathBuf>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            mode: Mode::None,
            comp: Compression::Auto,
            auto_ext: false,
            archive_path: None,
            verbose: false,
            keep_old: false,
            keep_newer: false,
            unlink_first: false,
            preserve_perms: false,
            no_mtime: false,
            to_stdout: false,
            no_recursion: false,
            absolute_paths: false,
            fast_read: false,
            ignore_zeros: false,
            safe_writes: false,
            numeric_owner: false,
            null_sep: false,
            symlink_mode: SymlinkMode::NoFollow,
            strip_components: 0,
            block_factor: None,
            excludes: Vec::new(),
            exclude_vcs: false,
            newer_than: None,
            older_than: None,
            override_uid: None,
            override_uname: None,
            override_gid: None,
            override_gname: None,
            override_mtime: None,
            used_files_from: false,
            items: Vec::new(),
            initial_chdir: None,
        }
    }
}

fn print_help() {
    println!("tar (ROBUST): manipulate archive files");
    println!("First option must be a mode specifier:");
    println!("  -c Create  -r Add/Replace  -t List  -u Update  -x Extract");
    println!("Common Options:");
    println!("  -b #  Use # 512-byte records per I/O block");
    println!("  -f <filename>  Location of archive (use - for stdin/stdout)");
    println!("  -v    Verbose");
    println!("Create: tar -c [options] [<file> | <dir> | -C <dir>]");
    println!("  -z, -j, -J, -Z, --zstd  Compress archive with gzip/bzip2/xz/compress/zstd");
    println!("  -a, --auto-compress     Select compression from archive extension");
    println!("  -n, --no-recursion      Do not recurse into directories");
    println!("  -H, -L/-h               Follow command-line / all symlinks");
    println!("  -P, --absolute-paths    Preserve leading '/'");
    println!("  --exclude <pattern>     Skip files that match pattern");
    println!("  -X <file>               Read exclude patterns from file");
    println!("  -T <file>               Read file list from file");
    println!("  -C <dir>                Change to <dir> before processing remaining files");
    println!("Extract: tar -x [options] [<patterns>]");
    println!("  -k    Keep (don't overwrite) existing files");
    println!("  -m    Don't restore modification times");
    println!("  -O    Write entries to stdout, don't restore to disk");
    println!("  -p    Restore permissions");
    println!("  -q    Stop after first match of each pattern");
    println!("  -U    Unlink existing files before extracting");
    println!("  --strip-components=N    Strip N leading path components");
    println!("  --help                  Display this help and exit");
    println!("  --version               Display version information and exit");
}

fn usage() -> ExitCode {
    eprintln!(
        "usage: tar [-c | -r | -t | -u | -x] [-aHhjJkLmnOpqUvzZ] [-b blocks] [-C dir] [-f archive] [-T file] [-X file] [--zstd] [--strip-components=N] [file ...]"
    );
    ExitCode::FAILURE
}

fn detect_compression_from_ext(path: &Path) -> Compression {
    let s = path.to_string_lossy();
    if s.ends_with(".tar.gz") || s.ends_with(".tgz") || s.ends_with(".gz") {
        Compression::Gzip
    } else if s.ends_with(".tar.bz2")
        || s.ends_with(".tbz2")
        || s.ends_with(".tbz")
        || s.ends_with(".bz2")
    {
        Compression::Bzip2
    } else if s.ends_with(".tar.xz") || s.ends_with(".txz") || s.ends_with(".xz") {
        Compression::Xz
    } else if s.ends_with(".tar.zst") || s.ends_with(".tzst") || s.ends_with(".zst") {
        Compression::Zstd
    } else if s.ends_with(".tar.Z") || s.ends_with(".taz") || s.ends_with(".Z") {
        Compression::Compress
    } else {
        Compression::None
    }
}

fn detect_compression_from_magic(bytes: &[u8]) -> Compression {
    if bytes.len() >= 2 && bytes[0] == 0x1f && bytes[1] == 0x8b {
        Compression::Gzip
    } else if bytes.len() >= 2 && bytes[0] == 0x1f && bytes[1] == 0x9d {
        Compression::Compress
    } else if bytes.len() >= 3 && &bytes[0..3] == b"BZh" {
        Compression::Bzip2
    } else if bytes.len() >= 6 && bytes[0..6] == [0xfd, 0x37, 0x7a, 0x58, 0x5a, 0x00] {
        Compression::Xz
    } else if bytes.len() >= 4 && bytes[0..4] == [0x28, 0xb5, 0x2f, 0xfd] {
        Compression::Zstd
    } else {
        Compression::None
    }
}

fn decompress_to_vec(raw: Vec<u8>, comp: Compression) -> Result<Vec<u8>, String> {
    let actual = if comp == Compression::Auto {
        detect_compression_from_magic(&raw)
    } else {
        comp
    };
    let mut out = Vec::new();
    match actual {
        Compression::None | Compression::Auto => return Ok(raw),
        Compression::Gzip => {
            cmd_gzip::decompress_stream(Cursor::new(raw), &mut out).map_err(|e| e.to_string())?;
        }
        Compression::Bzip2 => {
            cmd_bzip2::decompress_stream(Cursor::new(raw), &mut out).map_err(|e| e.to_string())?;
        }
        Compression::Xz => {
            cmd_xz::decompress_stream(Cursor::new(raw), &mut out)?;
        }
        Compression::Zstd => {
            cmd_zstd::decompress_stream(Cursor::new(raw), &mut out)?;
        }
        Compression::Compress => {
            return cmd_compress::lzw_decompress(&raw);
        }
    }
    Ok(out)
}

fn compress_from_slice(tar_bytes: &[u8], comp: Compression) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    match comp {
        Compression::None | Compression::Auto => return Ok(tar_bytes.to_vec()),
        Compression::Gzip => {
            cmd_gzip::compress_stream(Cursor::new(tar_bytes), &mut out, 6)
                .map_err(|e| e.to_string())?;
        }
        Compression::Bzip2 => {
            cmd_bzip2::compress_stream(Cursor::new(tar_bytes), &mut out, 9)
                .map_err(|e| e.to_string())?;
        }
        Compression::Xz => {
            cmd_xz::compress_stream(Cursor::new(tar_bytes), &mut out)?;
        }
        Compression::Zstd => {
            cmd_zstd::compress_stream(Cursor::new(tar_bytes), &mut out)?;
        }
        Compression::Compress => {
            return Ok(cmd_compress::lzw_compress(tar_bytes, 16));
        }
    }
    Ok(out)
}

/// Simple glob matcher (*, ?, [...]).
fn glob_match(pat: &str, text: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let t: Vec<char> = text.chars().collect();
    glob_match_slice(&p, &t)
}

fn glob_match_slice(p: &[char], t: &[char]) -> bool {
    let (mut pi, mut ti) = (0, 0);
    let mut star_p: Option<usize> = None;
    let mut star_t: usize = 0;

    while ti < t.len() {
        if pi < p.len() && p[pi] == '?' {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_p = Some(pi);
            star_t = ti;
            pi += 1;
        } else if pi < p.len() && p[pi] == '[' {
            if let Some((matched, next_p)) = match_bracket(&p[pi..], t[ti]) {
                if matched {
                    pi += next_p;
                    ti += 1;
                    continue;
                }
            }
            if let Some(sp) = star_p {
                pi = sp + 1;
                star_t += 1;
                ti = star_t;
            } else {
                return false;
            }
        } else if pi < p.len() && p[pi] == '\\' && pi + 1 < p.len() && p[pi + 1] == t[ti] {
            pi += 2;
            ti += 1;
        } else if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if let Some(sp) = star_p {
            pi = sp + 1;
            star_t += 1;
            ti = star_t;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn match_bracket(p: &[char], ch: char) -> Option<(bool, usize)> {
    let mut i = 1;
    if i >= p.len() {
        return None;
    }
    let neg = if p[i] == '!' || p[i] == '^' {
        i += 1;
        true
    } else {
        false
    };
    let mut matched = false;
    let start = i;
    while i < p.len() {
        if p[i] == ']' && i > start {
            return Some((if neg { !matched } else { matched }, i + 1));
        }
        if i + 2 < p.len() && p[i + 1] == '-' && p[i + 2] != ']' {
            if ch >= p[i] && ch <= p[i + 2] {
                matched = true;
            }
            i += 3;
        } else {
            if ch == p[i] {
                matched = true;
            }
            i += 1;
        }
    }
    None
}

fn normalize_member_name(s: &str) -> &str {
    let s = s.strip_prefix("./").unwrap_or(s);
    s.trim_end_matches('/')
}

fn is_vcs_entry(path: &Path) -> bool {
    const VCS_NAMES: &[&str] = &[
        "CVS",
        "RCS",
        "SCCS",
        ".git",
        ".gitignore",
        ".gitmodules",
        ".gitattributes",
        ".cvsignore",
        ".svn",
        ".arch-ids",
        "{arch}",
        "=RELEASE-ID",
        "=meta-update",
        "=update",
        ".bzr",
        ".bzrignore",
        ".bzrtags",
        ".hg",
        ".hgignore",
        ".hgrags",
        ".hgtags",
        "_darcs",
    ];
    for comp in path.components() {
        if let Component::Normal(os) = comp {
            if let Some(name) = os.to_str() {
                if VCS_NAMES.contains(&name) {
                    return true;
                }
            }
        }
    }
    false
}

fn is_excluded(path: &Path, opts: &Options) -> bool {
    if opts.exclude_vcs && is_vcs_entry(path) {
        return true;
    }
    if opts.excludes.is_empty() {
        return false;
    }
    let full = path.to_string_lossy();
    let norm = normalize_member_name(&full);
    let components: Vec<&str> = norm.split('/').filter(|c| !c.is_empty()).collect();
    for pat in &opts.excludes {
        let pnorm = normalize_member_name(pat);
        if glob_match(pnorm, norm) || glob_match(pat, &full) {
            return true;
        }
        // Match against any component or suffix subpath
        for start in 0..components.len() {
            let sub = components[start..].join("/");
            if glob_match(pnorm, &sub) {
                return true;
            }
            if !pnorm.contains('/') && glob_match(pnorm, components[start]) {
                return true;
            }
        }
    }
    false
}

fn matches_pattern(pat: &str, entry_path: &str, no_recursion: bool) -> bool {
    let p = normalize_member_name(pat);
    let e = normalize_member_name(entry_path);
    if glob_match(p, e) {
        return true;
    }
    if !no_recursion && !p.is_empty() && e.starts_with(p) && e.as_bytes().get(p.len()) == Some(&b'/') {
        return true;
    }
    false
}

fn strip_leading_components(path: &Path, count: usize) -> Option<PathBuf> {
    if count == 0 {
        return Some(path.to_path_buf());
    }
    let mut comps = path.components().filter(|c| !matches!(c, Component::CurDir));
    for _ in 0..count {
        comps.next()?;
    }
    let rel: PathBuf = comps.collect();
    if rel.as_os_str().is_empty() {
        None
    } else {
        Some(rel)
    }
}

fn clean_archive_path(path: &Path, absolute_paths: bool, warned_leading_slash: &mut bool) -> PathBuf {
    if absolute_paths {
        return path.to_path_buf();
    }
    let s = path.to_string_lossy();
    if s.starts_with('/') {
        if !*warned_leading_slash {
            eprintln!("tar: Removing leading '/' from member names");
            *warned_leading_slash = true;
        }
        let stripped = s.trim_start_matches('/');
        if stripped.is_empty() {
            return PathBuf::from(".");
        }
        return PathBuf::from(stripped);
    }
    path.to_path_buf()
}

fn safe_rel_path(path: &Path, absolute_paths: bool, warned_leading_slash: &mut bool) -> PathBuf {
    if absolute_paths {
        return path.to_path_buf();
    }
    let s = path.to_string_lossy();
    if s.starts_with('/') && !*warned_leading_slash {
        eprintln!("tar: Removing leading '/' from member names");
        *warned_leading_slash = true;
    }
    path.components()
        .filter(|c| matches!(c, Component::Normal(_)))
        .collect()
}

fn lookup_uname(uid: u32) -> Option<String> {
    unsafe {
        let pw = libc::getpwuid(uid as libc::uid_t);
        if pw.is_null() || (*pw).pw_name.is_null() {
            None
        } else {
            CStr::from_ptr((*pw).pw_name)
                .to_str()
                .ok()
                .map(|s| s.to_string())
        }
    }
}

fn lookup_gname(gid: u32) -> Option<String> {
    unsafe {
        let gr = libc::getgrgid(gid as libc::gid_t);
        if gr.is_null() || (*gr).gr_name.is_null() {
            None
        } else {
            CStr::from_ptr((*gr).gr_name)
                .to_str()
                .ok()
                .map(|s| s.to_string())
        }
    }
}

fn format_mode_str(entry_type: EntryType, mode: u32) -> String {
    let ft = match entry_type {
        EntryType::Directory => 'd',
        EntryType::Symlink => 'l',
        EntryType::Link => 'h',
        EntryType::Char => 'c',
        EntryType::Block => 'b',
        EntryType::Fifo => 'p',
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

fn format_list_time(mtime: u64) -> String {
    let secs = mtime as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let res = unsafe { libc::localtime_r(&secs, &mut tm) };
    if res.is_null() {
        return "Jan  1 00:00".to_string();
    }
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let mon = MONTHS.get(tm.tm_mon as usize).copied().unwrap_or("Jan");
    format!(
        "{mon} {:2} {:02}:{:02}",
        tm.tm_mday, tm.tm_hour, tm.tm_min
    )
}

fn set_mtime_unix(path: &Path, secs: i64) {
    if let Ok(cpath) = CString::new(path.as_os_str().as_bytes()) {
        let times = [
            libc::timespec {
                tv_sec: secs as libc::time_t,
                tv_nsec: 0,
            },
            libc::timespec {
                tv_sec: secs as libc::time_t,
                tv_nsec: 0,
            },
        ];
        unsafe {
            libc::utimensat(libc::AT_FDCWD, cpath.as_ptr(), times.as_ptr(), libc::AT_SYMLINK_NOFOLLOW);
        }
    }
}

fn current_umask() -> u32 {
    unsafe {
        let m = libc::umask(0);
        libc::umask(m);
        m as u32
    }
}

fn build_header_from_meta(
    meta: &fs::Metadata,
    entry_type: EntryType,
    size: u64,
    opts: &Options,
) -> Header {
    let mut header = Header::new_ustar();
    header.set_entry_type(entry_type);
    header.set_size(size);
    header.set_mode(meta.mode() & 0o7777);
    let uid = opts.override_uid.unwrap_or(meta.uid() as u64);
    let gid = opts.override_gid.unwrap_or(meta.gid() as u64);
    header.set_uid(uid);
    header.set_gid(gid);
    let mtime = opts.override_mtime.unwrap_or(meta.mtime().max(0) as u64);
    header.set_mtime(mtime);
    if !opts.numeric_owner {
        if let Some(ref uname) = opts.override_uname {
            let _ = header.set_username(uname);
        } else if let Some(u) = lookup_uname(uid as u32) {
            let _ = header.set_username(&u);
        }
        if let Some(ref gname) = opts.override_gname {
            let _ = header.set_groupname(gname);
        } else if let Some(g) = lookup_gname(gid as u32) {
            let _ = header.set_groupname(&g);
        }
    }
    header
}

fn append_path_to_builder(
    builder: &mut Builder<Vec<u8>>,
    src: &Path,
    is_cli_arg: bool,
    opts: &Options,
    seen_inodes: &mut HashMap<(u64, u64), PathBuf>,
    warned_leading_slash: &mut bool,
    existing_mtimes: Option<&HashMap<String, u64>>,
) -> Result<(), String> {
    let follow = match opts.symlink_mode {
        SymlinkMode::FollowAll => true,
        SymlinkMode::FollowCli => is_cli_arg,
        SymlinkMode::NoFollow => false,
    };
    let meta = if follow {
        fs::metadata(src).or_else(|_| fs::symlink_metadata(src))
    } else {
        fs::symlink_metadata(src)
    }
    .map_err(|e| format!("{}: {e}", src.display()))?;

    let cleaned = clean_archive_path(src, opts.absolute_paths, warned_leading_slash);
    let archive_path = match strip_leading_components(&cleaned, opts.strip_components) {
        Some(p) => p,
        None => {
            // Even if this directory itself is stripped, still recurse into children!
            if meta.is_dir() && !opts.no_recursion {
                let mut entries: Vec<PathBuf> = fs::read_dir(src)
                    .map_err(|e| format!("{}: {e}", src.display()))?
                    .filter_map(|e| e.ok().map(|de| de.path()))
                    .collect();
                entries.sort();
                for child in entries {
                    append_path_to_builder(
                        builder,
                        &child,
                        false,
                        opts,
                        seen_inodes,
                        warned_leading_slash,
                        existing_mtimes,
                    )?;
                }
            }
            return Ok(());
        }
    };

    if is_excluded(&archive_path, opts) {
        return Ok(());
    }

    // Newer-than / older-than filtering (for non-directories or all entries)
    let mtime_sec = meta.mtime();
    if let Some(nt) = opts.newer_than {
        if !meta.is_dir() && mtime_sec <= nt {
            return Ok(());
        }
    }
    if let Some(ot) = opts.older_than {
        if !meta.is_dir() && mtime_sec >= ot {
            return Ok(());
        }
    }

    // -u (update): skip if already in archive with >= mtime
    if let Some(em) = existing_mtimes {
        let key = normalize_member_name(&archive_path.to_string_lossy()).to_string();
        if let Some(&prev_mtime) = em.get(&key) {
            if !meta.is_dir() && (mtime_sec.max(0) as u64) <= prev_mtime {
                return Ok(());
            }
        }
    }

    let ft = meta.file_type();
    if ft.is_symlink() {
        let target = fs::read_link(src).map_err(|e| format!("{}: {e}", src.display()))?;
        let mut header = build_header_from_meta(&meta, EntryType::Symlink, 0, opts);
        if opts.verbose {
            eprintln!("a {}", archive_path.display());
        }
        builder
            .append_link(&mut header, &archive_path, &target)
            .map_err(|e| format!("{}: {e}", src.display()))?;
        return Ok(());
    }

    if ft.is_dir() {
        let mut header = build_header_from_meta(&meta, EntryType::Directory, 0, opts);
        if opts.verbose {
            eprintln!("a {}", archive_path.display());
        }
        let dir_name = if archive_path.as_os_str() == "." {
            PathBuf::from(".")
        } else {
            archive_path.clone()
        };
        builder
            .append_data(&mut header, &dir_name, io::empty())
            .map_err(|e| format!("{}: {e}", src.display()))?;

        if !opts.no_recursion {
            let mut entries: Vec<PathBuf> = fs::read_dir(src)
                .map_err(|e| format!("{}: {e}", src.display()))?
                .filter_map(|e| e.ok().map(|de| de.path()))
                .collect();
            entries.sort();
            for child in entries {
                append_path_to_builder(
                    builder,
                    &child,
                    false,
                    opts,
                    seen_inodes,
                    warned_leading_slash,
                    existing_mtimes,
                )?;
            }
        }
        return Ok(());
    }

    // Hardlink detection for non-directory files
    if meta.nlink() > 1 {
        let key = (meta.dev(), meta.ino());
        if let Some(first_path) = seen_inodes.get(&key) {
            let mut header = build_header_from_meta(&meta, EntryType::Link, 0, opts);
            if opts.verbose {
                eprintln!("a {}", archive_path.display());
            }
            builder
                .append_link(&mut header, &archive_path, first_path)
                .map_err(|e| format!("{}: {e}", src.display()))?;
            return Ok(());
        }
        seen_inodes.insert(key, archive_path.clone());
    }

    if ft.is_fifo() {
        let mut header = build_header_from_meta(&meta, EntryType::Fifo, 0, opts);
        if opts.verbose {
            eprintln!("a {}", archive_path.display());
        }
        builder
            .append_data(&mut header, &archive_path, io::empty())
            .map_err(|e| format!("{}: {e}", src.display()))?;
        return Ok(());
    }

    // Regular file
    let mut f = File::open(src).map_err(|e| format!("{}: {e}", src.display()))?;
    let mut header = build_header_from_meta(&meta, EntryType::Regular, meta.len(), opts);
    if opts.verbose {
        eprintln!("a {}", archive_path.display());
    }
    builder
        .append_data(&mut header, &archive_path, &mut f)
        .map_err(|e| format!("{}: {e}", src.display()))?;
    Ok(())
}

fn read_files_from(path: &Path, null_sep: bool, items: &mut Vec<InputItem>) -> Result<(), String> {
    let bytes = if path.as_os_str() == "-" {
        let mut buf = Vec::new();
        io::stdin()
            .read_to_end(&mut buf)
            .map_err(|e| format!("stdin: {e}"))?;
        buf
    } else {
        fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?
    };

    if null_sep {
        for part in bytes.split(|&b| b == 0) {
            if !part.is_empty() {
                let s = String::from_utf8_lossy(part).into_owned();
                items.push(InputItem::Path(PathBuf::from(s)));
            }
        }
        return Ok(());
    }

    let text = String::from_utf8_lossy(&bytes);
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        if line.is_empty() {
            continue;
        }
        if line == "-C" {
            if let Some(dir) = lines.next() {
                items.push(InputItem::Chdir(PathBuf::from(dir)));
            }
        } else if let Some(dir) = line.strip_prefix("-C ") {
            items.push(InputItem::Chdir(PathBuf::from(dir.trim())));
        } else {
            items.push(InputItem::Path(PathBuf::from(line)));
        }
    }
    Ok(())
}

fn read_excludes_from(path: &Path, excludes: &mut Vec<String>) -> Result<(), String> {
    let text = if path.as_os_str() == "-" {
        let mut s = String::new();
        io::stdin()
            .read_to_string(&mut s)
            .map_err(|e| format!("stdin: {e}"))?;
        s
    } else {
        fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?
    };
    for line in text.lines() {
        if !line.is_empty() {
            excludes.push(line.to_string());
        }
    }
    Ok(())
}

fn parse_mtime_arg(s: &str) -> Option<u64> {
    if let Ok(n) = s.trim_start_matches('@').parse::<u64>() {
        return Some(n);
    }
    None
}

/// Split tar stream into one or more archive slices when `-i` (`--ignore-zeros`) is enabled.
fn iter_tar_chunks(tar_bytes: &[u8], ignore_zeros: bool) -> Vec<&[u8]> {
    if !ignore_zeros {
        return vec![tar_bytes];
    }
    let mut chunks = Vec::new();
    let mut pos = 0;
    while pos < tar_bytes.len() {
        // Skip leading 512-byte zero blocks
        while pos + 512 <= tar_bytes.len() && tar_bytes[pos..pos + 512].iter().all(|&b| b == 0) {
            pos += 512;
        }
        if pos >= tar_bytes.len() {
            break;
        }
        // Find next double-zero-block boundary or end
        let start = pos;
        let mut ar = Archive::new(Cursor::new(&tar_bytes[start..]));
        if let Ok(entries) = ar.entries() {
            let mut end_rel = 0usize;
            for ent in entries.flatten() {
                let raw_pos = ent.raw_file_position() as usize;
                let size = ent.header().size().unwrap_or(0) as usize;
                let padded = (size + 511) & !511;
                end_rel = raw_pos + padded;
            }
            if end_rel == 0 {
                break;
            }
            chunks.push(&tar_bytes[start..start + end_rel]);
            pos = start + end_rel;
        } else {
            break;
        }
    }
    if chunks.is_empty() {
        vec![tar_bytes]
    } else {
        chunks
    }
}

fn copy_existing_entries(
    existing_bytes: &[u8],
    builder: &mut Builder<Vec<u8>>,
    ignore_zeros: bool,
) -> Result<HashMap<String, u64>, String> {
    let mut mtimes = HashMap::new();
    for chunk in iter_tar_chunks(existing_bytes, ignore_zeros) {
        let mut ar = Archive::new(Cursor::new(chunk));
        let entries = ar.entries().map_err(|e| e.to_string())?;
        for entry in entries {
            let mut ent = entry.map_err(|e| e.to_string())?;
            let path = ent.path().map_err(|e| e.to_string())?.into_owned();
            let link_name = ent.link_name().ok().flatten().map(|p| p.into_owned());
            let mut header = ent.header().clone();
            let mtime = header.mtime().unwrap_or(0);
            mtimes.insert(normalize_member_name(&path.to_string_lossy()).to_string(), mtime);
            let etype = header.entry_type();
            if etype.is_symlink() || etype.is_hard_link() {
                if let Some(target) = link_name {
                    builder
                        .append_link(&mut header, &path, &target)
                        .map_err(|e| e.to_string())?;
                }
            } else {
                let mut data = Vec::new();
                ent.read_to_end(&mut data).map_err(|e| e.to_string())?;
                header.set_size(data.len() as u64);
                builder
                    .append_data(&mut header, &path, Cursor::new(data))
                    .map_err(|e| e.to_string())?;
            }
        }
    }
    Ok(mtimes)
}

fn pad_to_block(bytes: &mut Vec<u8>, block_bytes: usize) {
    if block_bytes == 0 {
        return;
    }
    let rem = bytes.len() % block_bytes;
    if rem != 0 {
        bytes.resize(bytes.len() + (block_bytes - rem), 0);
    }
}

fn parse_long_opt(
    opt_str: &str,
    args: &[OsString],
    i: &mut usize,
    opts: &mut Options,
) -> Result<Option<ExitCode>, ExitCode> {
    match opt_str {
        "help" => {
            print_help();
            return Ok(Some(ExitCode::SUCCESS));
        }
        "version" => {
            println!("tar (ROBUST) {}", env!("CARGO_PKG_VERSION"));
            return Ok(Some(ExitCode::SUCCESS));
        }
        "create" => opts.mode = Mode::Create,
        "extract" | "get" => opts.mode = Mode::Extract,
        "list" => opts.mode = Mode::List,
        "append" => opts.mode = Mode::Append,
        "update" => opts.mode = Mode::Update,
        "gzip" | "gunzip" | "ungzip" => opts.comp = Compression::Gzip,
        "bzip2" | "bzip" => opts.comp = Compression::Bzip2,
        "xz" => opts.comp = Compression::Xz,
        "zstd" => opts.comp = Compression::Zstd,
        "compress" | "uncompress" => opts.comp = Compression::Compress,
        "auto-compress" => opts.auto_ext = true,
        "verbose" => opts.verbose = true,
        "keep-old-files" => opts.keep_old = true,
        "keep-newer-files" => opts.keep_newer = true,
        "unlink-first" | "unlink" => opts.unlink_first = true,
        "preserve-permissions" | "same-permissions" => opts.preserve_perms = true,
        "modification-time" | "touch" => opts.no_mtime = true,
        "to-stdout" => opts.to_stdout = true,
        "no-recursion" | "norecurse" => opts.no_recursion = true,
        "absolute-paths" => opts.absolute_paths = true,
        "dereference" => opts.symlink_mode = SymlinkMode::FollowAll,
        "fast-read" => opts.fast_read = true,
        "ignore-zeros" => opts.ignore_zeros = true,
        "safe-writes" => opts.safe_writes = true,
        "numeric-owner" => opts.numeric_owner = true,
        "null" => opts.null_sep = true,
        "exclude-vcs" => opts.exclude_vcs = true,
        "file" => {
            if *i + 1 < args.len() {
                *i += 1;
                opts.archive_path = Some(PathBuf::from(&args[*i]));
            } else {
                return Err(usage());
            }
        }
        "directory" => {
            if *i + 1 < args.len() {
                *i += 1;
                let dir = PathBuf::from(&args[*i]);
                opts.initial_chdir = Some(dir.clone());
                opts.items.push(InputItem::Chdir(dir));
            } else {
                return Err(usage());
            }
        }
        "strip-components" => {
            if *i + 1 < args.len() {
                *i += 1;
                match args[*i].to_string_lossy().parse::<usize>() {
                    Ok(n) => opts.strip_components = n,
                    Err(_) => return Err(usage()),
                }
            } else {
                return Err(usage());
            }
        }
        "block-size" | "blocking-factor" => {
            if *i + 1 < args.len() {
                *i += 1;
                match args[*i].to_string_lossy().parse::<usize>() {
                    Ok(n) if n > 0 => opts.block_factor = Some(n),
                    _ => return Err(usage()),
                }
            } else {
                return Err(usage());
            }
        }
        "exclude" => {
            if *i + 1 < args.len() {
                *i += 1;
                opts.excludes.push(args[*i].to_string_lossy().into_owned());
            } else {
                return Err(usage());
            }
        }
        "exclude-from" => {
            if *i + 1 < args.len() {
                *i += 1;
                let p = PathBuf::from(&args[*i]);
                if let Err(e) = read_excludes_from(&p, &mut opts.excludes) {
                    eprintln!("tar: {e}");
                    return Err(ExitCode::FAILURE);
                }
            } else {
                return Err(usage());
            }
        }
        "files-from" => {
            if *i + 1 < args.len() {
                *i += 1;
                opts.used_files_from = true;
                let p = PathBuf::from(&args[*i]);
                if let Err(e) = read_files_from(&p, opts.null_sep, &mut opts.items) {
                    eprintln!("tar: {e}");
                    return Err(ExitCode::FAILURE);
                }
            } else {
                return Err(usage());
            }
        }
        "format" => {
            if *i + 1 < args.len() {
                *i += 1;
                let fmt = args[*i].to_string_lossy();
                if !matches!(
                    fmt.as_ref(),
                    "ustar" | "pax" | "paxr" | "gnutar" | "gnu" | "oldtar" | "v7"
                ) {
                    eprintln!("tar: unsupported format '{fmt}'");
                    return Err(ExitCode::FAILURE);
                }
            } else {
                return Err(usage());
            }
        }
        "newer-than" => {
            if *i + 1 < args.len() {
                *i += 1;
                let p = PathBuf::from(&args[*i]);
                match fs::metadata(&p) {
                    Ok(m) => opts.newer_than = Some(m.mtime()),
                    Err(e) => {
                        eprintln!("tar: {}: {e}", p.display());
                        return Err(ExitCode::FAILURE);
                    }
                }
            } else {
                return Err(usage());
            }
        }
        "older-than" => {
            if *i + 1 < args.len() {
                *i += 1;
                let p = PathBuf::from(&args[*i]);
                match fs::metadata(&p) {
                    Ok(m) => opts.older_than = Some(m.mtime()),
                    Err(e) => {
                        eprintln!("tar: {}: {e}", p.display());
                        return Err(ExitCode::FAILURE);
                    }
                }
            } else {
                return Err(usage());
            }
        }
        "uid" => {
            if *i + 1 < args.len() {
                *i += 1;
                opts.override_uid = args[*i].to_string_lossy().parse().ok();
            } else {
                return Err(usage());
            }
        }
        "uname" => {
            if *i + 1 < args.len() {
                *i += 1;
                opts.override_uname = Some(args[*i].to_string_lossy().into_owned());
            } else {
                return Err(usage());
            }
        }
        "gid" => {
            if *i + 1 < args.len() {
                *i += 1;
                opts.override_gid = args[*i].to_string_lossy().parse().ok();
            } else {
                return Err(usage());
            }
        }
        "gname" => {
            if *i + 1 < args.len() {
                *i += 1;
                opts.override_gname = Some(args[*i].to_string_lossy().into_owned());
            } else {
                return Err(usage());
            }
        }
        "mtime" => {
            if *i + 1 < args.len() {
                *i += 1;
                opts.override_mtime = parse_mtime_arg(&args[*i].to_string_lossy());
            } else {
                return Err(usage());
            }
        }
        other => {
            if let Some(v) = other.strip_prefix("file=") {
                opts.archive_path = Some(PathBuf::from(v));
            } else if let Some(v) = other.strip_prefix("directory=") {
                let dir = PathBuf::from(v);
                opts.initial_chdir = Some(dir.clone());
                opts.items.push(InputItem::Chdir(dir));
            } else if let Some(v) = other.strip_prefix("strip-components=") {
                match v.parse::<usize>() {
                    Ok(n) => opts.strip_components = n,
                    Err(_) => return Err(usage()),
                }
            } else if let Some(v) = other.strip_prefix("block-size=").or_else(|| other.strip_prefix("blocking-factor=")) {
                match v.parse::<usize>() {
                    Ok(n) if n > 0 => opts.block_factor = Some(n),
                    _ => return Err(usage()),
                }
            } else if let Some(v) = other.strip_prefix("exclude=") {
                opts.excludes.push(v.to_string());
            } else if let Some(v) = other.strip_prefix("exclude-from=") {
                if let Err(e) = read_excludes_from(Path::new(v), &mut opts.excludes) {
                    eprintln!("tar: {e}");
                    return Err(ExitCode::FAILURE);
                }
            } else if let Some(v) = other.strip_prefix("files-from=") {
                opts.used_files_from = true;
                if let Err(e) = read_files_from(Path::new(v), opts.null_sep, &mut opts.items) {
                    eprintln!("tar: {e}");
                    return Err(ExitCode::FAILURE);
                }
            } else if let Some(v) = other.strip_prefix("format=") {
                if !matches!(v, "ustar" | "pax" | "paxr" | "gnutar" | "gnu" | "oldtar" | "v7") {
                    eprintln!("tar: unsupported format '{v}'");
                    return Err(ExitCode::FAILURE);
                }
            } else if let Some(v) = other.strip_prefix("newer-than=") {
                match fs::metadata(v) {
                    Ok(m) => opts.newer_than = Some(m.mtime()),
                    Err(e) => {
                        eprintln!("tar: {v}: {e}");
                        return Err(ExitCode::FAILURE);
                    }
                }
            } else if let Some(v) = other.strip_prefix("older-than=") {
                match fs::metadata(v) {
                    Ok(m) => opts.older_than = Some(m.mtime()),
                    Err(e) => {
                        eprintln!("tar: {v}: {e}");
                        return Err(ExitCode::FAILURE);
                    }
                }
            } else if let Some(v) = other.strip_prefix("uid=") {
                opts.override_uid = v.parse().ok();
            } else if let Some(v) = other.strip_prefix("uname=") {
                opts.override_uname = Some(v.to_string());
            } else if let Some(v) = other.strip_prefix("gid=") {
                opts.override_gid = v.parse().ok();
            } else if let Some(v) = other.strip_prefix("gname=") {
                opts.override_gname = Some(v.to_string());
            } else if let Some(v) = other.strip_prefix("mtime=") {
                opts.override_mtime = parse_mtime_arg(v);
            } else {
                eprintln!("tar: unrecognized option '--{other}'");
                return Err(usage());
            }
        }
    }
    Ok(None)
}

pub fn run(args: &[OsString]) -> ExitCode {
    if args.is_empty() {
        return usage();
    }

    let mut opts = Options::default();
    let mut i = 0;
    let mut parsing = true;
    while i < args.len() {
        if parsing {
            let s = args[i].to_string_lossy();
            if s == "--" {
                parsing = false;
                i += 1;
                continue;
            }
            if let Some(long) = s.strip_prefix("--") {
                match parse_long_opt(long, args, &mut i, &mut opts) {
                    Ok(Some(code)) => return code,
                    Ok(None) => {
                        i += 1;
                        continue;
                    }
                    Err(code) => return code,
                }
            }

            // BSD style first arg without leading '-' (e.g. `tar czf out.tar.gz dir`)
            let is_bsd_first = i == 0 && !s.starts_with('-') && !s.is_empty();
            if (s.starts_with('-') && s.len() > 1) || is_bsd_first {
                let chars: Vec<char> = if is_bsd_first {
                    s.chars().collect()
                } else {
                    s[1..].chars().collect()
                };
                let mut j = 0;
                while j < chars.len() {
                    let take_arg = |j: usize, chars: &[char], i: &mut usize| -> Option<String> {
                        if j + 1 < chars.len() && !is_bsd_first {
                            Some(chars[j + 1..].iter().collect::<String>())
                        } else if *i + 1 < args.len() {
                            *i += 1;
                            Some(args[*i].to_string_lossy().into_owned())
                        } else {
                            None
                        }
                    };
                    match chars[j] {
                        'c' => opts.mode = Mode::Create,
                        'x' => opts.mode = Mode::Extract,
                        't' => opts.mode = Mode::List,
                        'r' => opts.mode = Mode::Append,
                        'u' => opts.mode = Mode::Update,
                        'v' => opts.verbose = true,
                        'k' => opts.keep_old = true,
                        'U' => opts.unlink_first = true,
                        'p' => opts.preserve_perms = true,
                        'm' => opts.no_mtime = true,
                        'O' => opts.to_stdout = true,
                        'n' => opts.no_recursion = true,
                        'P' => opts.absolute_paths = true,
                        'H' => opts.symlink_mode = SymlinkMode::FollowCli,
                        'L' | 'h' => opts.symlink_mode = SymlinkMode::FollowAll,
                        'q' => opts.fast_read = true,
                        'i' => opts.ignore_zeros = true,
                        'z' => opts.comp = Compression::Gzip,
                        'j' => opts.comp = Compression::Bzip2,
                        'J' => opts.comp = Compression::Xz,
                        'Z' => opts.comp = Compression::Compress,
                        'a' => opts.auto_ext = true,
                        'o' => {}
                        'f' => {
                            let Some(val) = take_arg(j, &chars, &mut i) else {
                                return usage();
                            };
                            opts.archive_path = Some(PathBuf::from(val));
                            if !is_bsd_first {
                                break;
                            }
                        }
                        'C' => {
                            let Some(val) = take_arg(j, &chars, &mut i) else {
                                return usage();
                            };
                            let dir = PathBuf::from(val);
                            opts.initial_chdir = Some(dir.clone());
                            opts.items.push(InputItem::Chdir(dir));
                            if !is_bsd_first {
                                break;
                            }
                        }
                        'b' => {
                            let Some(val) = take_arg(j, &chars, &mut i) else {
                                return usage();
                            };
                            match val.parse::<usize>() {
                                Ok(n) if n > 0 => opts.block_factor = Some(n),
                                _ => return usage(),
                            }
                            if !is_bsd_first {
                                break;
                            }
                        }
                        'T' => {
                            let Some(val) = take_arg(j, &chars, &mut i) else {
                                return usage();
                            };
                            opts.used_files_from = true;
                            if let Err(e) = read_files_from(Path::new(&val), opts.null_sep, &mut opts.items) {
                                eprintln!("tar: {e}");
                                return ExitCode::FAILURE;
                            }
                            if !is_bsd_first {
                                break;
                            }
                        }
                        'X' => {
                            let Some(val) = take_arg(j, &chars, &mut i) else {
                                return usage();
                            };
                            if let Err(e) = read_excludes_from(Path::new(&val), &mut opts.excludes) {
                                eprintln!("tar: {e}");
                                return ExitCode::FAILURE;
                            }
                            if !is_bsd_first {
                                break;
                            }
                        }
                        'W' => {
                            let Some(val) = take_arg(j, &chars, &mut i) else {
                                return usage();
                            };
                            match parse_long_opt(&val, args, &mut i, &mut opts) {
                                Ok(Some(code)) => return code,
                                Ok(None) => {}
                                Err(code) => return code,
                            }
                            if !is_bsd_first {
                                break;
                            }
                        }
                        other => {
                            eprintln!("tar: illegal option -- {other}");
                            return usage();
                        }
                    }
                    j += 1;
                }
                i += 1;
                continue;
            }
        }
        opts.items.push(InputItem::Path(PathBuf::from(&args[i])));
        i += 1;
    }

    if opts.mode == Mode::None {
        return usage();
    }

    match opts.mode {
        Mode::Create | Mode::Append | Mode::Update => run_create_or_append(&mut opts),
        Mode::List => run_list(&opts),
        Mode::Extract => run_extract(&opts),
        Mode::None => usage(),
    }
}

fn run_create_or_append(opts: &mut Options) -> ExitCode {
    let has_files = opts.items.iter().any(|it| matches!(it, InputItem::Path(_)));
    if opts.mode == Mode::Create && !has_files && !opts.used_files_from {
        eprintln!("tar: no files or directories specified");
        return ExitCode::FAILURE;
    }

    if opts.auto_ext && opts.comp == Compression::Auto {
        if let Some(ref p) = opts.archive_path {
            opts.comp = detect_compression_from_ext(p);
        }
    }

    let orig_dir = std::env::current_dir().ok();
    let abs_archive = opts.archive_path.as_ref().map(|p| {
        if p.as_os_str() == "-" || p.is_absolute() {
            p.clone()
        } else if let Some(ref cwd) = orig_dir {
            cwd.join(p)
        } else {
            p.clone()
        }
    });

    let mut builder = Builder::new(Vec::new());
    builder.follow_symlinks(false);

    let mut existing_mtimes: Option<HashMap<String, u64>> = None;
    if matches!(opts.mode, Mode::Append | Mode::Update) {
        if let Some(ref p) = abs_archive {
            if p.as_os_str() != "-" && p.exists() {
                match fs::read(p) {
                    Ok(raw) if !raw.is_empty() => {
                        match copy_existing_entries(&raw, &mut builder, opts.ignore_zeros) {
                            Ok(m) => {
                                if opts.mode == Mode::Update {
                                    existing_mtimes = Some(m);
                                }
                            }
                            Err(e) => {
                                eprintln!("tar: {}: {e}", p.display());
                                return ExitCode::FAILURE;
                            }
                        }
                    }
                    Ok(_) => {}
                    Err(e) => {
                        eprintln!("tar: {}: {e}", p.display());
                        return ExitCode::FAILURE;
                    }
                }
            }
        }
    }

    let mut seen_inodes: HashMap<(u64, u64), PathBuf> = HashMap::new();
    let mut warned_leading_slash = false;
    let mut had_error = false;
    let mut pending_chdirs: Vec<PathBuf> = Vec::new();

    for item in &opts.items {
        match item {
            InputItem::Chdir(dir) => {
                if dir.is_absolute() {
                    pending_chdirs.clear();
                }
                pending_chdirs.push(dir.clone());
            }
            InputItem::Path(src) => {
                for dir in pending_chdirs.drain(..) {
                    if let Err(e) = std::env::set_current_dir(&dir) {
                        eprintln!("tar: {}: {e}", dir.display());
                        return ExitCode::FAILURE;
                    }
                }
                if let Err(e) = append_path_to_builder(
                    &mut builder,
                    src,
                    true,
                    opts,
                    &mut seen_inodes,
                    &mut warned_leading_slash,
                    existing_mtimes.as_ref(),
                ) {
                    eprintln!("tar: {e}");
                    had_error = true;
                }
            }
        }
    }

    let mut tar_bytes = match builder.into_inner() {
        Ok(b) => b,
        Err(e) => {
            eprintln!("tar: {e}");
            return ExitCode::FAILURE;
        }
    };

    let writing_to_stdout = match &abs_archive {
        None => true,
        Some(p) => p.as_os_str() == "-",
    };

    if opts.comp == Compression::None || opts.comp == Compression::Auto {
        if let Some(bf) = opts.block_factor {
            pad_to_block(&mut tar_bytes, bf * 512);
        } else if writing_to_stdout {
            pad_to_block(&mut tar_bytes, 20 * 512);
        }
    }

    let out_bytes = match compress_from_slice(&tar_bytes, opts.comp) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("tar: compression failed: {e}");
            return ExitCode::FAILURE;
        }
    };

    if let Some(ref p) = abs_archive {
        if p.as_os_str() != "-" {
            if let Err(e) = fs::write(p, &out_bytes) {
                eprintln!("tar: {}: {e}", p.display());
                return ExitCode::FAILURE;
            }
            return if had_error {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            };
        }
    }
    if let Err(e) = io::stdout().write_all(&out_bytes) {
        if e.kind() != io::ErrorKind::BrokenPipe {
            eprintln!("tar: stdout: {e}");
            return ExitCode::FAILURE;
        }
    }
    if had_error {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn read_archive_bytes(opts: &Options) -> Result<Vec<u8>, ExitCode> {
    let raw = match opts.archive_path {
        Some(ref p) if p.as_os_str() != "-" => match fs::read(p) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("tar: {}: {e}", p.display());
                return Err(ExitCode::FAILURE);
            }
        },
        _ => {
            let mut buf = Vec::new();
            if let Err(e) = io::stdin().read_to_end(&mut buf) {
                eprintln!("tar: stdin: {e}");
                return Err(ExitCode::FAILURE);
            }
            buf
        }
    };

    match decompress_to_vec(raw, opts.comp) {
        Ok(b) => Ok(b),
        Err(e) => {
            eprintln!("tar: decompression failed: {e}");
            Err(ExitCode::FAILURE)
        }
    }
}

fn collect_patterns(opts: &Options) -> Vec<String> {
    opts.items
        .iter()
        .filter_map(|it| match it {
            InputItem::Path(p) => Some(p.to_string_lossy().into_owned()),
            InputItem::Chdir(_) => None,
        })
        .collect()
}

fn run_list(opts: &Options) -> ExitCode {
    let tar_bytes = match read_archive_bytes(opts) {
        Ok(b) => b,
        Err(code) => return code,
    };
    let patterns = collect_patterns(opts);
    let mut matched_pats: HashSet<usize> = HashSet::new();

    'chunks: for chunk in iter_tar_chunks(&tar_bytes, opts.ignore_zeros) {
        let mut ar = Archive::new(Cursor::new(chunk));
        let entries = match ar.entries() {
            Ok(e) => e,
            Err(e) => {
                eprintln!("tar: {e}");
                return ExitCode::FAILURE;
            }
        };
        for entry in entries {
            let Ok(ent) = entry else { continue };
            let Ok(orig_path) = ent.path() else { continue };
            let orig_path = orig_path.into_owned();
            let path = match strip_leading_components(&orig_path, opts.strip_components) {
                Some(p) => p,
                None => continue,
            };
            let path_str = path.to_string_lossy();
            if !patterns.is_empty() {
                let mut any = false;
                for (pi, pat) in patterns.iter().enumerate() {
                    if matches_pattern(pat, &path_str, opts.no_recursion) {
                        matched_pats.insert(pi);
                        any = true;
                    }
                }
                if !any {
                    continue;
                }
            }
            if is_excluded(&path, opts) {
                continue;
            }
            let etype = ent.header().entry_type();
            let display_name = if etype.is_dir() && !path_str.ends_with('/') {
                format!("{path_str}/")
            } else {
                path_str.into_owned()
            };
            if opts.verbose {
                let hdr = ent.header();
                let mode_str = format_mode_str(etype, hdr.mode().unwrap_or(0));
                let uname = if opts.numeric_owner {
                    hdr.uid().unwrap_or(0).to_string()
                } else {
                    hdr.username()
                        .ok()
                        .flatten()
                        .filter(|s| !s.is_empty())
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| hdr.uid().unwrap_or(0).to_string())
                };
                let gname = if opts.numeric_owner {
                    hdr.gid().unwrap_or(0).to_string()
                } else {
                    hdr.groupname()
                        .ok()
                        .flatten()
                        .filter(|s| !s.is_empty())
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| hdr.gid().unwrap_or(0).to_string())
                };
                let size = hdr.size().unwrap_or(0);
                let time_str = format_list_time(hdr.mtime().unwrap_or(0));
                let link_suffix = if etype.is_symlink() {
                    ent.link_name()
                        .ok()
                        .flatten()
                        .map(|l| format!(" -> {}", l.display()))
                        .unwrap_or_default()
                } else if etype.is_hard_link() {
                    ent.link_name()
                        .ok()
                        .flatten()
                        .map(|l| format!(" link to {}", l.display()))
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                println!(
                    "{mode_str}  0 {uname:<8} {gname:<8} {size:8} {time_str} {display_name}{link_suffix}"
                );
            } else {
                println!("{display_name}");
            }
            if opts.fast_read && !patterns.is_empty() && matched_pats.len() == patterns.len() {
                break 'chunks;
            }
        }
    }

    let mut missing = false;
    for (pi, pat) in patterns.iter().enumerate() {
        if !matched_pats.contains(&pi) {
            eprintln!("tar: {pat}: Not found in archive");
            missing = true;
        }
    }
    if missing {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn run_extract(opts: &Options) -> ExitCode {
    let tar_bytes = match read_archive_bytes(opts) {
        Ok(b) => b,
        Err(code) => return code,
    };

    if let Some(ref dir) = opts.initial_chdir {
        if let Err(e) = std::env::set_current_dir(dir) {
            eprintln!("tar: {}: {e}", dir.display());
            return ExitCode::FAILURE;
        }
    }

    let patterns = collect_patterns(opts);
    let mut matched_pats: HashSet<usize> = HashSet::new();
    let mut warned_leading_slash = false;
    let mut had_error = false;
    let stdout = io::stdout();

    'chunks: for chunk in iter_tar_chunks(&tar_bytes, opts.ignore_zeros) {
        let mut ar = Archive::new(Cursor::new(chunk));
        let entries = match ar.entries() {
            Ok(e) => e,
            Err(e) => {
                eprintln!("tar: {e}");
                return ExitCode::FAILURE;
            }
        };

        for entry in entries {
            let mut ent = match entry {
                Ok(e) => e,
                Err(e) => {
                    eprintln!("tar: {e}");
                    return ExitCode::FAILURE;
                }
            };
            let orig_path = match ent.path() {
                Ok(p) => p.into_owned(),
                Err(e) => {
                    eprintln!("tar: {e}");
                    return ExitCode::FAILURE;
                }
            };
            let stripped = match strip_leading_components(&orig_path, opts.strip_components) {
                Some(p) => p,
                None => continue,
            };
            let target_rel = safe_rel_path(&stripped, opts.absolute_paths, &mut warned_leading_slash);
            if target_rel.as_os_str().is_empty() {
                continue;
            }
            let path_str = target_rel.to_string_lossy();
            if !patterns.is_empty() {
                let mut any = false;
                for (pi, pat) in patterns.iter().enumerate() {
                    if matches_pattern(pat, &path_str, opts.no_recursion) {
                        matched_pats.insert(pi);
                        any = true;
                    }
                }
                if !any {
                    continue;
                }
            }
            if is_excluded(&target_rel, opts) {
                continue;
            }

            let etype = ent.header().entry_type();
            let entry_mode = ent.header().mode().unwrap_or(0o644);
            let entry_mtime = ent.header().mtime().ok();
            let link_name = ent.link_name().ok().flatten().map(|p| p.into_owned());

            if let Some(em) = entry_mtime {
                if let Some(nt) = opts.newer_than {
                    if !etype.is_dir() && (em as i64) <= nt {
                        continue;
                    }
                }
                if let Some(ot) = opts.older_than {
                    if !etype.is_dir() && (em as i64) >= ot {
                        continue;
                    }
                }
            }

            if opts.verbose {
                eprintln!("x {}", target_rel.display());
            }

            if opts.to_stdout {
                if etype.is_file() {
                    let mut out = stdout.lock();
                    if let Err(e) = io::copy(&mut ent, &mut out) {
                        if e.kind() != io::ErrorKind::BrokenPipe {
                            eprintln!("tar: stdout: {e}");
                            return ExitCode::FAILURE;
                        }
                    }
                }
                if opts.fast_read && !patterns.is_empty() && matched_pats.len() == patterns.len() {
                    break 'chunks;
                }
                continue;
            }

            // Overwrite checks
            if let Ok(existing_meta) = fs::symlink_metadata(&target_rel) {
                if opts.keep_old && !etype.is_dir() {
                    continue;
                }
                if opts.keep_newer && !etype.is_dir() {
                    if let Some(em) = entry_mtime {
                        if existing_meta.mtime() >= em as i64 {
                            continue;
                        }
                    }
                }
                if opts.unlink_first && !etype.is_dir() {
                    let _ = fs::remove_file(&target_rel);
                }
            }

            // Check for symlink in parent path components (security / -U / -P)
            if !opts.absolute_paths {
                let mut prefix = PathBuf::new();
                let mut symlink_blocked = false;
                if let Some(parent) = target_rel.parent() {
                    for comp in parent.components() {
                        prefix.push(comp);
                        if let Ok(pm) = fs::symlink_metadata(&prefix) {
                            if pm.file_type().is_symlink() {
                                if opts.unlink_first {
                                    let _ = fs::remove_file(&prefix);
                                } else {
                                    eprintln!("tar: {}: Cannot extract through symlink", target_rel.display());
                                    had_error = true;
                                    symlink_blocked = true;
                                    break;
                                }
                            }
                        }
                    }
                }
                if symlink_blocked {
                    continue;
                }
            }

            if let Some(parent) = target_rel.parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = fs::create_dir_all(parent);
                }
            }

            if etype.is_dir() {
                if let Ok(sm) = fs::symlink_metadata(&target_rel) {
                    if sm.file_type().is_symlink() {
                        let points_to_dir = fs::metadata(&target_rel).is_ok_and(|m| m.is_dir());
                        if opts.unlink_first || !opts.absolute_paths || !points_to_dir {
                            let _ = fs::remove_file(&target_rel);
                            if let Err(e) = fs::create_dir_all(&target_rel) {
                                eprintln!("tar: {}: {e}", target_rel.display());
                                had_error = true;
                                continue;
                            }
                        }
                    } else if !sm.is_dir() {
                        let _ = fs::remove_file(&target_rel);
                        if let Err(e) = fs::create_dir_all(&target_rel) {
                            eprintln!("tar: {}: {e}", target_rel.display());
                            had_error = true;
                            continue;
                        }
                    }
                } else if let Err(e) = fs::create_dir_all(&target_rel) {
                    eprintln!("tar: {}: {e}", target_rel.display());
                    had_error = true;
                    continue;
                }
                let dir_mode = if opts.preserve_perms {
                    entry_mode & 0o7777
                } else {
                    (entry_mode & 0o777) & !current_umask()
                };
                let _ = fs::set_permissions(&target_rel, fs::Permissions::from_mode(dir_mode));
                if !opts.no_mtime {
                    if let Some(mt) = entry_mtime {
                        set_mtime_unix(&target_rel, mt as i64);
                    }
                }
            } else if etype.is_symlink() {
                if let Some(target) = link_name {
                    let _ = fs::remove_file(&target_rel);
                    if let Err(e) = symlink(&target, &target_rel) {
                        eprintln!("tar: {}: {e}", target_rel.display());
                        had_error = true;
                    }
                }
            } else if etype.is_hard_link() {
                if let Some(orig_link) = link_name {
                    let Some(stripped_link) = strip_leading_components(&orig_link, opts.strip_components) else {
                        continue;
                    };
                    let link_target = safe_rel_path(&stripped_link, opts.absolute_paths, &mut warned_leading_slash);
                    let _ = fs::remove_file(&target_rel);
                    if let Err(e) = fs::hard_link(&link_target, &target_rel) {
                        eprintln!("tar: {}: {e}", target_rel.display());
                        had_error = true;
                    }
                }
            } else if etype.is_file() {
                let mut data = Vec::new();
                if let Err(e) = ent.read_to_end(&mut data) {
                    eprintln!("tar: {}: {e}", target_rel.display());
                    had_error = true;
                    continue;
                }
                let write_res = if opts.safe_writes {
                    let mut tmp = target_rel.as_os_str().to_os_string();
                    tmp.push(".robust_tar_tmp");
                    let tmp_path = PathBuf::from(tmp);
                    fs::write(&tmp_path, &data).and_then(|_| fs::rename(&tmp_path, &target_rel))
                } else {
                    if fs::symlink_metadata(&target_rel).is_ok() {
                        let _ = fs::remove_file(&target_rel);
                    }
                    fs::write(&target_rel, &data)
                };
                if let Err(e) = write_res {
                    eprintln!("tar: {}: {e}", target_rel.display());
                    had_error = true;
                    continue;
                }
                let file_mode = if opts.preserve_perms {
                    entry_mode & 0o7777
                } else {
                    (entry_mode & 0o777) & !current_umask()
                };
                let _ = fs::set_permissions(&target_rel, fs::Permissions::from_mode(file_mode));
                if !opts.no_mtime {
                    if let Some(mt) = entry_mtime {
                        set_mtime_unix(&target_rel, mt as i64);
                    }
                }
            }

            if opts.fast_read && !patterns.is_empty() && matched_pats.len() == patterns.len() {
                break 'chunks;
            }
        }
    }

    for (pi, pat) in patterns.iter().enumerate() {
        if !matched_pats.contains(&pi) {
            eprintln!("tar: {pat}: Not found in archive");
            had_error = true;
        }
    }

    if had_error {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
