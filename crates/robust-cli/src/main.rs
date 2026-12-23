use std::env;
use std::ffi::OsString;
use std::path::Path;
use std::process::ExitCode;

fn dispatch(cmd: &str, args: &[OsString]) -> Option<ExitCode> {
    match cmd {
        #[cfg(feature = "basename")]
        "basename" => Some(cmd_basename::run(args)),
        #[cfg(feature = "cat")]
        "cat" => Some(cmd_cat::run(args)),
        #[cfg(feature = "dirname")]
        "dirname" => Some(cmd_dirname::run(args)),
        #[cfg(feature = "domainname")]
        "domainname" => Some(cmd_domainname::run(args)),
        #[cfg(feature = "echo")]
        "echo" => Some(cmd_echo::run(args)),
        #[cfg(feature = "false")]
        "false" => Some(cmd_false::run(args)),
        #[cfg(feature = "fsync")]
        "fsync" => Some(cmd_fsync::run(args)),
        #[cfg(feature = "hostname")]
        "hostname" => Some(cmd_hostname::run(args)),
        #[cfg(feature = "logname")]
        "logname" => Some(cmd_logname::run(args)),
        #[cfg(feature = "nologin")]
        "nologin" => Some(cmd_nologin::run(args)),
        #[cfg(feature = "nproc")]
        "nproc" => Some(cmd_nproc::run(args)),
        #[cfg(feature = "pwd")]
        "pwd" => Some(cmd_pwd::run(args)),
        #[cfg(feature = "realpath")]
        "realpath" => Some(cmd_realpath::run(args)),
        #[cfg(feature = "sync")]
        "sync" => Some(cmd_sync::run(args)),
        #[cfg(feature = "true")]
        "true" => Some(cmd_true::run(args)),
        #[cfg(feature = "tty")]
        "tty" => Some(cmd_tty::run(args)),
        #[cfg(feature = "yes")]
        "yes" => Some(cmd_yes::run(args)),
        _ => None,
    }
}

fn list_applets() {
    #[cfg(feature = "basename")]
    println!("basename");
    #[cfg(feature = "cat")]
    println!("cat");
    #[cfg(feature = "dirname")]
    println!("dirname");
    #[cfg(feature = "domainname")]
    println!("domainname");
    #[cfg(feature = "echo")]
    println!("echo");
    #[cfg(feature = "false")]
    println!("false");
    #[cfg(feature = "fsync")]
    println!("fsync");
    #[cfg(feature = "hostname")]
    println!("hostname");
    #[cfg(feature = "logname")]
    println!("logname");
    #[cfg(feature = "nologin")]
    println!("nologin");
    #[cfg(feature = "nproc")]
    println!("nproc");
    #[cfg(feature = "pwd")]
    println!("pwd");
    #[cfg(feature = "realpath")]
    println!("realpath");
    #[cfg(feature = "sync")]
    println!("sync");
    #[cfg(feature = "true")]
    println!("true");
    #[cfg(feature = "tty")]
    println!("tty");
    #[cfg(feature = "yes")]
    println!("yes");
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
            if subcmd == "--list" {
                list_applets();
                return ExitCode::SUCCESS;
            }
            if let Some(code) = dispatch(subcmd, &args[2..]) {
                return code;
            }
        }
        eprintln!("robust: unknown command: {}", subcmd_os.to_string_lossy());
        return ExitCode::FAILURE;
    }

    eprintln!("usage: robust <command> [args...]");
    eprintln!("       robust --list");
    ExitCode::FAILURE
}
