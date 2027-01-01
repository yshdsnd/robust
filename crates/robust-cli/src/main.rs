use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use robust_core::json_quote;

#[cfg(unix)]
static SIGPIPE_INHERITED_IGN: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

// Record whether the parent process explicitly ignored SIGPIPE before Rust's
// std::rt startup overrides SIGPIPE to SIG_IGN.
#[cfg(any(target_os = "freebsd", target_os = "linux"))]
#[used]
#[unsafe(link_section = ".init_array")]
static RECORD_SIGPIPE_CTOR: extern "C" fn() = record_inherited_sigpipe;

#[cfg(any(target_os = "freebsd", target_os = "linux"))]
extern "C" fn record_inherited_sigpipe() {
    unsafe {
        let mut old: libc::sigaction = std::mem::zeroed();
        if libc::sigaction(libc::SIGPIPE, std::ptr::null(), &mut old) == 0
            && old.sa_sigaction == libc::SIG_IGN
        {
            SIGPIPE_INHERITED_IGN.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

include!(concat!(env!("OUT_DIR"), "/applet_versions.rs"));
include!(concat!(env!("OUT_DIR"), "/embedded_script.rs"));

fn applet_crate_name(applet_name: &str) -> Option<&'static str> {
    match applet_name {
        "[" => Some("cmd-test"),
        "b64decode" | "b64encode" | "base64" | "uudecode" | "uuencode" => Some("cmd-bintrans"),
        "bunzip2" | "bzcat" => Some("cmd-bzip2"),
        "cal" => Some("cmd-ncal"),
        "chgrp" => Some("cmd-chown"),
        "dialog" => Some("cmd-bsddialog"),
        "egrep" | "fgrep" | "rgrep" => Some("cmd-grep"),
        "groups" | "whoami" => Some("cmd-id"),
        "gunzip" | "zcat" => Some("cmd-gzip"),
        "hd" | "od" => Some("cmd-hexdump"),
        "install" => Some("cmd-xinstall"),
        "link" => Some("cmd-ln"),
        "md5sum" | "sha1" | "sha1sum" | "sha224" | "sha224sum" | "sha256" | "sha256sum"
        | "sha384" | "sha384sum" | "sha512" | "sha512sum" => Some("cmd-md5"),
        "more" => Some("cmd-less"),
        "pgrep" => Some("cmd-pkill"),
        "readlink" => Some("cmd-stat"),
        "sum" => Some("cmd-cksum"),
        "uncompress" => Some("cmd-compress"),
        "unlink" => Some("cmd-rm"),
        "unvis" => Some("cmd-vis"),
        "unxz" | "xzcat" => Some("cmd-xz"),
        "unzstd" | "zstdcat" => Some("cmd-zstd"),
        _ => None,
    }
}

fn applet_version(applet_name: &str) -> &'static str {
    if let Some(c) = applet_crate_name(applet_name) {
        crate_version(c)
    } else {
        let key = format!("cmd-{applet_name}");
        crate_version(&key)
    }
}

#[derive(Debug, Clone, Copy)]
struct AppletInfo {
    name: &'static str,
    category: &'static str,
    capsicum: bool,
    extensions: &'static [&'static str],
}

const fn applet(
    name: &'static str,
    category: &'static str,
    capsicum: bool,
    extensions: &'static [&'static str],
) -> AppletInfo {
    AppletInfo {
        name,
        category,
        capsicum,
        extensions,
    }
}

#[allow(dead_code)]
const EXT_COLOR_HELP: &[&str] = &["--color", "--help"];
#[allow(dead_code)]
const EXT_JSON_HELP: &[&str] = &["--json", "--help"];
#[allow(dead_code)]
const EXT_UNICODE_HELP: &[&str] = &["--unicode", "--help"];

