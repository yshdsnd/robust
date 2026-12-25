use std::ffi::OsString;

use robust_core::CmdResult;

#[cfg(target_os = "freebsd")]
mod imp {
    use std::collections::HashSet;
    use std::ffi::{CString, OsString};
    use std::fs;
    use std::io;
    use std::os::freebsd::fs::MetadataExt as FreeBsdMetaExt;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    use std::path::Path;
    use std::process::ExitCode;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum SymlinkMode {
        Physical,
        CommandLine,
        Logical,
    }

    struct Options {
        symlink_mode: SymlinkMode,
        recursive: bool,
        force: bool,
        verbose: u32,
        same_dev: bool,
        flags_spec: String,
        files: Vec<OsString>,
    }

    fn flag_bit(name: &str) -> Option<u64> {
        match name {
            "nodump" => Some(libc::UF_NODUMP),
            "uimmutable" | "uchg" | "uchange" => Some(libc::UF_IMMUTABLE),
            "uappend" | "uappnd" => Some(libc::UF_APPEND),
            "opaque" => Some(libc::UF_OPAQUE),
            "uunlnk" | "uunlink" => Some(libc::UF_NOUNLINK),
            "archived" | "arch" => Some(libc::SF_ARCHIVED),
            "simmutable" | "schg" | "schange" => Some(libc::SF_IMMUTABLE),
            "sappend" | "sappnd" => Some(libc::SF_APPEND),
            "sunlnk" | "sunlink" => Some(libc::SF_NOUNLINK),
            "hidden" | "uhidden" => Some(libc::UF_HIDDEN),
            "offline" | "uoffline" => Some(libc::UF_OFFLINE),
            "rdonly" | "urdonly" | "readonly" => Some(libc::UF_READONLY),
            "reparse" | "ureparse" => Some(libc::UF_REPARSE),
            "sparse" | "usparse" => Some(libc::UF_SPARSE),
            "system" | "usystem" => Some(libc::UF_SYSTEM),
            _ => None,
        }
    }

    enum FlagAction {
        Absolute(u64),
        Modify { set: u64, clear: u64 },
    }

    fn parse_flags(spec: &str) -> Result<FlagAction, String> {
        if let Some(first) = spec.bytes().next() {
            if (b'0'..=b'7').contains(&first) {
                let val = u64::from_str_radix(spec, 8)
                    .map_err(|_| format!("invalid flags: {spec}"))?;
                return Ok(FlagAction::Absolute(val));
            }
        }
        let mut set: u64 = 0;
        let mut clear: u64 = 0;
        for tok in spec.split(',') {
            if tok.is_empty() {
                continue;
            }
            if tok == "dump" {
                clear |= libc::UF_NODUMP;
                continue;
            }
            if tok == "nodump" {
                set |= libc::UF_NODUMP;
                continue;
            }
            if let Some(rest) = tok.strip_prefix("no") {
                if let Some(bit) = flag_bit(rest) {
                    clear |= bit;
                    continue;
                }
            }
            if let Some(bit) = flag_bit(tok) {
                set |= bit;
                continue;
            }
            return Err(format!("invalid flag: {tok}"));
        }
        Ok(FlagAction::Modify { set, clear })
    }

    fn parse_args(args: &[OsString]) -> Result<Options, Option<String>> {
        let mut h_cap = false;
        let mut l_cap = false;
        let mut recursive = false;
        let mut force = false;
        let mut no_follow_self = false;
        let mut verbose = 0u32;
        let mut same_dev = false;
        let mut i = 0;

        while i < args.len() {
            let s = args[i].to_string_lossy();
            if s == "--" {
                i += 1;
                break;
            }
            if !s.starts_with('-') || s == "-" {
                break;
            }
            for ch in s[1..].chars() {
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
                    'x' => same_dev = true,
                    other => {
                        eprintln!("chflags: illegal option -- {other}");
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

        Ok(Options {
            symlink_mode,
            recursive,
            force,
            verbose,
            same_dev,
            flags_spec: args[i].to_string_lossy().into_owned(),
            files: args[i + 1..].to_vec(),
        })
    }

    fn do_chflags(
        path: &Path,
        action: &FlagAction,
        opts: &Options,
        is_root: bool,
        root_dev: Option<u64>,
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
                    eprintln!("chflags: {}: {e}", path.display());
                }
                return false;
            }
        };

        let cur_dev = meta.dev();
        if opts.same_dev {
            if let Some(rd) = root_dev {
                if cur_dev != rd {
                    return true;
                }
            }
        }
        let next_root_dev = root_dev.or(Some(cur_dev));
        let old_flags = u64::from(meta.st_flags());
        let new_flags = match *action {
            FlagAction::Absolute(v) => v,
            FlagAction::Modify { set, clear } => (old_flags & !clear) | set,
        };

        let mut ok = true;
        if new_flags != old_flags {
            let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) else {
                if !opts.force {
                    eprintln!("chflags: {}: Invalid argument", path.display());
                }
                return false;
            };
            let rc = unsafe {
                if follow {
                    libc::chflags(c_path.as_ptr(), new_flags as libc::c_ulong)
                } else {
                    libc::lchflags(c_path.as_ptr(), new_flags as libc::c_ulong)
                }
            };
            if rc != 0 {
                let err = io::Error::last_os_error();
                if !opts.force {
                    eprintln!("chflags: {}: {err}", path.display());
                    ok = false;
                }
            } else if opts.verbose > 0 {
                if opts.verbose > 1 {
                    println!("{}: 0{:o} -> 0{:o}", path.display(), old_flags, new_flags);
                } else {
                    println!("{}", path.display());
                }
            }
        }

        if opts.recursive && meta.is_dir() {
            let key = (cur_dev, meta.ino());
            if visited.insert(key) {
                match fs::read_dir(path) {
                    Ok(entries) => {
                        for entry in entries.flatten() {
                            if !do_chflags(
                                &entry.path(),
                                action,
                                opts,
                                false,
                                next_root_dev,
                                visited,
                            ) {
                                ok = false;
                            }
                        }
                    }
                    Err(e) => {
                        if !opts.force {
                            eprintln!("chflags: {}: {e}", path.display());
                            ok = false;
                        }
                    }
                }
            }
        }

        ok
    }

    pub fn run(args: &[OsString]) -> ExitCode {
        let opts = match parse_args(args) {
            Ok(o) => o,
            Err(Some(msg)) => {
                eprintln!("chflags: {msg}");
                return ExitCode::FAILURE;
            }
            Err(None) => {
                eprintln!("usage: chflags [-fhvx] [-R [-H | -L | -P]] flags file ...");
                return ExitCode::FAILURE;
            }
        };

        let action = match parse_flags(&opts.flags_spec) {
            Ok(a) => a,
            Err(msg) => {
                eprintln!("chflags: {msg}");
                return ExitCode::FAILURE;
            }
        };

        let mut visited = HashSet::new();
        let mut ok = true;
        for f in &opts.files {
            if !do_chflags(Path::new(f), &action, &opts, true, None, &mut visited) {
                ok = false;
            }
        }

        if ok {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(target_os = "freebsd"))]
mod imp {
    use std::ffi::OsString;
    use std::process::ExitCode;

    pub fn run(_args: &[OsString]) -> ExitCode {
        eprintln!("chflags: not supported on this platform");
        ExitCode::FAILURE
    }
}

pub fn run(args: &[OsString]) -> CmdResult {
    imp::run(args)
}
