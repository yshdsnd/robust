use std::collections::HashSet;
use std::ffi::{CString, OsString};
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::ExitCode;

use robust_core::CmdResult;

#[derive(Clone, Copy, PartialEq, Eq)]
enum SymlinkMode {
    Physical,
    CommandLine,
    Logical,
}

#[derive(Clone)]
enum ModeSpec {
    Octal(u32),
    Symbolic(Vec<SymClause>),
}

#[derive(Clone)]
struct SymClause {
    who: u32,       // bitmask: 1=u, 2=g, 4=o; 0 means unspecified (use umask)
    ops: Vec<SymOp>,
}

#[derive(Clone)]
struct SymOp {
    op: char, // '+', '-', '='
    perms: u32,
    exec_if_dir_or_x: bool, // 'X'
    copy_from: Option<char>, // 'u', 'g', 'o'
    setid: bool, // 's'
    sticky: bool, // 't'
}

struct Options {
    symlink_mode: SymlinkMode,
    recursive: bool,
    force: bool,
    verbose: u32,
    mode_str: String,
    files: Vec<OsString>,
}

fn usage() {
    eprintln!("usage: chmod [-fhv] [-R [-H | -L | -P]] mode file ...");
}

fn is_mode_dash_char(c: char) -> bool {
    matches!(c, 'g' | 'o' | 'r' | 's' | 't' | 'u' | 'w' | 'X' | 'x')
}

fn parse_args(args: &[OsString]) -> Result<Options, Option<String>> {
    let mut h_cap = false;
    let mut l_cap = false;
    let mut recursive = false;
    let mut force = false;
    let mut no_follow_self = false;
    let mut verbose = 0u32;

    let mut i = 0;
    'outer: while i < args.len() {
        let s = args[i].to_string_lossy();
        if s == "--" {
            i += 1;
            break;
        }
        if !s.starts_with('-') || s == "-" {
            break;
        }
        let chars: Vec<char> = s[1..].chars().collect();
        for (idx, &ch) in chars.iter().enumerate() {
            match ch {
                'H' => {
                    h_cap = true;
                    l_cap = false;
                }
                'L' => {
                    l_cap = true;
                    h_cap = false;
                }
                'P' => {
                    h_cap = false;
                    l_cap = false;
                }
                'R' => recursive = true,
                'f' => force = true,
                'h' => no_follow_self = true,
                'v' => verbose += 1,
                c if is_mode_dash_char(c) => {
                    if idx == 0 {
                        // Treat the whole argument as the mode string (e.g. -x, -rw)
                        break 'outer;
                    } else {
                        return Err(None);
                    }
                }
                other => {
                    eprintln!("chmod: illegal option -- {other}");
                    return Err(None)
                }
            }
        }
        i += 1;
    }

    if args.len().saturating_sub(i) < 2 {
        return Err(None);
    }

    if recursive && no_follow_self {
        return Err(Some(
            "the -R and -h options may not be specified together.".to_string(),
        ));
    }

    let symlink_mode = if recursive {
        if l_cap {
            SymlinkMode::Logical
        } else if h_cap {
            SymlinkMode::CommandLine
        } else {
            SymlinkMode::Physical
        }
    } else if no_follow_self {
        SymlinkMode::Physical
    } else {
        SymlinkMode::Logical
    };

    let mode_str = args[i].to_string_lossy().into_owned();
    let files = args[i + 1..].to_vec();

    Ok(Options {
        symlink_mode,
        recursive,
        force,
        verbose,
        mode_str,
        files,
    })
}