const APPLETS: &[AppletInfo] = &[
    #[cfg(feature = "test")]
    applet("[", "misc", false, &[]),
    #[cfg(feature = "awk")]
    applet("awk", "text", false, &[]),
    #[cfg(feature = "bintrans")]
    applet("b64decode", "encode", true, &[]),
    #[cfg(feature = "bintrans")]
    applet("b64encode", "encode", true, &[]),
    #[cfg(feature = "bintrans")]
    applet("base64", "encode", true, &[]),
    #[cfg(feature = "basename")]
    applet("basename", "path", true, &[]),
    #[cfg(feature = "bc")]
    applet("bc", "misc", true, &[]),
    #[cfg(feature = "bintrans")]
    applet("bintrans", "encode", true, &[]),
    #[cfg(feature = "bsddialog")]
    applet("bsddialog", "misc", false, &[]),
    #[cfg(feature = "bzip2")]
    applet("bunzip2", "archive", true, &[]),
    #[cfg(feature = "bzip2")]
    applet("bzcat", "archive", true, &[]),
    #[cfg(feature = "bzip2")]
    applet("bzip2", "archive", true, &[]),
    #[cfg(feature = "ncal")]
    applet("cal", "misc", false, &[]),
    #[cfg(feature = "cat")]
    applet("cat", "text", true, EXT_COLOR_HELP),
    #[cfg(feature = "chflags")]
    applet("chflags", "file", false, &[]),
    #[cfg(feature = "chown")]
    applet("chgrp", "file", false, &[]),
    #[cfg(feature = "chmod")]
    applet("chmod", "file", false, &[]),
    #[cfg(feature = "chown")]
    applet("chown", "file", false, &[]),
    #[cfg(feature = "cksum")]
    applet("cksum", "hash", true, &[]),
    #[cfg(feature = "clear")]
    applet("clear", "system", true, &[]),
    #[cfg(feature = "cmp")]
    applet("cmp", "file", true, &[]),
    #[cfg(feature = "col")]
    applet("col", "text", true, &[]),
    #[cfg(feature = "colrm")]
    applet("colrm", "text", true, EXT_UNICODE_HELP),
    #[cfg(feature = "column")]
    applet("column", "text", false, &[]),
    #[cfg(feature = "comm")]
    applet("comm", "text", false, &[]),
    #[cfg(feature = "compress")]
    applet("compress", "archive", true, &[]),
    #[cfg(feature = "cp")]
    applet("cp", "file", false, &[]),
    #[cfg(feature = "csplit")]
    applet("csplit", "text", false, &[]),
    #[cfg(feature = "cut")]
    applet(
        "cut",
        "text",
        true,
        &["--complement", "--output-delimiter", "--help"],
    ),
    #[cfg(feature = "date")]
    applet("date", "system", false, EXT_JSON_HELP),
    #[cfg(feature = "dc")]
    applet("dc", "misc", true, &[]),
    #[cfg(feature = "dd")]
    applet("dd", "file", true, &[]),
    #[cfg(feature = "df")]
    applet("df", "file", false, EXT_JSON_HELP),
    #[cfg(feature = "bsddialog")]
    applet("dialog", "misc", false, &[]),
    #[cfg(feature = "diff")]
    applet("diff", "text", false, EXT_JSON_HELP),
    #[cfg(feature = "dirname")]
    applet("dirname", "path", true, &[]),
    #[cfg(feature = "domainname")]
    applet("domainname", "system", false, &[]),
    #[cfg(feature = "du")]
    applet("du", "file", false, EXT_JSON_HELP),
    #[cfg(feature = "echo")]
    applet("echo", "misc", true, &[]),
    #[cfg(feature = "grep")]
    applet("egrep", "text", true, EXT_JSON_HELP),
    #[cfg(feature = "env")]
    applet("env", "process", false, &[]),
    #[cfg(feature = "envsubst")]
    applet("envsubst", "text", true, &[]),
    #[cfg(feature = "expand")]
    applet("expand", "text", true, EXT_UNICODE_HELP),
    #[cfg(feature = "expr")]
    applet("expr", "misc", false, &[]),
    #[cfg(feature = "factor")]
    applet("factor", "misc", true, &[]),
    #[cfg(feature = "false")]
    applet("false", "misc", false, &[]),
    #[cfg(feature = "grep")]
    applet("fgrep", "text", true, EXT_JSON_HELP),
    #[cfg(feature = "find")]
    applet("find", "file", false, EXT_JSON_HELP),
    #[cfg(feature = "fmt")]
    applet("fmt", "text", false, &[]),
    #[cfg(feature = "fold")]
    applet("fold", "text", true, EXT_UNICODE_HELP),
    #[cfg(feature = "fsync")]
    applet("fsync", "file", false, &[]),
    #[cfg(feature = "getconf")]
    applet("getconf", "system", false, &[]),
    #[cfg(feature = "getent")]
    applet("getent", "system", false, &[]),
    #[cfg(feature = "getopt")]
    applet("getopt", "misc", true, &[]),
    #[cfg(feature = "grep")]
    applet("grep", "text", true, EXT_JSON_HELP),
    #[cfg(feature = "id")]
    applet("groups", "system", false, &[]),
    #[cfg(feature = "gzip")]
    applet("gunzip", "archive", true, &[]),
    #[cfg(feature = "gzip")]
    applet("gzip", "archive", true, &[]),
    #[cfg(feature = "hexdump")]
    applet("hd", "misc", true, &[]),
    #[cfg(feature = "head")]
    applet("head", "text", true, EXT_COLOR_HELP),
    #[cfg(feature = "hexdump")]
    applet("hexdump", "misc", true, &[]),
    #[cfg(feature = "hostname")]
    applet("hostname", "system", false, EXT_JSON_HELP),
    #[cfg(feature = "id")]
    applet("id", "system", false, EXT_JSON_HELP),
    #[cfg(feature = "xinstall")]
    applet("install", "file", false, &[]),
    #[cfg(feature = "join")]
    applet("join", "text", false, &[]),
    #[cfg(feature = "jot")]
    applet("jot", "misc", true, &[]),
    #[cfg(feature = "kill")]
    applet("kill", "process", false, &[]),
    #[cfg(feature = "killall")]
    applet("killall", "process", false, &[]),
    #[cfg(feature = "less")]
    applet("less", "text", false, &["--md", "--markdown", "--help"]),
    #[cfg(feature = "ln")]
    applet("link", "file", false, &[]),
    #[cfg(feature = "ln")]
    applet("ln", "file", false, &[]),
    #[cfg(feature = "lockf")]
    applet("lockf", "process", false, &[]),
    #[cfg(feature = "logger")]
    applet("logger", "system", false, &[]),
    #[cfg(feature = "logname")]
    applet("logname", "system", true, &[]),
    #[cfg(feature = "look")]
    applet("look", "text", false, &[]),
    #[cfg(feature = "ls")]
    applet("ls", "file", false, EXT_JSON_HELP),
    #[cfg(feature = "md5")]
    applet("md5", "hash", true, EXT_JSON_HELP),
    #[cfg(feature = "md5")]
    applet("md5sum", "hash", true, EXT_JSON_HELP),
    #[cfg(feature = "mkdir")]
    applet("mkdir", "file", false, &[]),
    #[cfg(feature = "mkfifo")]
    applet("mkfifo", "file", false, &[]),
    #[cfg(feature = "mktemp")]
    applet("mktemp", "file", false, &[]),
    #[cfg(feature = "less")]
    applet("more", "text", false, &["--md", "--markdown", "--help"]),
    #[cfg(feature = "mv")]
    applet("mv", "file", false, &[]),
    #[cfg(feature = "nc")]
    applet("nc", "misc", false, &[]),
    #[cfg(feature = "ncal")]
    applet("ncal", "misc", false, &[]),
    #[cfg(feature = "nice")]
    applet("nice", "process", false, &[]),
    #[cfg(feature = "nl")]
    applet("nl", "text", true, &[]),
    #[cfg(feature = "nohup")]
    applet("nohup", "process", false, &[]),
    #[cfg(feature = "nologin")]
    applet("nologin", "system", false, &[]),
    #[cfg(feature = "nproc")]
    applet("nproc", "system", false, EXT_JSON_HELP),
    #[cfg(feature = "hexdump")]
    applet("od", "misc", true, &[]),
    #[cfg(feature = "paste")]
    applet("paste", "text", false, &[]),
    #[cfg(feature = "patch")]
    applet("patch", "text", false, &[]),
    #[cfg(feature = "pathchk")]
    applet("pathchk", "path", false, &[]),
    #[cfg(feature = "pkill")]
    applet("pgrep", "process", false, EXT_JSON_HELP),
    #[cfg(feature = "pkill")]
    applet("pkill", "process", false, &[]),
    #[cfg(feature = "pr")]
    applet("pr", "text", false, &[]),
    #[cfg(feature = "printenv")]
    applet("printenv", "process", true, &["--json", "--sort", "--help"]),
    #[cfg(feature = "printf")]
    applet("printf", "misc", false, &[]),
    #[cfg(feature = "ps")]
    applet("ps", "process", false, &["--json", "--tree", "--help"]),
    #[cfg(feature = "pwait")]
    applet("pwait", "process", false, &[]),
    #[cfg(feature = "pwd")]
    applet("pwd", "path", false, &[]),
    #[cfg(feature = "stat")]
    applet("readlink", "path", false, &[]),
    #[cfg(feature = "realpath")]
    applet("realpath", "path", false, &["--relative-to", "--help"]),
    #[cfg(feature = "renice")]
    applet("renice", "process", false, &[]),
    #[cfg(feature = "rev")]
    applet("rev", "text", false, &["--grapheme", "--help"]),
    #[cfg(feature = "grep")]
    applet("rgrep", "text", true, EXT_JSON_HELP),
    #[cfg(feature = "rm")]
    applet("rm", "file", false, &[]),
    #[cfg(feature = "rmdir")]
    applet("rmdir", "file", false, &[]),
    #[cfg(feature = "rosh")]
    applet("rosh", "misc", false, &["--help", "--version"]),
    #[cfg(feature = "rowatch")]
    applet("rowatch", "process", false, &["--help"]),
    #[cfg(feature = "rs")]
    applet("rs", "text", true, &[]),
    #[cfg(feature = "rustee")]
    applet("rustee", "misc", false, &["--help", "--version"]),
    #[cfg(feature = "script")]
    applet("script", "system", false, &[]),
    #[cfg(feature = "sed")]
    applet("sed", "text", true, &[]),
    #[cfg(feature = "seq")]
    applet("seq", "misc", true, &[]),
    #[cfg(feature = "md5")]
    applet("sha1", "hash", true, EXT_JSON_HELP),
    #[cfg(feature = "md5")]
    applet("sha1sum", "hash", true, EXT_JSON_HELP),
    #[cfg(feature = "md5")]
    applet("sha224", "hash", true, EXT_JSON_HELP),
    #[cfg(feature = "md5")]
    applet("sha224sum", "hash", true, EXT_JSON_HELP),
    #[cfg(feature = "md5")]
    applet("sha256", "hash", true, EXT_JSON_HELP),
    #[cfg(feature = "md5")]
    applet("sha256sum", "hash", true, EXT_JSON_HELP),
    #[cfg(feature = "md5")]
    applet("sha384", "hash", true, EXT_JSON_HELP),
    #[cfg(feature = "md5")]
    applet("sha384sum", "hash", true, EXT_JSON_HELP),
    #[cfg(feature = "md5")]
    applet("sha512", "hash", true, EXT_JSON_HELP),
    #[cfg(feature = "md5")]
    applet("sha512sum", "hash", true, EXT_JSON_HELP),
    #[cfg(feature = "sleep")]
    applet("sleep", "process", true, &["--until", "--help"]),
    #[cfg(feature = "sort")]
    applet("sort", "text", true, &[]),
    #[cfg(feature = "split")]
    applet("split", "text", false, &[]),
    #[cfg(feature = "stat")]
    applet("stat", "file", false, EXT_JSON_HELP),
    #[cfg(feature = "strings")]
    applet("strings", "text", true, &[]),
    #[cfg(feature = "stty")]
    applet("stty", "system", false, &[]),
    #[cfg(feature = "cksum")]
    applet("sum", "hash", true, &[]),
    #[cfg(feature = "sync")]
    applet("sync", "file", false, &[]),
    #[cfg(feature = "tabs")]
    applet("tabs", "system", false, &[]),
    #[cfg(feature = "tail")]
    applet("tail", "text", true, EXT_COLOR_HELP),
    #[cfg(feature = "tar")]
    applet("tar", "archive", false, &[]),
    #[cfg(feature = "tee")]
    applet("tee", "text", true, &[]),
    #[cfg(feature = "test")]
    applet("test", "misc", false, &[]),
    #[cfg(feature = "time")]
    applet("time", "process", false, &[]),
    #[cfg(feature = "timeout")]
    applet("timeout", "process", false, &[]),
    #[cfg(feature = "touch")]
    applet("touch", "file", false, &[]),
    #[cfg(feature = "tr")]
    applet("tr", "text", true, &[]),
    #[cfg(feature = "true")]
    applet("true", "misc", false, &[]),
    #[cfg(feature = "truncate")]
    applet("truncate", "file", false, &[]),
    #[cfg(feature = "ts")]
    applet("ts", "text", true, &[]),
    #[cfg(feature = "tsort")]
    applet(
        "tsort",
        "text",
        true,
        &["--unicode", "--json", "--dot", "--mermaid", "--help"],
    ),
    #[cfg(feature = "tty")]
    applet("tty", "system", false, &[]),
    #[cfg(feature = "uname")]
    applet("uname", "system", false, EXT_JSON_HELP),
    #[cfg(feature = "compress")]
    applet("uncompress", "archive", true, &[]),
    #[cfg(feature = "unexpand")]
    applet("unexpand", "text", true, EXT_UNICODE_HELP),
    #[cfg(feature = "uniq")]
    applet("uniq", "text", true, EXT_JSON_HELP),
    #[cfg(feature = "rm")]
    applet("unlink", "file", false, &[]),
    #[cfg(feature = "vis")]
    applet("unvis", "encode", true, &[]),
    #[cfg(feature = "xz")]
    applet("unxz", "archive", true, &[]),
    #[cfg(feature = "unzip")]
    applet("unzip", "archive", false, &["--encoding", "--help"]),
    #[cfg(feature = "zstd")]
    applet("unzstd", "archive", true, &[]),
    #[cfg(feature = "uptime")]
    applet("uptime", "system", false, EXT_JSON_HELP),
    #[cfg(feature = "bintrans")]
    applet("uudecode", "encode", true, &[]),
    #[cfg(feature = "bintrans")]
    applet("uuencode", "encode", true, &[]),
    #[cfg(feature = "uuidgen")]
    applet("uuidgen", "misc", false, &[]),
    #[cfg(feature = "vis")]
    applet("vis", "encode", true, &[]),
    #[cfg(feature = "wc")]
    applet("wc", "text", true, EXT_JSON_HELP),
    #[cfg(feature = "which")]
    applet("which", "path", false, &["--json", "--resolve", "--help"]),
    #[cfg(feature = "id")]
    applet("whoami", "system", false, &[]),
    #[cfg(feature = "xargs")]
    applet("xargs", "process", false, &[]),
    #[cfg(feature = "xz")]
    applet("xz", "archive", true, &[]),
    #[cfg(feature = "xz")]
    applet("xzcat", "archive", true, &[]),
    #[cfg(feature = "yes")]
    applet("yes", "misc", true, &[]),
    #[cfg(feature = "gzip")]
    applet("zcat", "archive", true, &[]),
    #[cfg(feature = "zstd")]
    applet("zstd", "archive", true, &[]),
    #[cfg(feature = "zstd")]
    applet("zstdcat", "archive", true, &[]),
];

