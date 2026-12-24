use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const APPLETS: &[&str] = &[
    #[cfg(feature = "test")]
    "[",
    #[cfg(feature = "bintrans")]
    "b64decode",
    #[cfg(feature = "bintrans")]
    "b64encode",
    #[cfg(feature = "bintrans")]
    "base64",
    #[cfg(feature = "basename")]
    "basename",
    #[cfg(feature = "bintrans")]
    "bintrans",
    #[cfg(feature = "cat")]
    "cat",
    #[cfg(feature = "chflags")]
    "chflags",
    #[cfg(feature = "chown")]
    "chgrp",
    #[cfg(feature = "chmod")]
    "chmod",
    #[cfg(feature = "chown")]
    "chown",
    #[cfg(feature = "cksum")]
    "cksum",
    #[cfg(feature = "cmp")]
    "cmp",
    #[cfg(feature = "col")]
    "col",
    #[cfg(feature = "colrm")]
    "colrm",
    #[cfg(feature = "column")]
    "column",
    #[cfg(feature = "comm")]
    "comm",
    #[cfg(feature = "csplit")]
    "csplit",
    #[cfg(feature = "cut")]
    "cut",
    #[cfg(feature = "dirname")]
    "dirname",
    #[cfg(feature = "domainname")]
    "domainname",
    #[cfg(feature = "echo")]
    "echo",
    #[cfg(feature = "env")]
    "env",
    #[cfg(feature = "expand")]
    "expand",
    #[cfg(feature = "expr")]
    "expr",
    #[cfg(feature = "factor")]
    "factor",
    #[cfg(feature = "false")]
    "false",
    #[cfg(feature = "fmt")]
    "fmt",
    #[cfg(feature = "fold")]
    "fold",
    #[cfg(feature = "fsync")]
    "fsync",
    #[cfg(feature = "getopt")]
    "getopt",
    #[cfg(feature = "id")]
    "groups",
    #[cfg(feature = "head")]
    "head",
    #[cfg(feature = "hostname")]
    "hostname",
    #[cfg(feature = "id")]
    "id",
    #[cfg(feature = "join")]
    "join",
    #[cfg(feature = "jot")]
    "jot",
    #[cfg(feature = "kill")]
    "kill",
    #[cfg(feature = "ln")]
    "link",
    #[cfg(feature = "ln")]
    "ln",
    #[cfg(feature = "lockf")]
    "lockf",
    #[cfg(feature = "logger")]
    "logger",
    #[cfg(feature = "logname")]
    "logname",
    #[cfg(feature = "look")]
    "look",
    #[cfg(feature = "md5")]
    "md5",
    #[cfg(feature = "md5")]
    "md5sum",
    #[cfg(feature = "mkdir")]
    "mkdir",
    #[cfg(feature = "mkfifo")]
    "mkfifo",
    #[cfg(feature = "mktemp")]
    "mktemp",
    #[cfg(feature = "nice")]
    "nice",
    #[cfg(feature = "nl")]
    "nl",
    #[cfg(feature = "nohup")]
    "nohup",
    #[cfg(feature = "nologin")]
    "nologin",
    #[cfg(feature = "nproc")]
    "nproc",
    #[cfg(feature = "paste")]
    "paste",
    #[cfg(feature = "pathchk")]
    "pathchk",
    #[cfg(feature = "printenv")]
    "printenv",
    #[cfg(feature = "printf")]
    "printf",
    #[cfg(feature = "pwd")]
    "pwd",
    #[cfg(feature = "pwait")]
    "pwait",
    #[cfg(feature = "realpath")]
    "realpath",
    #[cfg(feature = "renice")]
    "renice",
    #[cfg(feature = "rev")]
    "rev",
    #[cfg(feature = "rm")]
    "rm",
    #[cfg(feature = "rmdir")]
    "rmdir",
    #[cfg(feature = "seq")]
    "seq",
    #[cfg(feature = "md5")]
    "sha1",
    #[cfg(feature = "md5")]
    "sha1sum",
    #[cfg(feature = "md5")]
    "sha224",
    #[cfg(feature = "md5")]
    "sha224sum",
    #[cfg(feature = "md5")]
    "sha256",
    #[cfg(feature = "md5")]
    "sha256sum",
    #[cfg(feature = "md5")]
    "sha384",
    #[cfg(feature = "md5")]
    "sha384sum",
    #[cfg(feature = "md5")]
    "sha512",
    #[cfg(feature = "md5")]
    "sha512sum",
    #[cfg(feature = "sleep")]
    "sleep",
    #[cfg(feature = "split")]
    "split",
    #[cfg(feature = "cksum")]
    "sum",
    #[cfg(feature = "sync")]
    "sync",
    #[cfg(feature = "tabs")]
    "tabs",
    #[cfg(feature = "tee")]
    "tee",
    #[cfg(feature = "test")]
    "test",
    #[cfg(feature = "time")]
    "time",
    #[cfg(feature = "timeout")]
    "timeout",
    #[cfg(feature = "touch")]
    "touch",
    #[cfg(feature = "tr")]
    "tr",
    #[cfg(feature = "true")]
    "true",
    #[cfg(feature = "truncate")]
    "truncate",
    #[cfg(feature = "tsort")]
    "tsort",
    #[cfg(feature = "tty")]
    "tty",
    #[cfg(feature = "uname")]
    "uname",
    #[cfg(feature = "unexpand")]
    "unexpand",
    #[cfg(feature = "uniq")]
    "uniq",
    #[cfg(feature = "rm")]
    "unlink",
    #[cfg(feature = "bintrans")]
    "uudecode",
    #[cfg(feature = "bintrans")]
    "uuencode",
    #[cfg(feature = "uuidgen")]
    "uuidgen",
    #[cfg(feature = "wc")]
    "wc",
    #[cfg(feature = "which")]
    "which",
    #[cfg(feature = "id")]
    "whoami",
    #[cfg(feature = "xargs")]
    "xargs",
    #[cfg(feature = "yes")]
    "yes",
];