fn parse_mode(spec: &str) -> Result<ModeSpec, ()> {
    if !spec.is_empty() && spec.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
        let val = u32::from_str_radix(spec, 8).map_err(|_| ())?;
        if val > 0o7777 {
            return Err(());
        }
        return Ok(ModeSpec::Octal(val));
    }

    let mut clauses = Vec::new();
    for part in spec.split(',') {
        if part.is_empty() {
            return Err(());
        }
        let bytes = part.as_bytes();
        let mut idx = 0;
        let mut who = 0u32;
        while idx < bytes.len() {
            match bytes[idx] {
                b'u' => who |= 1,
                b'g' => who |= 2,
                b'o' => who |= 4,
                b'a' => who |= 7,
                _ => break,
            }
            idx += 1;
        }
        if idx >= bytes.len() {
            return Err(());
        }
        let mut ops = Vec::new();
        while idx < bytes.len() {
            let op = bytes[idx] as char;
            if op != '+' && op != '-' && op != '=' {
                return Err(());
            }
            idx += 1;
            let mut perms = 0u32;
            let mut exec_if_dir_or_x = false;
            let mut copy_from = None;
            let mut setid = false;
            let mut sticky = false;
            while idx < bytes.len() && !matches!(bytes[idx], b'+' | b'-' | b'=') {
                match bytes[idx] {
                    b'r' => perms |= 4,
                    b'w' => perms |= 2,
                    b'x' => perms |= 1,
                    b'X' => exec_if_dir_or_x = true,
                    b's' => setid = true,
                    b't' => sticky = true,
                    b'u' | b'g' | b'o' => {
                        copy_from = Some(bytes[idx] as char);
                    }
                    other => {
                        eprintln!("chmod: illegal option -- {}", other as char);
                        return Err(())
                    }
                }
                idx += 1;
            }
            ops.push(SymOp {
                op,
                perms,
                exec_if_dir_or_x,
                copy_from,
                setid,
                sticky,
            });
        }
        clauses.push(SymClause { who, ops });
    }
    Ok(ModeSpec::Symbolic(clauses))
}

fn current_umask() -> u32 {
    unsafe {
        let m = libc::umask(0);
        libc::umask(m);
        m as u32
    }
}

fn compute_mode(spec: &ModeSpec, current: u32, is_dir: bool, umask: u32) -> u32 {
    match spec {
        ModeSpec::Octal(v) => *v & 0o7777,
        ModeSpec::Symbolic(clauses) => {
            let mut mode = current & 0o7777;
            for clause in clauses {
                let effective_who = if clause.who == 0 { 7 } else { clause.who };
                let apply_umask = clause.who == 0;

                for sop in &clause.ops {
                    let mut p = sop.perms;
                    if let Some(src) = sop.copy_from {
                        let shift = match src {
                            'u' => 6,
                            'g' => 3,
                            'o' => 0,
                            _ => 0,
                        };
                        p |= (mode >> shift) & 7;
                    }
                    if sop.exec_if_dir_or_x && (is_dir || (current & 0o111) != 0) {
                        p |= 1;
                    }

                    let mut mask = 0u32;
                    let mut clear_mask = 0u32;
                    if (effective_who & 1) != 0 {
                        mask |= p << 6;
                        clear_mask |= 0o700;
                        if sop.setid {
                            mask |= 0o4000;
                        }
                        if sop.op == '=' {
                            clear_mask |= 0o4000;
                        }
                    }
                    if (effective_who & 2) != 0 {
                        mask |= p << 3;
                        clear_mask |= 0o070;
                        if sop.setid {
                            mask |= 0o2000;
                        }
                        if sop.op == '=' {
                            clear_mask |= 0o2000;
                        }
                    }
                    if (effective_who & 4) != 0 {
                        mask |= p;
                        clear_mask |= 0o007;
                    }
                    if sop.sticky {
                        mask |= 0o1000;
                    }
                    if sop.op == '=' && (clause.who == 0 || (effective_who & 4) != 0) {
                        clear_mask |= 0o1000;
                    }

                    if apply_umask {
                        mask &= !umask;
                        clear_mask &= !umask;
                    }

                    match sop.op {
                        '+' => mode |= mask,
                        '-' => mode &= !mask,
                        '=' => mode = (mode & !clear_mask) | mask,
                        _ => {}
                    }
                }
            }
            mode & 0o7777
        }
    }
}

fn format_strmode(mode: u32) -> String {
    let ftype = match mode & (libc::S_IFMT as u32) {
        x if x == libc::S_IFDIR as u32 => 'd',
        x if x == libc::S_IFLNK as u32 => 'l',
        x if x == libc::S_IFCHR as u32 => 'c',
        x if x == libc::S_IFBLK as u32 => 'b',
        x if x == libc::S_IFIFO as u32 => 'p',
        x if x == libc::S_IFSOCK as u32 => 's',
        _ => '-',
    };
    let mut s = String::with_capacity(11);
    s.push(ftype);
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
    s.push(' ');
    s
}