#[cfg(feature = "rosh")]
fn run_rosh(args: &[OsString], posix_sh_mode: bool, login: bool) -> ExitCode {
    static META: std::sync::OnceLock<Vec<cmd_rosh::complete::AppletMeta>> =
        std::sync::OnceLock::new();
    let meta = META.get_or_init(|| {
        APPLETS
            .iter()
            .map(|a| cmd_rosh::complete::AppletMeta {
                name: a.name,
                category: a.category,
                extensions: a.extensions,
            })
            .collect()
    });
    if login {
        let mut login_args = Vec::with_capacity(args.len() + 1);
        login_args.push(OsString::from("-l"));
        login_args.extend(args.iter().cloned());
        cmd_rosh::run_with_integration(&login_args, Some(dispatch), meta.as_slice(), posix_sh_mode)
    } else {
        cmd_rosh::run_with_integration(args, Some(dispatch), meta.as_slice(), posix_sh_mode)
    }
}

fn dispatch(cmd: &str, args: &[OsString]) -> Option<ExitCode> {
    match cmd {
        #[cfg(feature = "test")]
        "[" => Some(cmd_test::run_bracket(args)),
        #[cfg(feature = "awk")]
        "awk" => Some(cmd_awk::run(args)),
        #[cfg(feature = "bintrans")]
        "b64decode" => Some(cmd_bintrans::run_uudecode(args, true)),
        #[cfg(feature = "bintrans")]
        "b64encode" => Some(cmd_bintrans::run_uuencode(args, true)),
        #[cfg(feature = "bintrans")]
        "base64" => Some(cmd_bintrans::run_base64(args)),
        #[cfg(feature = "basename")]
        "basename" => Some(cmd_basename::run(args)),
        #[cfg(feature = "bc")]
        "bc" => Some(cmd_bc::run(args)),
        #[cfg(feature = "bintrans")]
        "bintrans" => Some(cmd_bintrans::run(args)),
        #[cfg(feature = "bsddialog")]
        "bsddialog" | "dialog" => Some(cmd_bsddialog::run(args)),
        #[cfg(feature = "bzip2")]
        "bunzip2" => Some(cmd_bzip2::run_bunzip2(args)),
        #[cfg(feature = "bzip2")]
        "bzcat" => Some(cmd_bzip2::run_bzcat(args)),
        #[cfg(feature = "bzip2")]
        "bzip2" => Some(cmd_bzip2::run(args)),
        #[cfg(feature = "ncal")]
        "cal" => Some(cmd_ncal::run_cal(args)),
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
        #[cfg(feature = "clear")]
        "clear" => Some(cmd_clear::run(args)),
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
        #[cfg(feature = "compress")]
        "compress" => Some(cmd_compress::run(args)),
        #[cfg(feature = "cp")]
        "cp" => Some(cmd_cp::run(args)),
        #[cfg(feature = "csplit")]
        "csplit" => Some(cmd_csplit::run(args)),
        #[cfg(feature = "cut")]
        "cut" => Some(cmd_cut::run(args)),
        #[cfg(feature = "date")]
        "date" => Some(cmd_date::run(args)),
        #[cfg(feature = "dc")]
        "dc" => Some(cmd_dc::run(args)),
        #[cfg(feature = "dd")]
        "dd" => Some(cmd_dd::run(args)),
        #[cfg(feature = "df")]
        "df" => Some(cmd_df::run(args)),
        #[cfg(feature = "diff")]
        "diff" => Some(cmd_diff::run(args)),
        #[cfg(feature = "dirname")]
        "dirname" => Some(cmd_dirname::run(args)),
        #[cfg(feature = "domainname")]
        "domainname" => Some(cmd_domainname::run(args)),
        #[cfg(feature = "du")]
        "du" => Some(cmd_du::run(args)),
        #[cfg(feature = "echo")]
        "echo" => Some(cmd_echo::run(args)),
        #[cfg(feature = "grep")]
        "egrep" => Some(cmd_grep::run_egrep(args)),
        #[cfg(feature = "env")]
        "env" => Some(cmd_env::run(args)),
        #[cfg(feature = "envsubst")]
        "envsubst" => Some(cmd_envsubst::run(args)),
        #[cfg(feature = "expand")]
        "expand" => Some(cmd_expand::run(args)),
        #[cfg(feature = "expr")]
        "expr" => Some(cmd_expr::run(args)),
        #[cfg(feature = "factor")]
        "factor" => Some(cmd_factor::run(args)),
        #[cfg(feature = "false")]
        "false" => Some(cmd_false::run(args)),
        #[cfg(feature = "grep")]
        "fgrep" => Some(cmd_grep::run_fgrep(args)),
        #[cfg(feature = "grep")]
        "rgrep" => Some(cmd_grep::run_rgrep(args)),
        #[cfg(feature = "find")]
        "find" => Some(cmd_find::run(args)),
        #[cfg(feature = "fmt")]
        "fmt" => Some(cmd_fmt::run(args)),
        #[cfg(feature = "fold")]
        "fold" => Some(cmd_fold::run(args)),
        #[cfg(feature = "fsync")]
        "fsync" => Some(cmd_fsync::run(args)),
        #[cfg(feature = "getconf")]
        "getconf" => Some(cmd_getconf::run(args)),
        #[cfg(feature = "getent")]
        "getent" => Some(cmd_getent::run(args)),
        #[cfg(feature = "getopt")]
        "getopt" => Some(cmd_getopt::run(args)),
        #[cfg(feature = "grep")]
        "grep" => Some(cmd_grep::run(args)),
        #[cfg(feature = "id")]
        "groups" => Some(cmd_id::run_groups(args)),
        #[cfg(feature = "gzip")]
        "gunzip" => Some(cmd_gzip::run_gunzip(args)),
        #[cfg(feature = "gzip")]
        "gzip" => Some(cmd_gzip::run(args)),
        #[cfg(feature = "hexdump")]
        "hd" => Some(cmd_hexdump::run_hd(args)),
        #[cfg(feature = "head")]
        "head" => Some(cmd_head::run(args)),
        #[cfg(feature = "hexdump")]
        "hexdump" => Some(cmd_hexdump::run(args)),
        #[cfg(feature = "hostname")]
        "hostname" => Some(cmd_hostname::run(args)),
        #[cfg(feature = "id")]
        "id" => Some(cmd_id::run(args)),
        #[cfg(feature = "xinstall")]
        "install" => Some(cmd_xinstall::run(args)),
        #[cfg(feature = "join")]
        "join" => Some(cmd_join::run(args)),
        #[cfg(feature = "jot")]
        "jot" => Some(cmd_jot::run(args)),
        #[cfg(feature = "kill")]
        "kill" => Some(cmd_kill::run(args)),
        #[cfg(feature = "killall")]
        "killall" => Some(cmd_killall::run(args)),
        #[cfg(feature = "less")]
        "less" => Some(cmd_less::run(args)),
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
        #[cfg(feature = "ls")]
        "ls" => Some(cmd_ls::run(args)),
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
        #[cfg(feature = "less")]
        "more" => Some(cmd_less::run_more(args)),
        #[cfg(feature = "mv")]
        "mv" => Some(cmd_mv::run(args)),
        #[cfg(feature = "nc")]
        "nc" => Some(cmd_nc::run(args)),
        #[cfg(feature = "ncal")]
        "ncal" => Some(cmd_ncal::run(args)),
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
        #[cfg(feature = "hexdump")]
        "od" => Some(cmd_hexdump::run_od(args)),
        #[cfg(feature = "paste")]
        "paste" => Some(cmd_paste::run(args)),
        #[cfg(feature = "patch")]
        "patch" => Some(cmd_patch::run(args)),
        #[cfg(feature = "pathchk")]
        "pathchk" => Some(cmd_pathchk::run(args)),
        #[cfg(feature = "pkill")]
        "pgrep" => Some(cmd_pkill::run_pgrep(args)),
        #[cfg(feature = "pkill")]
        "pkill" => Some(cmd_pkill::run_pkill(args)),
        #[cfg(feature = "pr")]
        "pr" => Some(cmd_pr::run(args)),
        #[cfg(feature = "printenv")]
        "printenv" => Some(cmd_printenv::run(args)),
        #[cfg(feature = "printf")]
        "printf" => Some(cmd_printf::run(args)),
        #[cfg(feature = "ps")]
        "ps" => Some(cmd_ps::run(args)),
        #[cfg(feature = "pwait")]
        "pwait" => Some(cmd_pwait::run(args)),
        #[cfg(feature = "pwd")]
        "pwd" => Some(cmd_pwd::run(args)),
        #[cfg(feature = "stat")]
        "readlink" => Some(cmd_stat::run_readlink(args)),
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
        #[cfg(feature = "rosh")]
        "rosh" => Some(run_rosh(args, false, false)),
        #[cfg(feature = "rosh")]
        "-rosh" => Some(run_rosh(args, false, true)),
        #[cfg(feature = "rosh")]
        "sh" => Some(run_rosh(args, true, false)),
        #[cfg(feature = "rosh")]
        "-sh" => Some(run_rosh(args, true, true)),
        #[cfg(feature = "rowatch")]
        "rowatch" => Some(cmd_rowatch::run(args)),
        #[cfg(feature = "rs")]
        "rs" => Some(cmd_rs::run(args)),
        #[cfg(feature = "rustee")]
        "rustee" => Some(cmd_rustee::run(args)),
        #[cfg(feature = "script")]
        "script" => Some(cmd_script::run(args)),
        #[cfg(feature = "sed")]
        "sed" => Some(cmd_sed::run(args)),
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
        #[cfg(feature = "sort")]
        "sort" => Some(cmd_sort::run(args)),
        #[cfg(feature = "split")]
        "split" => Some(cmd_split::run(args)),
        #[cfg(feature = "stat")]
        "stat" => Some(cmd_stat::run(args)),
        #[cfg(feature = "strings")]
        "strings" => Some(cmd_strings::run(args)),
        #[cfg(feature = "stty")]
        "stty" => Some(cmd_stty::run(args)),
        #[cfg(feature = "cksum")]
        "sum" => Some(cmd_cksum::run_sum(args)),
        #[cfg(feature = "sync")]
        "sync" => Some(cmd_sync::run(args)),
        #[cfg(feature = "tabs")]
        "tabs" => Some(cmd_tabs::run(args)),
        #[cfg(feature = "tail")]
        "tail" => Some(cmd_tail::run(args)),
        #[cfg(feature = "tar")]
        "tar" => Some(cmd_tar::run(args)),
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
        #[cfg(feature = "ts")]
        "ts" => Some(cmd_ts::run(args)),
        #[cfg(feature = "tsort")]
        "tsort" => Some(cmd_tsort::run(args)),
        #[cfg(feature = "tty")]
        "tty" => Some(cmd_tty::run(args)),
        #[cfg(feature = "uname")]
        "uname" => Some(cmd_uname::run(args)),
        #[cfg(feature = "compress")]
        "uncompress" => Some(cmd_compress::run_uncompress(args)),
        #[cfg(feature = "unexpand")]
        "unexpand" => Some(cmd_unexpand::run(args)),
        #[cfg(feature = "uniq")]
        "uniq" => Some(cmd_uniq::run(args)),
        #[cfg(feature = "rm")]
        "unlink" => Some(cmd_rm::run_unlink(args)),
        #[cfg(feature = "vis")]
        "unvis" => Some(cmd_vis::run_unvis(args)),
        #[cfg(feature = "xz")]
        "unxz" => Some(cmd_xz::run_unxz(args)),
        #[cfg(feature = "unzip")]
        "unzip" => Some(cmd_unzip::run(args)),
        #[cfg(feature = "zstd")]
        "unzstd" => Some(cmd_zstd::run_unzstd(args)),
        #[cfg(feature = "uptime")]
        "uptime" => Some(cmd_uptime::run(args)),
        #[cfg(feature = "bintrans")]
        "uudecode" => Some(cmd_bintrans::run_uudecode(args, false)),
        #[cfg(feature = "bintrans")]
        "uuencode" => Some(cmd_bintrans::run_uuencode(args, false)),
        #[cfg(feature = "uuidgen")]
        "uuidgen" => Some(cmd_uuidgen::run(args)),
        #[cfg(feature = "vis")]
        "vis" => Some(cmd_vis::run_vis(args)),
        #[cfg(feature = "wc")]
        "wc" => Some(cmd_wc::run(args)),
        #[cfg(feature = "which")]
        "which" => Some(cmd_which::run(args)),
        #[cfg(feature = "id")]
        "whoami" => Some(cmd_id::run_whoami(args)),
        #[cfg(feature = "xargs")]
        "xargs" => Some(cmd_xargs::run(args)),
        #[cfg(feature = "xz")]
        "xz" => Some(cmd_xz::run(args)),
        #[cfg(feature = "xz")]
        "xzcat" => Some(cmd_xz::run_xzcat(args)),
        #[cfg(feature = "yes")]
        "yes" => Some(cmd_yes::run(args)),
        #[cfg(feature = "gzip")]
        "zcat" => Some(cmd_gzip::run_zcat(args)),
        #[cfg(feature = "zstd")]
        "zstd" => Some(cmd_zstd::run(args)),
        #[cfg(feature = "zstd")]
        "zstdcat" => Some(cmd_zstd::run_zstdcat(args)),
        _ => None,
    }
}