fn dispatch(cmd: &str, args: &[OsString]) -> Option<ExitCode> {
    match cmd {
        #[cfg(feature = "test")]
        "[" => Some(cmd_test::run_bracket(args)),
        #[cfg(feature = "bintrans")]
        "b64decode" => Some(cmd_bintrans::run_uudecode(args, true)),
        #[cfg(feature = "bintrans")]
        "b64encode" => Some(cmd_bintrans::run_uuencode(args, true)),
        #[cfg(feature = "bintrans")]
        "base64" => Some(cmd_bintrans::run_base64(args)),
        #[cfg(feature = "basename")]
        "basename" => Some(cmd_basename::run(args)),
        #[cfg(feature = "bintrans")]
        "bintrans" => Some(cmd_bintrans::run(args)),
        #[cfg(feature = "cat")]
        "cat" => Some(cmd_cat::run(args)),
        #[cfg(feature = "chflags")]
        "chflags" => Some(cmd_chflags::run(args)),
        #[cfg(feature = "chown")]
        "chgrp" => Some(cmd_chown::run_chgrp(args)),
        #[cfg(feature = "chmod")]
        "chmod" => Some(cmd_chmod::run(args)),
        #[cfg(feature = "chown")]
        "chown" => Some(cmd_chown::run(args)),
        #[cfg(feature = "cksum")]
        "cksum" => Some(cmd_cksum::run(args)),
        #[cfg(feature = "cmp")]
        "cmp" => Some(cmd_cmp::run(args)),
        #[cfg(feature = "col")]
        "col" => Some(cmd_col::run(args)),
        #[cfg(feature = "colrm")]
        "colrm" => Some(cmd_colrm::run(args)),
        #[cfg(feature = "column")]
        "column" => Some(cmd_column::run(args)),
        #[cfg(feature = "comm")]
        "comm" => Some(cmd_comm::run(args)),
        #[cfg(feature = "csplit")]
        "csplit" => Some(cmd_csplit::run(args)),
        #[cfg(feature = "cut")]
        "cut" => Some(cmd_cut::run(args)),
        #[cfg(feature = "dirname")]
        "dirname" => Some(cmd_dirname::run(args)),
        #[cfg(feature = "domainname")]
        "domainname" => Some(cmd_domainname::run(args)),
        #[cfg(feature = "echo")]
        "echo" => Some(cmd_echo::run(args)),
        #[cfg(feature = "env")]
        "env" => Some(cmd_env::run(args)),
        #[cfg(feature = "expand")]
        "expand" => Some(cmd_expand::run(args)),
        #[cfg(feature = "expr")]
        "expr" => Some(cmd_expr::run(args)),
        #[cfg(feature = "factor")]
        "factor" => Some(cmd_factor::run(args)),
        #[cfg(feature = "false")]
        "false" => Some(cmd_false::run(args)),
        #[cfg(feature = "fmt")]
        "fmt" => Some(cmd_fmt::run(args)),
        #[cfg(feature = "fold")]
        "fold" => Some(cmd_fold::run(args)),
        #[cfg(feature = "fsync")]
        "fsync" => Some(cmd_fsync::run(args)),
        #[cfg(feature = "getopt")]
        "getopt" => Some(cmd_getopt::run(args)),
        #[cfg(feature = "id")]
        "groups" => Some(cmd_id::run_groups(args)),
        #[cfg(feature = "head")]
        "head" => Some(cmd_head::run(args)),
        #[cfg(feature = "hostname")]
        "hostname" => Some(cmd_hostname::run(args)),
        #[cfg(feature = "id")]
        "id" => Some(cmd_id::run(args)),
        #[cfg(feature = "join")]
        "join" => Some(cmd_join::run(args)),
        #[cfg(feature = "jot")]
        "jot" => Some(cmd_jot::run(args)),
        #[cfg(feature = "kill")]
        "kill" => Some(cmd_kill::run(args)),
        #[cfg(feature = "ln")]
        "link" => Some(cmd_ln::run_link(args)),
        #[cfg(feature = "ln")]
        "ln" => Some(cmd_ln::run(args)),
        #[cfg(feature = "lockf")]
        "lockf" => Some(cmd_lockf::run(args)),
        #[cfg(feature = "logger")]
        "logger" => Some(cmd_logger::run(args)),
        #[cfg(feature = "logname")]
        "logname" => Some(cmd_logname::run(args)),
        #[cfg(feature = "look")]
        "look" => Some(cmd_look::run(args)),
        #[cfg(feature = "md5")]
        "md5" => Some(cmd_md5::run(args)),
        #[cfg(feature = "md5")]
        "md5sum" => Some(cmd_md5::run_md5sum(args)),
        #[cfg(feature = "mkdir")]
        "mkdir" => Some(cmd_mkdir::run(args)),
        #[cfg(feature = "mkfifo")]
        "mkfifo" => Some(cmd_mkfifo::run(args)),
        #[cfg(feature = "mktemp")]
        "mktemp" => Some(cmd_mktemp::run(args)),
        #[cfg(feature = "nice")]
        "nice" => Some(cmd_nice::run(args)),
        #[cfg(feature = "nl")]
        "nl" => Some(cmd_nl::run(args)),
        #[cfg(feature = "nohup")]
        "nohup" => Some(cmd_nohup::run(args)),
        #[cfg(feature = "nologin")]
        "nologin" => Some(cmd_nologin::run(args)),
        #[cfg(feature = "nproc")]
        "nproc" => Some(cmd_nproc::run(args)),
        #[cfg(feature = "paste")]
        "paste" => Some(cmd_paste::run(args)),
        #[cfg(feature = "pathchk")]
        "pathchk" => Some(cmd_pathchk::run(args)),
        #[cfg(feature = "printenv")]
        "printenv" => Some(cmd_printenv::run(args)),
        #[cfg(feature = "printf")]
        "printf" => Some(cmd_printf::run(args)),
        #[cfg(feature = "pwd")]
        "pwd" => Some(cmd_pwd::run(args)),
        #[cfg(feature = "pwait")]
        "pwait" => Some(cmd_pwait::run(args)),
        #[cfg(feature = "realpath")]
        "realpath" => Some(cmd_realpath::run(args)),
        #[cfg(feature = "renice")]
        "renice" => Some(cmd_renice::run(args)),
        #[cfg(feature = "rev")]
        "rev" => Some(cmd_rev::run(args)),
        #[cfg(feature = "rm")]
        "rm" => Some(cmd_rm::run(args)),
        #[cfg(feature = "rmdir")]
        "rmdir" => Some(cmd_rmdir::run(args)),
        #[cfg(feature = "seq")]
        "seq" => Some(cmd_seq::run(args)),
        #[cfg(feature = "md5")]
        "sha1" => Some(cmd_md5::run_sha1(args)),
        #[cfg(feature = "md5")]
        "sha1sum" => Some(cmd_md5::run_sha1sum(args)),
        #[cfg(feature = "md5")]
        "sha224" => Some(cmd_md5::run_sha224(args)),
        #[cfg(feature = "md5")]
        "sha224sum" => Some(cmd_md5::run_sha224sum(args)),
        #[cfg(feature = "md5")]
        "sha256" => Some(cmd_md5::run_sha256(args)),
        #[cfg(feature = "md5")]
        "sha256sum" => Some(cmd_md5::run_sha256sum(args)),
        #[cfg(feature = "md5")]
        "sha384" => Some(cmd_md5::run_sha384(args)),
        #[cfg(feature = "md5")]
        "sha384sum" => Some(cmd_md5::run_sha384sum(args)),
        #[cfg(feature = "md5")]
        "sha512" => Some(cmd_md5::run_sha512(args)),
        #[cfg(feature = "md5")]
        "sha512sum" => Some(cmd_md5::run_sha512sum(args)),
        #[cfg(feature = "sleep")]
        "sleep" => Some(cmd_sleep::run(args)),
        #[cfg(feature = "split")]
        "split" => Some(cmd_split::run(args)),
        #[cfg(feature = "cksum")]
        "sum" => Some(cmd_cksum::run_sum(args)),
        #[cfg(feature = "sync")]
        "sync" => Some(cmd_sync::run(args)),
        #[cfg(feature = "tabs")]
        "tabs" => Some(cmd_tabs::run(args)),
        #[cfg(feature = "tee")]
        "tee" => Some(cmd_tee::run(args)),
        #[cfg(feature = "test")]
        "test" => Some(cmd_test::run(args)),
        #[cfg(feature = "time")]
        "time" => Some(cmd_time::run(args)),
        #[cfg(feature = "timeout")]
        "timeout" => Some(cmd_timeout::run(args)),
        #[cfg(feature = "touch")]
        "touch" => Some(cmd_touch::run(args)),
        #[cfg(feature = "tr")]
        "tr" => Some(cmd_tr::run(args)),
        #[cfg(feature = "true")]
        "true" => Some(cmd_true::run(args)),
        #[cfg(feature = "truncate")]
        "truncate" => Some(cmd_truncate::run(args)),
        #[cfg(feature = "tsort")]
        "tsort" => Some(cmd_tsort::run(args)),
        #[cfg(feature = "tty")]
        "tty" => Some(cmd_tty::run(args)),
        #[cfg(feature = "uname")]
        "uname" => Some(cmd_uname::run(args)),
        #[cfg(feature = "unexpand")]
        "unexpand" => Some(cmd_unexpand::run(args)),
        #[cfg(feature = "uniq")]
        "uniq" => Some(cmd_uniq::run(args)),
        #[cfg(feature = "rm")]
        "unlink" => Some(cmd_rm::run_unlink(args)),
        #[cfg(feature = "bintrans")]
        "uudecode" => Some(cmd_bintrans::run_uudecode(args, false)),
        #[cfg(feature = "bintrans")]
        "uuencode" => Some(cmd_bintrans::run_uuencode(args, false)),
        #[cfg(feature = "uuidgen")]
        "uuidgen" => Some(cmd_uuidgen::run(args)),
        #[cfg(feature = "wc")]
        "wc" => Some(cmd_wc::run(args)),
        #[cfg(feature = "which")]
        "which" => Some(cmd_which::run(args)),
        #[cfg(feature = "id")]
        "whoami" => Some(cmd_id::run_whoami(args)),
        #[cfg(feature = "xargs")]
        "xargs" => Some(cmd_xargs::run(args)),
        #[cfg(feature = "yes")]
        "yes" => Some(cmd_yes::run(args)),
        _ => None,
    }
}