fn do_chmod(
    path: &Path,
    spec: &ModeSpec,
    umask: u32,
    opts: &Options,
    is_root: bool,
    visited: &mut HashSet<(u64, u64)>,
) -> bool {
    let follow = match opts.symlink_mode {
        SymlinkMode::Logical => true,
        SymlinkMode::CommandLine => is_root,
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
            if !opts.force {
                eprintln!("chmod: {}: {e}", path.display());
            }
            return false;
        }
    };

    let old_mode = meta.mode();
    let is_dir = meta.is_dir();
    let new_perm = compute_mode(spec, old_mode, is_dir, umask);
    let mut ok = true;

    if (new_perm & 0o7777) != (old_mode & 0o7777) {
        let c_path = match CString::new(path.as_os_str().as_bytes()) {
            Ok(c) => c,
            Err(_) => {
                if !opts.force {
                    eprintln!("chmod: {}: Invalid argument", path.display());
                }
                return false;
            }
        };
        let atflag = if follow { 0 } else { libc::AT_SYMLINK_NOFOLLOW };
        let rc = unsafe {
            libc::fchmodat(
                libc::AT_FDCWD,
                c_path.as_ptr(),
                new_perm as libc::mode_t,
                atflag,
            )
        };
        if rc != 0 {
            let err = io::Error::last_os_error();
            if !opts.force {
                eprintln!("chmod: {}: {err}", path.display());
                ok = false;
            }
        } else if opts.verbose > 0 {
            if opts.verbose > 1 {
                let full_new = (old_mode & (libc::S_IFMT as u32)) | new_perm;
                println!(
                    "{}: 0{:o} [{}] -> 0{:o} [{}]",
                    path.display(),
                    old_mode,
                    format_strmode(old_mode),
                    full_new,
                    format_strmode(full_new)
                );
            } else {
                println!("{}", path.display());
            }
        }
    }

    if opts.recursive && is_dir {
        let key = (meta.dev(), meta.ino());
        if visited.insert(key) {
            match fs::read_dir(path) {
                Ok(entries) => {
                    for entry in entries {
                        match entry {
                            Ok(ent) => {
                                if !do_chmod(&ent.path(), spec, umask, opts, false, visited) {
                                    ok = false;
                                }
                            }
                            Err(e) => {
                                if !opts.force {
                                    eprintln!("chmod: {}: {e}", path.display());
                                    ok = false;
                                }
                            }
                        }
                    }
                }
                Err(e) => {
                    if !opts.force {
                        eprintln!("chmod: {}: {e}", path.display());
                        ok = false;
                    }
                }
            }
        }
    }

    ok
}

pub fn run(args: &[OsString]) -> CmdResult {
    let opts = match parse_args(args) {
        Ok(o) => o,
        Err(Some(msg)) => {
            eprintln!("chmod: {msg}");
            return ExitCode::FAILURE;
        }
        Err(None) => {
            usage();
            return ExitCode::FAILURE;
        }
    };

    let spec = match parse_mode(&opts.mode_str) {
        Ok(s) => s,
        Err(()) => {
            eprintln!("chmod: invalid file mode: {}", opts.mode_str);
            return ExitCode::FAILURE;
        }
    };

    let umask = current_umask();
    let mut visited = HashSet::new();
    let mut ok = true;
    for f in &opts.files {
        if !do_chmod(Path::new(f), &spec, umask, &opts, true, &mut visited) {
            ok = false;
        }
    }

    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_octal_and_symbolic_modes() {
        let oct = parse_mode("0755").unwrap();
        assert_eq!(compute_mode(&oct, 0o644, false, 0o022), 0o755);

        let sym = parse_mode("u+x,go-w").unwrap();
        assert_eq!(compute_mode(&sym, 0o666, false, 0o022), 0o744);

        let cap_x = parse_mode("a+X").unwrap();
        assert_eq!(compute_mode(&cap_x, 0o644, false, 0o022), 0o644);
        assert_eq!(compute_mode(&cap_x, 0o644, true, 0o022), 0o755);
        assert_eq!(compute_mode(&cap_x, 0o744, false, 0o022), 0o755);

        let copy = parse_mode("g=u").unwrap();
        assert_eq!(compute_mode(&copy, 0o740, false, 0o022), 0o770);
    }

    #[test]
    fn parses_dash_mode_arg() {
        let args = vec![OsString::from("-x"), OsString::from("foo")];
        let opts = parse_args(&args).unwrap();
        assert_eq!(opts.mode_str, "-x");
        assert_eq!(opts.files, vec![OsString::from("foo")]);
    }
}