#[derive(Debug, PartialEq, Eq)]
struct ListOptions {
    long: bool,
    version: bool,
    json: bool,
    only_extensions: bool,
}

fn parse_list_args(args: &[OsString]) -> Result<ListOptions, ()> {
    let mut long = false;
    let mut version = false;
    let mut json = false;
    let mut only_extensions = false;

    for arg in args {
        match arg.to_str() {
            Some("-l" | "--long") => long = true,
            Some("-v" | "--version") => version = true,
            Some("--json") => json = true,
            Some("--extensions") => only_extensions = true,
            _ => return Err(()),
        }
    }

    Ok(ListOptions {
        long,
        version,
        json,
        only_extensions,
    })
}

fn format_applets_json(applets: &[&AppletInfo]) -> String {
    let mut out = String::from("[\n");
    for (idx, a) in applets.iter().enumerate() {
        out.push_str("  {\"name\":");
        out.push_str(&json_quote(a.name));
        out.push_str(",\"version\":");
        out.push_str(&json_quote(applet_version(a.name)));
        out.push_str(",\"category\":");
        out.push_str(&json_quote(a.category));
        out.push_str(",\"capsicum\":");
        out.push_str(if a.capsicum { "true" } else { "false" });
        out.push_str(",\"extensions\":[");
        for (i, ext) in a.extensions.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str(&json_quote(ext));
        }
        out.push_str("]}");
        if idx + 1 < applets.len() {
            out.push(',');
        }
        out.push('\n');
    }
    out.push(']');
    out
}