fn list_applets() {
    for applet in APPLETS {
        println!("{applet}");
    }
}

#[derive(Debug, PartialEq, Eq)]
struct InstallOptions {
    dir: PathBuf,
    force: bool,
    copy_self: bool,
}

fn parse_install_args(args: &[OsString]) -> Result<InstallOptions, ()> {
    let mut force = false;
    let mut copy_self = false;
    let mut dir: Option<PathBuf> = None;
    let mut parsing_opts = true;

    for arg in args {
        if parsing_opts {
            if let Some(s) = arg.to_str() {
                if s == "--" {
                    parsing_opts = false;
                    continue;
                }
                if s == "-f" || s == "--force" {
                    force = true;
                    continue;
                }
                if s == "--copy" {
                    copy_self = true;
                    continue;
                }
                if s.starts_with('-') && s.len() > 1 {
                    return Err(());
                }
            }
            parsing_opts = false;
        }
        if dir.is_some() {
            return Err(());
        }
        dir = Some(PathBuf::from(arg));
    }

    let dir = dir.ok_or(())?;
    Ok(InstallOptions {
        dir,
        force,
        copy_self,
    })
}

#[cfg(unix)]
fn create_symlink(target: &Path, link_path: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link_path)
}

#[cfg(not(unix))]
fn create_symlink(_target: &Path, _link_path: &Path) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "symlinks are only supported on Unix",
    ))
}

