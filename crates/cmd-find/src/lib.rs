use std::ffi::OsString;
use std::fs::{self, Metadata};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{SystemTime, UNIX_EPOCH};

use regex::{Regex, RegexBuilder};
use robust_core::mode::format_mode_str;
use robust_core::time::format_local;
use robust_core::user::{gid_name, resolve_gid, resolve_uid, uid_name};
use robust_core::{init_locale_time, json_quote};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SymlinkMode {
    Physical,    // -P (default)
    CommandLine, // -H
    Logical,     // -L
}

#[derive(Debug, Clone, Copy)]
enum NumCmp {
    Exact(i64),
    Greater(i64),
    Less(i64),
}

impl NumCmp {
    fn matches(self, val: i64) -> bool {
        match self {
            NumCmp::Exact(n) => val == n,
            NumCmp::Greater(n) => val > n,
            NumCmp::Less(n) => val < n,
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum PermMode {
    Exact(u32),
    All(u32), // -mode
    Any(u32), // /mode or +mode
}

#[derive(Debug, Clone)]
enum Expr {
    True,
    False,
    Not(Box<Expr>),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Name(String, bool),  // (glob, ignore_case)
    Path(String, bool),  // (glob, ignore_case)
    Regex(Regex),
    Type(char),
    Size(NumCmp, u64), // (cmp, unit_bytes)
    Mtime(NumCmp),     // days
    Atime(NumCmp),
    Ctime(NumCmp),
    Mmin(NumCmp),      // minutes
    Newer(i64, i64),   // (mtime sec, mtime nsec)
    SameFile(u64, u64), // (dev, ino)
    Xattr,
    XattrName(String),
    Perm(PermMode),
    User(u32),
    Group(u32),
    Empty,
    Prune,
    Print,
    Print0,
    Printf(String),
    Ls,
    Delete,
    Exec {
        cmd: String,
        args: Vec<String>,
        batch: bool,
    },
}

struct GlobalOpts {
    symlink_mode: SymlinkMode,
    depth_first: bool,
    xdev: bool,
    sorted: bool,
    xargs_safe: bool,
    max_depth: Option<usize>,
    min_depth: usize,
    json: bool,
    has_action: bool,
}

struct EvalCtx {
    now_sec: i64,
    pruned: bool,
    json_entries: Vec<String>,
    batch_execs: Vec<(String, Vec<String>, Vec<PathBuf>)>,
    had_err: bool,
}

fn usage() -> ExitCode {
    eprintln!("usage: find [-H | -L | -P] [-EXdsx] [-f path] path ... [expression]");
    eprintln!("       find [-H | -L | -P] [-EXdsx] -f path [path ...] [expression]");
    ExitCode::FAILURE
}

fn print_help() {
    println!("usage: find [-H | -L | -P] [-EXdsx] [-f path] path ... [expression]");
    println!("       find [-H | -L | -P] [-EXdsx] -f path [path ...] [expression]");
    println!();
    println!("ROBUST extensions:");
    println!("  --json    Output matching entries as JSON");
    println!("  --help    Display this help message");
}

fn parse_num_cmp(s: &str) -> Result<NumCmp, String> {
    if let Some(rest) = s.strip_prefix('+') {
        Ok(NumCmp::Greater(
            rest.parse().map_err(|_| format!("invalid number: {s}"))?,
        ))
    } else if let Some(rest) = s.strip_prefix('-') {
        Ok(NumCmp::Less(
            rest.parse().map_err(|_| format!("invalid number: {s}"))?,
        ))
    } else {
        Ok(NumCmp::Exact(
            s.parse().map_err(|_| format!("invalid number: {s}"))?,
        ))
    }
}

fn parse_size_spec(s: &str) -> Result<(NumCmp, u64), String> {
    if s.is_empty() {
        return Err("empty size".to_string());
    }
    let last = s.as_bytes()[s.len() - 1];
    let (num_part, unit): (&str, u64) = match last {
        b'c' => (&s[..s.len() - 1], 1),
        b'b' => (&s[..s.len() - 1], 512),
        b'k' | b'K' => (&s[..s.len() - 1], 1024),
        b'M' => (&s[..s.len() - 1], 1024 * 1024),
        b'G' => (&s[..s.len() - 1], 1024 * 1024 * 1024),
        _ => (s, 512),
    };
    Ok((parse_num_cmp(num_part)?, unit))
}

fn glob_match(pattern: &str, text: &str, ignore_case: bool) -> bool {
    robust_core::glob::glob_match_ci(pattern, text, ignore_case)
}

struct Parser<'a> {
    tokens: &'a [String],
    pos: usize,
    opts: &'a mut GlobalOpts,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&str> {
        self.tokens.get(self.pos).map(|s| s.as_str())
    }

    fn next(&mut self) -> Option<String> {
        if self.pos < self.tokens.len() {
            let s = self.tokens[self.pos].clone();
            self.pos += 1;
            Some(s)
        } else {
            None
        }
    }

    fn parse_or(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_and()?;
        while matches!(self.peek(), Some("-o" | "-or")) {
            self.next();
            let rhs = self.parse_and()?;
            lhs = Expr::Or(Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_and(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_not()?;
        loop {
            match self.peek() {
                None | Some(")") | Some("-o") | Some("-or") => break,
                Some("-a" | "-and") => {
                    self.next();
                    let rhs = self.parse_not()?;
                    lhs = Expr::And(Box::new(lhs), Box::new(rhs));
                }
                _ => {
                    let rhs = self.parse_not()?;
                    lhs = Expr::And(Box::new(lhs), Box::new(rhs));
                }
            }
        }
        Ok(lhs)
    }

    fn parse_not(&mut self) -> Result<Expr, String> {
        if matches!(self.peek(), Some("!" | "-not")) {
            self.next();
            Ok(Expr::Not(Box::new(self.parse_not()?)))
        } else {
            self.parse_primary()
        }
    }

    fn parse_primary(&mut self) -> Result<Expr, String> {
        let Some(tok) = self.next() else {
            return Err("unexpected end of expression".to_string());
        };
        match tok.as_str() {
            "(" => {
                let inner = self.parse_or()?;
                if self.next().as_deref() != Some(")") {
                    return Err("unmatched `('".to_string());
                }
                Ok(inner)
            }
            "-true" => Ok(Expr::True),
            "-false" => Ok(Expr::False),
            "-depth" | "-d" => {
                self.opts.depth_first = true;
                Ok(Expr::True)
            }
            "-xdev" | "-mount" => {
                self.opts.xdev = true;
                Ok(Expr::True)
            }
            "-maxdepth" => {
                let v = self.next().ok_or("-maxdepth requires an argument")?;
                self.opts.max_depth = Some(v.parse().map_err(|_| format!("invalid depth: {v}"))?);
                Ok(Expr::True)
            }
            "-mindepth" => {
                let v = self.next().ok_or("-mindepth requires an argument")?;
                self.opts.min_depth = v.parse().map_err(|_| format!("invalid depth: {v}"))?;
                Ok(Expr::True)
            }
            "-name" => Ok(Expr::Name(self.next().ok_or("-name requires an argument")?, false)),
            "-iname" => Ok(Expr::Name(self.next().ok_or("-iname requires an argument")?, true)),
            "-path" | "-wholename" => {
                Ok(Expr::Path(self.next().ok_or("-path requires an argument")?, false))
            }
            "-ipath" | "-iwholename" => {
                Ok(Expr::Path(self.next().ok_or("-ipath requires an argument")?, true))
            }
            "-regex" | "-iregex" => {
                let ic = tok == "-iregex";
                let pat = self.next().ok_or("-regex requires an argument")?;
                let full = format!("^(?:{pat})$");
                let re = RegexBuilder::new(&full)
                    .case_insensitive(ic)
                    .build()
                    .map_err(|e| format!("invalid regex: {e}"))?;
                Ok(Expr::Regex(re))
            }
            "-type" => {
                let t = self.next().ok_or("-type requires an argument")?;
                let ch = t.chars().next().ok_or("empty -type")?;
                Ok(Expr::Type(ch))
            }
            "-size" => {
                let s = self.next().ok_or("-size requires an argument")?;
                let (cmp, unit) = parse_size_spec(&s)?;
                Ok(Expr::Size(cmp, unit))
            }
            "-mtime" => Ok(Expr::Mtime(parse_num_cmp(&self.next().ok_or("-mtime requires an argument")?)?)),
            "-atime" => Ok(Expr::Atime(parse_num_cmp(&self.next().ok_or("-atime requires an argument")?)?)),
            "-ctime" => Ok(Expr::Ctime(parse_num_cmp(&self.next().ok_or("-ctime requires an argument")?)?)),
            "-mmin" => Ok(Expr::Mmin(parse_num_cmp(&self.next().ok_or("-mmin requires an argument")?)?)),
            "-newer" => {
                let f = self.next().ok_or("-newer requires an argument")?;
                let m = if self.opts.symlink_mode == SymlinkMode::Logical {
                    fs::metadata(&f)
                } else {
                    fs::symlink_metadata(&f)
                }
                .map_err(|e| format!("{f}: {e}"))?;
                Ok(Expr::Newer(m.mtime(), m.mtime_nsec()))
            }
            "-samefile" => {
                let f = self.next().ok_or("-samefile requires an argument")?;
                let m = if self.opts.symlink_mode == SymlinkMode::Logical {
                    fs::metadata(&f)
                } else {
                    fs::symlink_metadata(&f)
                }
                .map_err(|e| format!("{f}: {e}"))?;
                Ok(Expr::SameFile(m.dev(), m.ino()))
            }
            "-xattr" => Ok(Expr::Xattr),
            "-xattrname" => {
                let name = self.next().ok_or("-xattrname requires an argument")?;
                Ok(Expr::XattrName(name))
            }
            "-perm" => {
                let s = self.next().ok_or("-perm requires an argument")?;
                let pm = if let Some(rest) = s.strip_prefix('-') {
                    PermMode::All(u32::from_str_radix(rest, 8).map_err(|_| format!("invalid mode: {s}"))?)
                } else if let Some(rest) = s.strip_prefix('/').or_else(|| s.strip_prefix('+')) {
                    PermMode::Any(u32::from_str_radix(rest, 8).map_err(|_| format!("invalid mode: {s}"))?)
                } else {
                    PermMode::Exact(u32::from_str_radix(&s, 8).map_err(|_| format!("invalid mode: {s}"))?)
                };
                Ok(Expr::Perm(pm))
            }
            "-user" => Ok(Expr::User(resolve_uid(&self.next().ok_or("-user requires an argument")?)?)),
            "-group" => Ok(Expr::Group(resolve_gid(&self.next().ok_or("-group requires an argument")?)?)),
            "-empty" => Ok(Expr::Empty),
            "-prune" => Ok(Expr::Prune),
            "-print" => {
                self.opts.has_action = true;
                Ok(Expr::Print)
            }
            "-print0" => {
                self.opts.has_action = true;
                Ok(Expr::Print0)
            }
            "-printf" => {
                self.opts.has_action = true;
                let fmt = self.next().ok_or("-printf requires an argument")?;
                validate_printf_fmt(&fmt)?;
                Ok(Expr::Printf(fmt))
            }
            "-ls" => {
                self.opts.has_action = true;
                Ok(Expr::Ls)
            }
            "-delete" => {
                self.opts.has_action = true;
                self.opts.depth_first = true;
                Ok(Expr::Delete)
            }
            "-exec" => {
                self.opts.has_action = true;
                let cmd = self.next().ok_or("-exec requires a command")?;
                let mut exec_args: Vec<String> = Vec::new();
                let mut batch = false;
                loop {
                    let Some(a) = self.next() else {
                        return Err("-exec: missing terminating `;' or `+'".to_string());
                    };
                    if a == ";" {
                        break;
                    }
                    if a == "+" && exec_args.last().map(|s| s.as_str()) == Some("{}") {
                        exec_args.pop();
                        batch = true;
                        break;
                    }
                    exec_args.push(a);
                }
                Ok(Expr::Exec {
                    cmd,
                    args: exec_args,
                    batch,
                })
            }
            other => Err(format!("unknown primary or operator: {other}")),
        }
    }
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

#[cfg(target_os = "freebsd")]
fn get_birthtime(meta: &Metadata) -> i64 {
    use std::os::freebsd::fs::MetadataExt as FreeBsdMetadataExt;
    meta.st_birthtime()
}

#[cfg(not(target_os = "freebsd"))]
fn get_birthtime(meta: &Metadata) -> i64 {
    meta.ctime()
}

#[cfg(target_os = "freebsd")]
fn list_extattrs(path: &Path, ns: libc::c_int, follow: bool) -> Option<Vec<String>> {
    use std::ffi::CString;
    let cpath = CString::new(path.as_os_str().as_bytes()).ok()?;
    let n = unsafe {
        if follow {
            libc::extattr_list_file(cpath.as_ptr(), ns, std::ptr::null_mut(), 0)
        } else {
            libc::extattr_list_link(cpath.as_ptr(), ns, std::ptr::null_mut(), 0)
        }
    };
    if n <= 0 {
        return None;
    }
    let mut buf = vec![0u8; n as usize];
    let got = unsafe {
        if follow {
            libc::extattr_list_file(
                cpath.as_ptr(),
                ns,
                buf.as_mut_ptr() as *mut libc::c_void,
                buf.len(),
            )
        } else {
            libc::extattr_list_link(
                cpath.as_ptr(),
                ns,
                buf.as_mut_ptr() as *mut libc::c_void,
                buf.len(),
            )
        }
    };
    if got <= 0 {
        return None;
    }
    let mut names = Vec::new();
    let mut pos = 0usize;
    let end = got as usize;
    while pos < end {
        let len = buf[pos] as usize;
        pos += 1;
        if pos + len > end {
            break;
        }
        names.push(String::from_utf8_lossy(&buf[pos..pos + len]).into_owned());
        pos += len;
    }
    Some(names)
}

#[cfg(target_os = "freebsd")]
fn has_xattr(path: &Path, follow: bool) -> bool {
    for ns in [
        libc::EXTATTR_NAMESPACE_USER,
        libc::EXTATTR_NAMESPACE_SYSTEM,
    ] {
        if let Some(names) = list_extattrs(path, ns, follow) {
            if !names.is_empty() {
                return true;
            }
        }
    }
    false
}

#[cfg(target_os = "freebsd")]
fn has_xattr_name(path: &Path, spec: &str, follow: bool) -> bool {
    let (namespaces, target): (&[libc::c_int], &str) =
        if let Some(rest) = spec.strip_prefix("user:") {
            (&[libc::EXTATTR_NAMESPACE_USER], rest)
        } else if let Some(rest) = spec.strip_prefix("system:") {
            (&[libc::EXTATTR_NAMESPACE_SYSTEM], rest)
        } else {
            (
                &[
                    libc::EXTATTR_NAMESPACE_USER,
                    libc::EXTATTR_NAMESPACE_SYSTEM,
                ],
                spec,
            )
        };
    for &ns in namespaces {
        if let Some(names) = list_extattrs(path, ns, follow) {
            if names.iter().any(|n| n == target) {
                return true;
            }
        }
    }
    false
}

#[cfg(not(target_os = "freebsd"))]
fn has_xattr(_path: &Path, _follow: bool) -> bool {
    false
}

#[cfg(not(target_os = "freebsd"))]
fn has_xattr_name(_path: &Path, _spec: &str, _follow: bool) -> bool {
    false
}

fn validate_printf_fmt(fmt: &str) -> Result<(), String> {
    let bytes = fmt.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == b'%' {
            i += 1;
            while i < bytes.len() && matches!(bytes[i], b'-' | b'+' | b' ' | b'#' | b'0'..=b'9' | b'.') {
                i += 1;
            }
            if i < bytes.len() {
                match bytes[i] {
                    b'P' | b'H' | b'F' => {
                        return Err(format!("%{}: unimplemented", bytes[i] as char));
                    }
                    b'A' | b'B' | b'C' | b'T' => {
                        i += 1;
                    }
                    _ => {}
                }
                i += 1;
            }
            continue;
        }
        i += 1;
    }
    Ok(())
}

fn filetype_char(meta: &Metadata) -> char {
    let ft = meta.file_type();
    if ft.is_dir() {
        'd'
    } else if ft.is_file() {
        'f'
    } else if ft.is_symlink() {
        'l'
    } else if ft.is_fifo() {
        'p'
    } else if ft.is_socket() {
        's'
    } else if ft.is_block_device() {
        'b'
    } else if ft.is_char_device() {
        'c'
    } else {
        '?'
    }
}

fn format_find_printf(fmt: &str, path: &Path, meta: &Metadata, depth: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let bytes = fmt.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += 1;
            match bytes[i] {
                b'n' => out.push(b'\n'),
                b't' => out.push(b'\t'),
                b'r' => out.push(b'\r'),
                b'0' => out.push(0),
                b'\\' => out.push(b'\\'),
                b'a' => out.push(0x07),
                b'b' => out.push(0x08),
                b'f' => out.push(0x0c),
                b'v' => out.push(0x0b),
                b'c' => break,
                other => out.push(other),
            }
            i += 1;
            continue;
        }
        if bytes[i] == b'%' {
            i += 1;
            while i < bytes.len() && matches!(bytes[i], b'-' | b'+' | b' ' | b'#' | b'0'..=b'9' | b'.') {
                i += 1;
            }
            if i >= bytes.len() {
                out.push(b'%');
                break;
            }
            let spec = bytes[i];
            i += 1;
            let p_str = path.to_string_lossy();
            match spec {
                b'%' => out.push(b'%'),
                b'p' => out.extend_from_slice(path.as_os_str().as_bytes()),
                b'f' => {
                    let trimmed = p_str.trim_end_matches('/');
                    let base = if trimmed.is_empty() {
                        "/"
                    } else if let Some(idx) = trimmed.rfind('/') {
                        &trimmed[idx + 1..]
                    } else {
                        trimmed
                    };
                    out.extend_from_slice(base.as_bytes());
                }
                b'h' => {
                    let dir = if let Some(idx) = p_str.rfind('/') {
                        if idx == 0 {
                            "/"
                        } else {
                            &p_str[..idx]
                        }
                    } else {
                        "."
                    };
                    out.extend_from_slice(dir.as_bytes());
                }
                b'g' => out.extend_from_slice(gid_name(meta.gid()).as_bytes()),
                b'G' => out.extend_from_slice(meta.gid().to_string().as_bytes()),
                b'u' => out.extend_from_slice(uid_name(meta.uid()).as_bytes()),
                b'U' => out.extend_from_slice(meta.uid().to_string().as_bytes()),
                b'm' => out.extend_from_slice(format!("{:o}", meta.mode() & 0o7777).as_bytes()),
                b'M' => out.extend_from_slice(format_mode_str(meta.mode()).as_bytes()),
                b'k' => out.extend_from_slice((meta.blocks() / 2).to_string().as_bytes()),
                b'b' => out.extend_from_slice(meta.blocks().to_string().as_bytes()),
                b's' => out.extend_from_slice(meta.size().to_string().as_bytes()),
                b'S' => {
                    let sp = if meta.size() == 0 {
                        1.0_f64
                    } else {
                        (meta.blocks() as f64 * 512.0) / (meta.size() as f64)
                    };
                    out.extend_from_slice(format!("{sp}").as_bytes());
                }
                b'd' => out.extend_from_slice(depth.to_string().as_bytes()),
                b'D' => out.extend_from_slice(meta.dev().to_string().as_bytes()),
                b'l' => {
                    if meta.file_type().is_symlink() {
                        if let Ok(target) = fs::read_link(path) {
                            out.extend_from_slice(target.as_os_str().as_bytes());
                        }
                    }
                }
                b'i' => out.extend_from_slice(meta.ino().to_string().as_bytes()),
                b'n' => out.extend_from_slice(meta.nlink().to_string().as_bytes()),
                b'y' => out.push(filetype_char(meta) as u8),
                b'Y' => {
                    let ch = if meta.file_type().is_symlink() {
                        match fs::metadata(path) {
                            Ok(tm) => filetype_char(&tm),
                            Err(e) => match e.raw_os_error() {
                                Some(libc::ELOOP) => 'L',
                                Some(libc::ENOENT) => 'N',
                                _ => '?',
                            },
                        }
                    } else {
                        filetype_char(meta)
                    };
                    out.push(ch as u8);
                }
                b'a' => {
                    let s = format_local(meta.atime(), "%a %b %e %T %Y")
                        .unwrap_or_else(|| meta.atime().to_string());
                    out.extend_from_slice(s.as_bytes());
                }
                b'c' => {
                    let s = format_local(meta.ctime(), "%a %b %e %T %Y")
                        .unwrap_or_else(|| meta.ctime().to_string());
                    out.extend_from_slice(s.as_bytes());
                }
                b't' => {
                    let s = format_local(meta.mtime(), "%a %b %e %T %Y")
                        .unwrap_or_else(|| meta.mtime().to_string());
                    out.extend_from_slice(s.as_bytes());
                }
                b'A' | b'B' | b'C' | b'T' => {
                    let sec = match spec {
                        b'A' => meta.atime(),
                        b'B' => get_birthtime(meta),
                        b'C' => meta.ctime(),
                        _ => meta.mtime(),
                    };
                    if i < bytes.len() {
                        let tfmt = format!("%{}", bytes[i] as char);
                        i += 1;
                        let s = format_local(sec, &tfmt).unwrap_or_else(|| sec.to_string());
                        out.extend_from_slice(s.as_bytes());
                    }
                }
                other => {
                    out.push(b'%');
                    out.push(other);
                }
            }
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

fn eval_expr(
    expr: &Expr,
    path: &Path,
    meta: &Metadata,
    depth: usize,
    follow: bool,
    ctx: &mut EvalCtx,
) -> bool {
    match expr {
        Expr::True => true,
        Expr::False => false,
        Expr::Not(e) => !eval_expr(e, path, meta, depth, follow, ctx),
        Expr::And(a, b) => {
            eval_expr(a, path, meta, depth, follow, ctx)
                && eval_expr(b, path, meta, depth, follow, ctx)
        }
        Expr::Or(a, b) => {
            eval_expr(a, path, meta, depth, follow, ctx)
                || eval_expr(b, path, meta, depth, follow, ctx)
        }
        Expr::Name(pat, ic) => {
            let s = path.to_string_lossy();
            let trimmed = s.trim_end_matches('/');
            let name = if trimmed.is_empty() {
                "/"
            } else if let Some(idx) = trimmed.rfind('/') {
                &trimmed[idx + 1..]
            } else {
                trimmed
            };
            glob_match(pat, name, *ic)
        }
        Expr::Path(pat, ic) => glob_match(pat, &path.to_string_lossy(), *ic),
        Expr::Regex(re) => re.is_match(&path.to_string_lossy()),
        Expr::Type(t) => {
            let ft = meta.file_type();
            match t {
                'f' => ft.is_file(),
                'd' => ft.is_dir(),
                'l' => ft.is_symlink(),
                'p' => ft.is_fifo(),
                's' => ft.is_socket(),
                'b' => ft.is_block_device(),
                'c' => ft.is_char_device(),
                _ => false,
            }
        }
        Expr::Size(cmp, unit) => {
            let blocks = meta.size().div_ceil(*unit) as i64;
            cmp.matches(blocks)
        }
        Expr::Mtime(cmp) => cmp.matches((ctx.now_sec - meta.mtime()) / 86400),
        Expr::Atime(cmp) => cmp.matches((ctx.now_sec - meta.atime()) / 86400),
        Expr::Ctime(cmp) => cmp.matches((ctx.now_sec - meta.ctime()) / 86400),
        Expr::Mmin(cmp) => cmp.matches((ctx.now_sec - meta.mtime()) / 60),
        Expr::Newer(ts, nsec) => {
            meta.mtime() > *ts || (meta.mtime() == *ts && meta.mtime_nsec() > *nsec)
        }
        Expr::SameFile(dev, ino) => meta.dev() == *dev && meta.ino() == *ino,
        Expr::Xattr => has_xattr(path, follow),
        Expr::XattrName(spec) => has_xattr_name(path, spec, follow),
        Expr::Perm(pm) => {
            let m = meta.mode() & 0o7777;
            match pm {
                PermMode::Exact(p) => m == *p,
                PermMode::All(p) => (m & p) == *p,
                PermMode::Any(p) => *p == 0 || (m & p) != 0,
            }
        }
        Expr::User(u) => meta.uid() == *u,
        Expr::Group(g) => meta.gid() == *g,
        Expr::Empty => {
            if meta.is_file() {
                meta.size() == 0
            } else if meta.is_dir() {
                fs::read_dir(path)
                    .map(|mut rd| rd.next().is_none())
                    .unwrap_or(false)
            } else {
                false
            }
        }
        Expr::Prune => {
            ctx.pruned = true;
            true
        }
        Expr::Print => {
            println!("{}", path.display());
            true
        }
        Expr::Print0 => {
            let stdout = io::stdout();
            let mut lock = stdout.lock();
            let _ = lock.write_all(path.as_os_str().as_bytes());
            let _ = lock.write_all(&[0]);
            true
        }
        Expr::Printf(fmt) => {
            let bytes = format_find_printf(fmt, path, meta, depth);
            let stdout = io::stdout();
            let mut lock = stdout.lock();
            let _ = lock.write_all(&bytes);
            true
        }
        Expr::Ls => {
            println!(
                "{:>8} {:>5} {:06o} {:>3} {:>5} {:>5} {:>9} {}",
                meta.ino(),
                meta.blocks().div_ceil(2),
                meta.mode(),
                meta.nlink(),
                meta.uid(),
                meta.gid(),
                meta.size(),
                path.display()
            );
            true
        }
        Expr::Delete => {
            let res = if meta.is_dir() {
                fs::remove_dir(path)
            } else {
                fs::remove_file(path)
            };
            if let Err(e) = res {
                eprintln!("find: delete {}: {e}", path.display());
                ctx.had_err = true;
                false
            } else {
                true
            }
        }
        Expr::Exec { cmd, args, batch } => {
            if *batch {
                if let Some(entry) = ctx
                    .batch_execs
                    .iter_mut()
                    .find(|(c, a, _)| c == cmd && a == args)
                {
                    entry.2.push(path.to_path_buf());
                } else {
                    ctx.batch_execs
                        .push((cmd.clone(), args.clone(), vec![path.to_path_buf()]));
                }
                true
            } else {
                let p_str = path.to_string_lossy();
                let resolved: Vec<String> = args.iter().map(|a| a.replace("{}", &p_str)).collect();
                match Command::new(cmd).args(&resolved).status() {
                    Ok(st) => st.success(),
                    Err(e) => {
                        eprintln!("find: {cmd}: {e}");
                        ctx.had_err = true;
                        false
                    }
                }
            }
        }
    }
}

fn emit_json_entry(path: &Path, meta: &Metadata, ctx: &mut EvalCtx) {
    ctx.json_entries.push(format!(
        "  {{\"path\":{},\"type\":{},\"size\":{},\"mode\":{},\"mtime\":{}}}",
        json_quote(&path.to_string_lossy()),
        json_quote(filetype_label(meta)),
        meta.size(),
        json_quote(&format!("{:04o}", meta.mode() & 0o7777)),
        meta.mtime()
    ));
}

fn walk(
    path: &Path,
    depth: usize,
    root_dev: Option<u64>,
    expr: &Expr,
    opts: &GlobalOpts,
    ctx: &mut EvalCtx,
) {
    let follow = match opts.symlink_mode {
        SymlinkMode::Logical => true,
        SymlinkMode::CommandLine => depth == 0,
        SymlinkMode::Physical => false,
    };
    let meta = if follow {
        fs::metadata(path).or_else(|_| fs::symlink_metadata(path))
    } else {
        fs::symlink_metadata(path)
    };
    let meta = match meta {
        Ok(m) => m,
        Err(e) => {
            eprintln!("find: {}: {e}", path.display());
            ctx.had_err = true;
            return;
        }
    };

    let dev = root_dev.unwrap_or_else(|| meta.dev());
    if opts.xdev && meta.dev() != dev {
        return;
    }

    let visit = |ctx: &mut EvalCtx| {
        if opts.xargs_safe {
            let ps = path.to_string_lossy();
            if ps.chars().any(|c| matches!(c, ' ' | '\t' | '\n' | '\'' | '"' | '\\')) {
                eprintln!("find: {ps}: illegal path");
                ctx.had_err = true;
                return;
            }
        }
        if depth >= opts.min_depth {
            ctx.pruned = false;
            let matched = eval_expr(expr, path, &meta, depth, follow, ctx);
            if matched && !opts.has_action {
                if opts.json {
                    emit_json_entry(path, &meta, ctx);
                } else {
                    println!("{}", path.display());
                }
            }
        }
    };

    if !opts.depth_first {
        visit(ctx);
        if ctx.pruned {
            return;
        }
    }

    if meta.is_dir() && opts.max_depth.is_none_or(|md| depth < md) {
        match fs::read_dir(path) {
            Ok(rd) => {
                let mut children: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|x| x.path())).collect();
                if opts.sorted {
                    children.sort();
                }
                for child in children {
                    walk(&child, depth + 1, Some(dev), expr, opts, ctx);
                }
            }
            Err(e) => {
                eprintln!("find: {}: {e}", path.display());
                ctx.had_err = true;
            }
        }
    }

    if opts.depth_first {
        visit(ctx);
    }
}

pub fn run(args: &[OsString]) -> ExitCode {
    init_locale_time();
    let mut opts = GlobalOpts {
        symlink_mode: SymlinkMode::Physical,
        depth_first: false,
        xdev: false,
        sorted: false,
        xargs_safe: false,
        max_depth: None,
        min_depth: 0,
        json: false,
        has_action: false,
    };

    let mut paths: Vec<PathBuf> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let s = args[i].to_string_lossy();
        if s == "--" {
            i += 1;
            break;
        }
        if s == "--help" {
            print_help();
            return ExitCode::SUCCESS;
        }
        if s == "--json" {
            opts.json = true;
            i += 1;
            continue;
        }
        if s.starts_with("--") {
            eprintln!("find: unrecognized option `{s}'");
            return usage();
        }
        if s.starts_with('-') && s.len() > 1 {
            let bytes = s.as_bytes();
            let mut j = 1;
            while j < bytes.len() {
                match bytes[j] {
                    b'H' => opts.symlink_mode = SymlinkMode::CommandLine,
                    b'L' => opts.symlink_mode = SymlinkMode::Logical,
                    b'P' => opts.symlink_mode = SymlinkMode::Physical,
                    b'X' => opts.xargs_safe = true,
                    b'd' => opts.depth_first = true,
                    b's' => opts.sorted = true,
                    b'x' => opts.xdev = true,
                    b'E' => {}
                    b'f' => {
                        let p = if j + 1 < bytes.len() {
                            PathBuf::from(&s[j + 1..])
                        } else {
                            i += 1;
                            if i >= args.len() {
                                eprintln!("find: option requires an argument -- f");
                                return usage();
                            }
                            PathBuf::from(&args[i])
                        };
                        paths.push(p);
                        break;
                    }
                    other => {
                        eprintln!("find: illegal option -- {}", other as char);
                        return usage();
                    }
                }
                j += 1;
            }
            i += 1;
            continue;
        }
        break;
    }

    while i < args.len() {
        let s = args[i].to_string_lossy();
        if s == "--json" {
            opts.json = true;
            i += 1;
            continue;
        }
        if s.starts_with('-') || s == "!" || s == "(" {
            break;
        }
        paths.push(PathBuf::from(&args[i]));
        i += 1;
    }

    if paths.is_empty() {
        return usage();
    }

    let mut expr_tokens: Vec<String> = Vec::new();
    while i < args.len() {
        let s = args[i].to_string_lossy().into_owned();
        if s == "--json" {
            opts.json = true;
        } else if s == "--help" {
            print_help();
            return ExitCode::SUCCESS;
        } else {
            expr_tokens.push(s);
        }
        i += 1;
    }

    let expr = if expr_tokens.is_empty() {
        Expr::True
    } else {
        let mut parser = Parser {
            tokens: &expr_tokens,
            pos: 0,
            opts: &mut opts,
        };
        match parser.parse_or() {
            Ok(e) if parser.pos == expr_tokens.len() => e,
            Ok(_) => {
                eprintln!("find: unexpected token: {}", expr_tokens[parser.pos]);
                return ExitCode::FAILURE;
            }
            Err(e) => {
                eprintln!("find: {e}");
                return ExitCode::FAILURE;
            }
        }
    };

    let now_sec = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    let mut ctx = EvalCtx {
        now_sec,
        pruned: false,
        json_entries: Vec::new(),
        batch_execs: Vec::new(),
        had_err: false,
    };

    for p in &paths {
        walk(p, 0, None, &expr, &opts, &mut ctx);
    }

    // Run batched `-exec ... {} +` commands
    for (cmd, base_args, collected) in ctx.batch_execs {
        if collected.is_empty() {
            continue;
        }
        let mut c = Command::new(&cmd);
        c.args(&base_args);
        for p in &collected {
            c.arg(p);
        }
        match c.status() {
            Ok(st) if !st.success() => ctx.had_err = true,
            Err(e) => {
                eprintln!("find: {cmd}: {e}");
                ctx.had_err = true;
            }
            _ => {}
        }
    }

    if opts.json {
        if ctx.json_entries.is_empty() {
            println!("[]");
        } else {
            println!("[\n{}\n]", ctx.json_entries.join(",\n"));
        }
    }

    if ctx.had_err {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_parsing() {
        let (cmp, unit) = parse_size_spec("+10k").unwrap();
        assert_eq!(unit, 1024);
        assert!(cmp.matches(11));
        assert!(!cmp.matches(10));
    }
}