fn list_applets(args: &[OsString]) -> ExitCode {
    let opts = match parse_list_args(args) {
        Ok(o) => o,
        Err(()) => {
            eprintln!("usage: robust --list [-l|--long] [-v|--version] [--json] [--extensions]");
            return ExitCode::FAILURE;
        }
    };

    let filtered: Vec<&AppletInfo> = APPLETS
        .iter()
        .filter(|a| !opts.only_extensions || !a.extensions.is_empty())
        .collect();

    let mut out = std::io::stdout().lock();
    use std::io::Write as _;

    if opts.json {
        let _ = writeln!(out, "{}", format_applets_json(&filtered));
        return ExitCode::SUCCESS;
    }

    if opts.long {
        let name_w = filtered
            .iter()
            .map(|a| a.name.len())
            .max()
            .unwrap_or(6)
            .max(6);
        let ver_w = filtered
            .iter()
            .map(|a| applet_version(a.name).len())
            .max()
            .unwrap_or(7)
            .max(7);
        let cat_w = filtered
            .iter()
            .map(|a| a.category.len())
            .max()
            .unwrap_or(8)
            .max(8);
        if writeln!(
            out,
            "{:<name_w$}  {:<ver_w$}  {:<cat_w$}  {:<8}  EXTENSIONS",
            "APPLET", "VERSION", "CATEGORY", "CAPSICUM"
        )
        .is_err()
        {
            return ExitCode::SUCCESS;
        }
        for a in &filtered {
            let cap = if a.capsicum { "yes" } else { "no" };
            let exts = if a.extensions.is_empty() {
                "-".to_string()
            } else {
                a.extensions.join(", ")
            };
            if writeln!(
                out,
                "{:<name_w$}  {:<ver_w$}  {:<cat_w$}  {:<8}  {}",
                a.name,
                applet_version(a.name),
                a.category,
                cap,
                exts
            )
            .is_err()
            {
                return ExitCode::SUCCESS;
            }
        }
        return ExitCode::SUCCESS;
    }

    if opts.version {
        let name_w = filtered
            .iter()
            .map(|a| a.name.len())
            .max()
            .unwrap_or(6)
            .max(6);
        for a in &filtered {
            if writeln!(out, "{:<name_w$}  {}", a.name, applet_version(a.name)).is_err() {
                return ExitCode::SUCCESS;
            }
        }
        return ExitCode::SUCCESS;
    }

    for a in &filtered {
        if writeln!(out, "{}", a.name).is_err() {
            return ExitCode::SUCCESS;
        }
    }
    ExitCode::SUCCESS
}

const WRAPPER_HEADER: &str = "#!/bin/sh\n# robust-wrapper:";

fn is_known_applet(name: &str) -> bool {
    APPLETS.binary_search_by_key(&name, |a| a.name).is_ok()
}

/// Resolve an `argv[0]` basename to a compiled-in applet name.
/// Exact matches take precedence (e.g. `rosh`, `rowatch`); otherwise a leading
/// `ro` prefix is stripped (e.g. `roless` -> `less`, `rosort` -> `sort`).
fn resolve_argv0_applet(prog_name: &str) -> Option<&str> {
    if is_known_applet(prog_name) {
        return Some(prog_name);
    }
    if let Some(stripped) = prog_name.strip_prefix("ro") {
        if !stripped.is_empty() && is_known_applet(stripped) {
            return Some(stripped);
        }
    }
    None
}