fn install_applets(args: &[OsString]) -> ExitCode {
    let opts = match parse_install_args(args) {
        Ok(o) => o,
        Err(()) => {
            eprintln!("usage: robust --install [-f|--force] [--copy] <dir>");
            return ExitCode::FAILURE;
        }
    };

    if let Err(e) = fs::create_dir_all(&opts.dir) {
        eprintln!("robust: {}: {e}", opts.dir.display());
        return ExitCode::FAILURE;
    }

    let exe = match env::current_exe().and_then(fs::canonicalize) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("robust: cannot resolve current executable: {e}");
            return ExitCode::FAILURE;
        }
    };

    let canonical_dir = match fs::canonicalize(&opts.dir) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("robust: {}: {e}", opts.dir.display());
            return ExitCode::FAILURE;
        }
    };

    let target: PathBuf = if opts.copy_self {
        let dest_exe = canonical_dir.join("robust");
        if dest_exe != exe {
            if dest_exe.symlink_metadata().is_ok() {
                if opts.force {
                    if let Err(e) = fs::remove_file(&dest_exe) {
                        eprintln!("robust: {}: {e}", dest_exe.display());
                        return ExitCode::FAILURE;
                    }
                } else {
                    eprintln!(
                        "robust: {}: already exists (use --force to overwrite)",
                        dest_exe.display()
                    );
                    return ExitCode::FAILURE;
                }
            }
            if let Err(e) = fs::copy(&exe, &dest_exe) {
                eprintln!("robust: copy to {}: {e}", dest_exe.display());
                return ExitCode::FAILURE;
            }
            if let Ok(meta) = fs::metadata(&exe) {
                let _ = fs::set_permissions(&dest_exe, meta.permissions());
            }
        }
        PathBuf::from("robust")
    } else if exe.parent() == Some(canonical_dir.as_path()) {
        // Same directory: use relative symlink so the directory is relocatable / Jail-friendly.
        PathBuf::from("robust")
    } else {
        exe
    };

    let mut exit_code = ExitCode::SUCCESS;
    for applet in APPLETS {
        let link_path = opts.dir.join(applet);
        if link_path.symlink_metadata().is_ok() {
            if opts.force {
                if let Err(e) = fs::remove_file(&link_path) {
                    eprintln!("robust: {}: {e}", link_path.display());
                    exit_code = ExitCode::FAILURE;
                    continue;
                }
            } else {
                eprintln!(
                    "robust: {}: already exists (use --force to overwrite)",
                    link_path.display()
                );
                exit_code = ExitCode::FAILURE;
                continue;
            }
        }
        if let Err(e) = create_symlink(&target, &link_path) {
            eprintln!("robust: {}: {e}", link_path.display());
            exit_code = ExitCode::FAILURE;
        }
    }

    exit_code
}