/// Returns true if a symlink named `link_name` pointing to `robust` will
/// dispatch directly to `applet_name` via `argv[0]` without a shell wrapper.
fn can_use_symlink(applet_name: &str, link_name: &str) -> bool {
    if link_name == applet_name {
        return true;
    }
    if let Some(stripped) = link_name.strip_prefix("ro") {
        stripped == applet_name && !is_known_applet(link_name)
    } else {
        false
    }
}

fn is_valid_entry_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains('/') && !name.contains('\0')
}

#[derive(Debug, PartialEq, Eq)]
struct InstallOptions {
    dir: PathBuf,
    force: bool,
    copy_self: bool,
    prefix: String,
    specs: Vec<String>,
}

fn parse_install_args(args: &[OsString]) -> Result<InstallOptions, ()> {
    let mut force = false;
    let mut copy_self = false;
    let mut prefix = String::new();
    let mut specs: Vec<String> = Vec::new();
    let mut dir: Option<PathBuf> = None;
    let mut parsing_opts = true;
    let mut i = 0;

    while i < args.len() {
        let arg = &args[i];
        if parsing_opts {
            if let Some(s) = arg.to_str() {
                if s == "--" {
                    parsing_opts = false;
                    i += 1;
                    continue;
                }
                if s == "-f" || s == "--force" {
                    force = true;
                    i += 1;
                    continue;
                }
                if s == "--copy" {
                    copy_self = true;
                    i += 1;
                    continue;
                }
                if s == "--prefix" {
                    i += 1;
                    let val = args.get(i).and_then(|v| v.to_str()).ok_or(())?;
                    if val.contains('/') || val.contains('\0') {
                        return Err(());
                    }
                    prefix = val.to_string();
                    i += 1;
                    continue;
                }
                if let Some(val) = s.strip_prefix("--prefix=") {
                    if val.contains('/') || val.contains('\0') {
                        return Err(());
                    }
                    prefix = val.to_string();
                    i += 1;
                    continue;
                }
                if s == "--only" {
                    i += 1;
                    let val = args.get(i).and_then(|v| v.to_str()).ok_or(())?;
                    for item in val.split(',').filter(|x| !x.is_empty()) {
                        specs.push(item.to_string());
                    }
                    i += 1;
                    continue;
                }
                if let Some(val) = s.strip_prefix("--only=") {
                    for item in val.split(',').filter(|x| !x.is_empty()) {
                        specs.push(item.to_string());
                    }
                    i += 1;
                    continue;
                }
                if s.starts_with('-') && s.len() > 1 {
                    return Err(());
                }
            }
            parsing_opts = false;
        }
        if dir.is_none() {
            dir = Some(PathBuf::from(arg));
        } else {
            let s = arg.to_str().ok_or(())?;
            specs.push(s.to_string());
        }
        i += 1;
    }

    let dir = dir.ok_or(())?;
    Ok(InstallOptions {
        dir,
        force,
        copy_self,
        prefix,
        specs,
    })
}

fn sh_single_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for ch in s.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

fn create_wrapper(target: &Path, applet_name: &str, wrapper_path: &Path) -> std::io::Result<()> {
    let quoted_applet = sh_single_quote(applet_name);
    let exec_line = if target == Path::new("robust") {
        format!("exec \"$(dirname \"$0\")/robust\" {quoted_applet} \"$@\"\n")
    } else {
        let exe_str = target.to_string_lossy();
        format!("exec {} {quoted_applet} \"$@\"\n", sh_single_quote(&exe_str))
    };
    let body = format!("{WRAPPER_HEADER} {applet_name}\n{exec_line}");
    fs::write(wrapper_path, body)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(wrapper_path, fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

fn is_robust_wrapper(path: &Path) -> bool {
    use std::io::Read as _;
    let Ok(mut f) = fs::File::open(path) else {
        return false;
    };
    let mut buf = [0u8; 64];
    let Ok(n) = f.read(&mut buf) else {
        return false;
    };
    buf[..n].starts_with(WRAPPER_HEADER.as_bytes())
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
            eprintln!("usage: robust --install [-f|--force] [--copy] [--prefix <prefix>] [--only <list>] <dir> [applet[=alias] ...]");
            return ExitCode::FAILURE;
        }
    };

    // Resolve (applet_name, link_name) plan before touching the filesystem
    let mut plan: Vec<(String, String)> = Vec::new();
    if opts.specs.is_empty() {
        for applet in APPLETS {
            let link_name = format!("{}{}", opts.prefix, applet.name);
            plan.push((applet.name.to_string(), link_name));
        }
    } else {
        for spec in &opts.specs {
            let (applet_name, link_name) = match spec.split_once('=') {
                Some((a, alias)) => (a, alias.to_string()),
                None => (spec.as_str(), format!("{}{}", opts.prefix, spec)),
            };
            if !is_known_applet(applet_name) {
                eprintln!("robust: unknown applet: {applet_name}");
                return ExitCode::FAILURE;
            }
            if !is_valid_entry_name(&link_name) {
                eprintln!("robust: invalid install name: {link_name}");
                return ExitCode::FAILURE;
            }
            plan.push((applet_name.to_string(), link_name));
        }
    }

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
    for (applet_name, link_name) in &plan {
        let link_path = opts.dir.join(link_name);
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
        let res = if can_use_symlink(applet_name, link_name) {
            create_symlink(&target, &link_path)
        } else {
            create_wrapper(&target, applet_name, &link_path)
        };
        if let Err(e) = res {
            eprintln!("robust: {}: {e}", link_path.display());
            exit_code = ExitCode::FAILURE;
        }
    }

    exit_code
}

#[derive(Debug, PartialEq, Eq)]
struct UninstallOptions {
    dir: PathBuf,
    prefix: Option<String>,
    names: Vec<String>,
}

fn parse_uninstall_args(args: &[OsString]) -> Result<UninstallOptions, ()> {
    let mut prefix: Option<String> = None;
    let mut dir: Option<PathBuf> = None;
    let mut names: Vec<String> = Vec::new();
    let mut parsing_opts = true;
    let mut i = 0;

    while i < args.len() {
        let arg = &args[i];
        if parsing_opts {
            if let Some(s) = arg.to_str() {
                if s == "--" {
                    parsing_opts = false;
                    i += 1;
                    continue;
                }
                if s == "--prefix" {
                    i += 1;
                    let val = args.get(i).and_then(|v| v.to_str()).ok_or(())?;
                    if val.contains('/') || val.contains('\0') {
                        return Err(());
                    }
                    prefix = Some(val.to_string());
                    i += 1;
                    continue;
                }
                if let Some(val) = s.strip_prefix("--prefix=") {
                    if val.contains('/') || val.contains('\0') {
                        return Err(());
                    }
                    prefix = Some(val.to_string());
                    i += 1;
                    continue;
                }
                if s.starts_with('-') && s.len() > 1 {
                    return Err(());
                }
            }
            parsing_opts = false;
        }
        if dir.is_none() {
            dir = Some(PathBuf::from(arg));
        } else {
            let s = arg.to_str().ok_or(())?;
            if !is_valid_entry_name(s) {
                return Err(());
            }
            names.push(s.to_string());
        }
        i += 1;
    }

    let dir = dir.ok_or(())?;
    Ok(UninstallOptions { dir, prefix, names })
}

fn try_remove_robust_entry(
    entry_path: &Path,
    exe: Option<&PathBuf>,
    require_known_symlink_name: bool,
) -> Result<bool, std::io::Error> {
    let Ok(meta) = fs::symlink_metadata(entry_path) else {
        return Ok(false);
    };
    if meta.file_type().is_symlink() {
        if require_known_symlink_name {
            let Some(fname) = entry_path.file_name().and_then(|s| s.to_str()) else {
                return Ok(false);
            };
            if resolve_argv0_applet(fname).is_none() {
                return Ok(false);
            }
        }
        let Ok(target) = fs::read_link(entry_path) else {
            return Ok(false);
        };
        let is_robust_link = target.file_name().and_then(|s| s.to_str()) == Some("robust")
            || exe.is_some_and(|e| fs::canonicalize(entry_path).ok().as_ref() == Some(e));
        if is_robust_link {
            fs::remove_file(entry_path)?;
            return Ok(true);
        }
    } else if meta.file_type().is_file() && is_robust_wrapper(entry_path) {
        fs::remove_file(entry_path)?;
        return Ok(true);
    }
    Ok(false)
}

fn uninstall_applets(args: &[OsString]) -> ExitCode {
    let opts = match parse_uninstall_args(args) {
        Ok(o) => o,
        Err(()) => {
            eprintln!("usage: robust --uninstall [--prefix <prefix>] <dir> [name ...]");
            return ExitCode::FAILURE;
        }
    };
    let dir = opts.dir.as_path();
    if !dir.is_dir() {
        eprintln!("robust: {}: not a directory", dir.display());
        return ExitCode::FAILURE;
    }

    let exe = env::current_exe().and_then(fs::canonicalize).ok();
    let mut removed = 0usize;
    let mut exit_code = ExitCode::SUCCESS;

    if !opts.names.is_empty() {
        for name in &opts.names {
            let entry_path = dir.join(name);
            match try_remove_robust_entry(&entry_path, exe.as_ref(), false) {
                Ok(true) => removed += 1,
                Ok(false) => {}
                Err(e) => {
                    eprintln!("robust: {}: {e}", entry_path.display());
                    exit_code = ExitCode::FAILURE;
                }
            }
        }
    } else if let Some(ref pfx) = opts.prefix {
        for applet in APPLETS {
            let entry_path = dir.join(format!("{pfx}{}", applet.name));
            match try_remove_robust_entry(&entry_path, exe.as_ref(), false) {
                Ok(true) => removed += 1,
                Ok(false) => {}
                Err(e) => {
                    eprintln!("robust: {}: {e}", entry_path.display());
                    exit_code = ExitCode::FAILURE;
                }
            }
        }
    } else {
        match fs::read_dir(dir) {
            Ok(rd) => {
                for entry in rd.flatten() {
                    let entry_path = entry.path();
                    match try_remove_robust_entry(&entry_path, exe.as_ref(), true) {
                        Ok(true) => removed += 1,
                        Ok(false) => {}
                        Err(e) => {
                            eprintln!("robust: {}: {e}", entry_path.display());
                            exit_code = ExitCode::FAILURE;
                        }
                    }
                }
            }
            Err(e) => {
                eprintln!("robust: {}: {e}", dir.display());
                return ExitCode::FAILURE;
            }
        }
    }

    println!("removed {removed} applet link/wrapper(s) from {}", dir.display());
    exit_code
}

fn print_info(args: &[OsString]) -> ExitCode {
    let json = match args {
        [] => false,
        [arg] if arg.to_str() == Some("--json") => true,
        _ => {
            eprintln!("usage: robust --info [--json]");
            return ExitCode::FAILURE;
        }
    };

    let version = env!("CARGO_PKG_VERSION");
    let target = format!("{}-{}", env::consts::ARCH, env::consts::OS);
    let capsicum_compiled = cfg!(target_os = "freebsd");
    let total = APPLETS.len();
    let with_ext = APPLETS.iter().filter(|a| !a.extensions.is_empty()).count();
    let with_cap = APPLETS.iter().filter(|a| a.capsicum).count();

    if json {
        println!(
            "{{\"version\":{},\"target\":{},\"capsicum\":{},\"applets\":{},\"applets_with_extensions\":{},\"applets_with_capsicum\":{}}}",
            json_quote(version),
            json_quote(&target),
            capsicum_compiled,
            total,
            with_ext,
            with_cap
        );
    } else {
        println!("ROBUST {version}");
        println!("  target:   {target}");
        println!(
            "  capsicum: {}",
            if capsicum_compiled {
                "enabled (FreeBSD)"
            } else {
                "disabled (non-FreeBSD)"
            }
        );
        println!("  applets:  {total} (extensions: {with_ext}, capsicum: {with_cap})");
    }
    ExitCode::SUCCESS
}

fn print_usage() {
    eprintln!("usage: robust <command> [args...]");
    eprintln!("       robust --list [-l|--long] [-v|--version] [--json] [--extensions]");
    eprintln!("       robust --info [--json]");
    eprintln!("       robust --install [-f|--force] [--copy] [--prefix <pfx>] [--only <list>] <dir> [applet[=alias] ...]");
    eprintln!("       robust --uninstall [--prefix <pfx>] <dir> [name ...]");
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
    println!("  robust --list [-l|--long] [-v|--version] [--json] [--extensions]");
    println!("  robust --info [--json]");
    println!("  robust --install [-f|--force] [--copy] [--prefix <pfx>] [--only <list>] <dir> [applet[=alias] ...]");
    println!("  robust --uninstall [--prefix <pfx>] <dir> [name ...]");
    println!("  robust -h | --help");
    println!("  robust -v | --version");
    println!();
    println!("Options:");
    println!("  --list [opts]            List compiled-in applets");
    println!("    -l, --long               Show table with version, category, Capsicum, and extensions");
    println!("    -v, --version            Show each applet alongside its crate version");
    println!("    --json                   Output applet list as JSON");
    println!("    --extensions             Show only applets with ROBUST extensions");
    println!("  --info [--json]          Show build info, Capsicum status, and applet counts");
    println!("  --install [opts] <dir> [applet[=alias] ...]");
    println!("                           Create applet symlinks (or exec wrappers for custom aliases)");
    println!("    -f, --force              Overwrite existing symlinks/files");
    println!("    --copy                   Copy robust binary into <dir> and link relatively");
    println!("    --prefix <pfx>           Prepend <pfx> to installed names (`ro` uses native symlinks)");
    println!("    --only <a,b,...>         Install only the specified applets (comma-separated)");
    println!("  --uninstall [--prefix <pfx>] <dir> [name ...]");
    println!("                           Safely remove ROBUST applet symlinks and wrappers from <dir>");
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

fn run_embedded_script(script: &str, prog_name: &str, user_args: &[OsString]) -> ExitCode {
    #[cfg(unix)]
    unsafe {
        if libc::getuid() != libc::geteuid() || libc::getgid() != libc::getegid() {
            eprintln!("{prog_name}: refusing to execute embedded script under setuid/setgid");
            return ExitCode::FAILURE;
        }
    }

    let inspect_flag = user_args
        .first()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s == "--robust-inspect");
    if env::var_os("ROBUST_INSPECT").is_some() || inspect_flag {
        use std::io::Write as _;
        let mut out = std::io::stdout().lock();
        let name = EMBEDDED_SCRIPT_NAME.unwrap_or("embedded.sh");
        let _ = writeln!(out, "ROBUST Embedded Bundle Inspection");
        let _ = writeln!(out, "  version: {}", env!("CARGO_PKG_VERSION"));
        let _ = writeln!(out, "  script:  {name} ({} bytes)", script.len());
        let applet_names: Vec<&str> = APPLETS.iter().map(|a| a.name).collect();
        let _ = writeln!(
            out,
            "  applets: {} ({})",
            applet_names.len(),
            applet_names.join(", ")
        );
        let _ = writeln!(out, "--- BEGIN EMBEDDED SCRIPT ---");
        let _ = write!(out, "{script}");
        if !script.ends_with('\n') {
            let _ = writeln!(out);
        }
        let _ = writeln!(out, "--- END EMBEDDED SCRIPT ---");
        return ExitCode::SUCCESS;
    }

    #[cfg(feature = "rosh")]
    {
        let mut rosh_args: Vec<OsString> = Vec::with_capacity(user_args.len() + 3);
        rosh_args.push(OsString::from("-c"));
        rosh_args.push(OsString::from(script));
        rosh_args.push(OsString::from(prog_name));
        rosh_args.extend(user_args.iter().cloned());
        run_rosh(&rosh_args, false, false)
    }
    #[cfg(not(feature = "rosh"))]
    {
        let _ = (script, user_args);
        eprintln!("{prog_name}: embedded script requires the `rosh` feature");
        ExitCode::FAILURE
    }
}