fn uninstall_applets(args: &[OsString]) -> ExitCode {
    if args.len() != 1 {
        eprintln!("usage: robust --uninstall <dir>");
        return ExitCode::FAILURE;
    }
    let dir = Path::new(&args[0]);
    if !dir.is_dir() {
        eprintln!("robust: {}: not a directory", dir.display());
        return ExitCode::FAILURE;
    }

    let exe = env::current_exe().and_then(fs::canonicalize).ok();
    let mut removed = 0usize;
    let mut exit_code = ExitCode::SUCCESS;

    for applet in APPLETS {
        let link_path = dir.join(applet);
        let Ok(meta) = fs::symlink_metadata(&link_path) else {
            continue;
        };
        if !meta.file_type().is_symlink() {
            continue;
        }
        let Ok(target) = fs::read_link(&link_path) else {
            continue;
        };
        let is_robust_link = target.file_name().and_then(|s| s.to_str()) == Some("robust")
            || exe
                .as_ref()
                .is_some_and(|e| fs::canonicalize(&link_path).ok().as_ref() == Some(e));
        if is_robust_link {
            match fs::remove_file(&link_path) {
                Ok(()) => removed += 1,
                Err(e) => {
                    eprintln!("robust: {}: {e}", link_path.display());
                    exit_code = ExitCode::FAILURE;
                }
            }
        }
    }

    println!("removed {removed} applet symlink(s) from {}", dir.display());
    exit_code
}