fn main() -> ExitCode {
    let args: Vec<OsString> = env::args_os().collect();

    // argv[0] からファイル名部分を取り出す
    let prog_name = args
        .first()
        .and_then(|s| Path::new(s).file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("robust");

    #[cfg(unix)]
    unsafe {
        // Restore default SIGPIPE behavior only if the parent process did not
        // explicitly ignore SIGPIPE (e.g., `trap "" PIPE`), so both `yes | head`
        // and `EPIPE` error-reporting tests work accurately.
        if !SIGPIPE_INHERITED_IGN.load(std::sync::atomic::Ordering::Relaxed) {
            libc::signal(libc::SIGPIPE, libc::SIG_DFL);
        }
    }

    // 0. コンパイル時埋め込みスクリプトが設定されている場合は専用バンドルとして起動
    if let Some(script) = EMBEDDED_SCRIPT {
        return run_embedded_script(script, prog_name, &args[1..]);
    }

    // 1. シンボリックリンク経由（例: ./cat file.txt, ./roless README.md）
    //    `robust` やジャンル別バイナリ `robust-*` として起動された場合はドライバ扱い
    if prog_name != "robust" && !prog_name.starts_with("robust-") {
        if let Some(code) = dispatch(prog_name, &args[1..]) {
            return code;
        }
        if let Some(stripped) = prog_name.strip_prefix("ro") {
            if !stripped.is_empty() {
                if let Some(code) = dispatch(stripped, &args[1..]) {
                    return code;
                }
            }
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
                    return list_applets(&args[2..]);
                }
                "--info" => {
                    return print_info(&args[2..]);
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
                prefix: String::new(),
                specs: vec![],
            })
        );
        assert_eq!(
            parse_install_args(&args(&["-f", "--copy", "--prefix", "ro", "/tmp/bin"])),
            Ok(InstallOptions {
                dir: PathBuf::from("/tmp/bin"),
                force: true,
                copy_self: true,
                prefix: "ro".into(),
                specs: vec![],
            })
        );
        assert_eq!(
            parse_install_args(&args(&[
                "--only=less,sort",
                "/tmp/bin",
                "ls=rols",
                "less=mdview"
            ])),
            Ok(InstallOptions {
                dir: PathBuf::from("/tmp/bin"),
                force: false,
                copy_self: false,
                prefix: String::new(),
                specs: vec![
                    "less".into(),
                    "sort".into(),
                    "ls=rols".into(),
                    "less=mdview".into(),
                ],
            })
        );
        assert_eq!(
            parse_install_args(&args(&["--force", "--", "-dir"])),
            Ok(InstallOptions {
                dir: PathBuf::from("-dir"),
                force: true,
                copy_self: false,
                prefix: String::new(),
                specs: vec![],
            })
        );
        assert!(parse_install_args(&args(&[])).is_err());
        assert!(parse_install_args(&args(&["--prefix", "a/b", "/a"])).is_err());
        assert!(parse_install_args(&args(&["--unknown", "/a"])).is_err());
    }

    #[test]
    fn parse_uninstall_options() {
        let args = |xs: &[&str]| xs.iter().map(OsString::from).collect::<Vec<_>>();

        assert_eq!(
            parse_uninstall_args(&args(&["/tmp/bin"])),
            Ok(UninstallOptions {
                dir: PathBuf::from("/tmp/bin"),
                prefix: None,
                names: vec![],
            })
        );
        assert_eq!(
            parse_uninstall_args(&args(&["--prefix=ro", "/tmp/bin"])),
            Ok(UninstallOptions {
                dir: PathBuf::from("/tmp/bin"),
                prefix: Some("ro".into()),
                names: vec![],
            })
        );
        assert_eq!(
            parse_uninstall_args(&args(&["/tmp/bin", "roless", "mdview"])),
            Ok(UninstallOptions {
                dir: PathBuf::from("/tmp/bin"),
                prefix: None,
                names: vec!["roless".into(), "mdview".into()],
            })
        );
        assert!(parse_uninstall_args(&args(&[])).is_err());
        assert!(parse_uninstall_args(&args(&["/tmp/bin", "../bad"])).is_err());
    }

    #[test]
    fn ro_prefix_and_symlink_eligibility() {
        assert_eq!(resolve_argv0_applet("less"), Some("less"));
        assert_eq!(resolve_argv0_applet("roless"), Some("less"));
        assert_eq!(resolve_argv0_applet("rosh"), Some("rosh"));
        assert_eq!(resolve_argv0_applet("rorosh"), Some("rosh"));
        assert_eq!(resolve_argv0_applet("rowatch"), Some("rowatch"));
        assert_eq!(resolve_argv0_applet("ro"), None);
        assert_eq!(resolve_argv0_applet("mdview"), None);

        assert!(can_use_symlink("less", "less"));
        assert!(can_use_symlink("less", "roless"));
        assert!(can_use_symlink("rosh", "rorosh"));
        assert!(!can_use_symlink("less", "mdview"));
        assert!(!can_use_symlink("less", "r-less"));
    }

    #[test]
    fn parse_list_options() {
        let args = |xs: &[&str]| xs.iter().map(OsString::from).collect::<Vec<_>>();

        assert_eq!(
            parse_list_args(&args(&[])),
            Ok(ListOptions {
                long: false,
                version: false,
                json: false,
                only_extensions: false,
            })
        );
        assert_eq!(
            parse_list_args(&args(&["-l", "--extensions"])),
            Ok(ListOptions {
                long: true,
                version: false,
                json: false,
                only_extensions: true,
            })
        );
        assert_eq!(
            parse_list_args(&args(&["--version"])),
            Ok(ListOptions {
                long: false,
                version: true,
                json: false,
                only_extensions: false,
            })
        );
        assert_eq!(
            parse_list_args(&args(&["--json", "--extensions"])),
            Ok(ListOptions {
                long: false,
                version: false,
                json: true,
                only_extensions: true,
            })
        );
        assert!(parse_list_args(&args(&["--unknown"])).is_err());
    }

    #[test]
    fn applets_sorted_and_unique() {
        for w in APPLETS.windows(2) {
            assert!(
                w[0].name < w[1].name,
                "APPLETS not strictly sorted: {} >= {}",
                w[0].name,
                w[1].name
            );
        }
    }

    #[test]
    fn format_json_structure() {
        let sample = vec![&APPLETS[0]];
        let json = format_applets_json(&sample);
        assert!(json.starts_with("[\n  {\"name\":"));
        assert!(json.contains("\"version\":"));
        assert!(json.contains("\"category\":"));
        assert!(json.contains("\"capsicum\":"));
        assert!(json.contains("\"extensions\":["));
        assert!(json.ends_with("\n]"));
    }
}