fn print_info() {
    let capsicum_compiled = cfg!(target_os = "freebsd");
    println!("ROBUST {}", env!("CARGO_PKG_VERSION"));
    println!("  target:   {}-{}", env::consts::ARCH, env::consts::OS);
    println!("  capsicum: {}", if capsicum_compiled { "enabled (FreeBSD)" } else { "disabled (non-FreeBSD)" });
    println!("  applets:  {}", APPLETS.len());
}

fn print_usage() {
    eprintln!("usage: robust <command> [args...]");
    eprintln!("       robust --list");
    eprintln!("       robust --info");
    eprintln!("       robust --install [-f|--force] [--copy] <dir>");
    eprintln!("       robust --uninstall <dir>");
    eprintln!("       robust [-h|--help] [-v|--version]");
}

fn print_help() {
    println!(
        "ROBUST {} — Rust-Only BSD USerland Toolkit ({} applets)",
        env!("CARGO_PKG_VERSION"),
        APPLETS.len()
    );
    println!();
    println!("Usage:");
    println!("  robust <command> [args...]");
    println!("  robust --list");
    println!("  robust --info");
    println!("  robust --install [-f|--force] [--copy] <dir>");
    println!("  robust --uninstall <dir>");
    println!("  robust -h | --help");
    println!("  robust -v | --version");
    println!();
    println!("Options:");
    println!("  --list                   List all compiled-in applets");
    println!("  --info                   Show build info, Capsicum status, and applet count");
    println!("  --install [opts] <dir>   Create applet symlinks in <dir>");
    println!("    -f, --force              Overwrite existing symlinks/files");
    println!("    --copy                   Copy robust binary into <dir> and link relatively");
    println!("  --uninstall <dir>        Safely remove ROBUST applet symlinks from <dir>");
    println!("  -h, --help               Show this help message");
    println!("  -v, --version            Show version and applet count");
}

fn print_version() {
    println!(
        "robust {} ({} applets)",
        env!("CARGO_PKG_VERSION"),
        APPLETS.len()
    );
}

fn main() -> ExitCode {
    let args: Vec<OsString> = env::args_os().collect();

    // argv[0] からファイル名部分を取り出す
    let prog_name = args
        .first()
        .and_then(|s| Path::new(s).file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("robust");

    // 1. シンボリックリンク経由（例: ./cat file.txt）
    if prog_name != "robust" {
        if let Some(code) = dispatch(prog_name, &args[1..]) {
            return code;
        }
        eprintln!("robust: applet not found: {prog_name}");
        return ExitCode::FAILURE;
    }

    // 2. 直接実行（例: ./robust cat file.txt）
    if let Some(subcmd_os) = args.get(1) {
        if let Some(subcmd) = subcmd_os.to_str() {
            match subcmd {
                "-h" | "--help" => {
                    print_help();
                    return ExitCode::SUCCESS;
                }
                "-v" | "--version" => {
                    print_version();
                    return ExitCode::SUCCESS;
                }
                "--list" => {
                    list_applets();
                    return ExitCode::SUCCESS;
                }
                "--info" => {
                    print_info();
                    return ExitCode::SUCCESS;
                }
                "--install" => {
                    return install_applets(&args[2..]);
                }
                "--uninstall" => {
                    return uninstall_applets(&args[2..]);
                }
                _ => {
                    if let Some(code) = dispatch(subcmd, &args[2..]) {
                        return code;
                    }
                }
            }
        }
        eprintln!("robust: unknown command: {}", subcmd_os.to_string_lossy());
        return ExitCode::FAILURE;
    }

    print_usage();
    ExitCode::FAILURE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_install_options() {
        let args = |xs: &[&str]| xs.iter().map(OsString::from).collect::<Vec<_>>();

        assert_eq!(
            parse_install_args(&args(&["/tmp/bin"])),
            Ok(InstallOptions {
                dir: PathBuf::from("/tmp/bin"),
                force: false,
                copy_self: false,
            })
        );
        assert_eq!(
            parse_install_args(&args(&["-f", "--copy", "/tmp/bin"])),
            Ok(InstallOptions {
                dir: PathBuf::from("/tmp/bin"),
                force: true,
                copy_self: true,
            })
        );
        assert_eq!(
            parse_install_args(&args(&["--force", "--", "-dir"])),
            Ok(InstallOptions {
                dir: PathBuf::from("-dir"),
                force: true,
                copy_self: false,
            })
        );
        assert!(parse_install_args(&args(&[])).is_err());
        assert!(parse_install_args(&args(&["/a", "/b"])).is_err());
        assert!(parse_install_args(&args(&["--unknown", "/a"])).is_err());
    }
}
