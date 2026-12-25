use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::process::{Command, ExitCode};
use std::time::Instant;

use robust_core::CmdResult;

fn usage() -> ExitCode {
    eprintln!("usage: time [-alhp] [-o file] utility [argument ...]");
    ExitCode::FAILURE
}

pub fn run(args: &[OsString]) -> CmdResult {
    let mut append = false;
    let mut human = false;
    let mut long_fmt = false;
    let mut posix_fmt = false;
    let mut out_file: Option<OsString> = None;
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
        let chars: Vec<char> = s[1..].chars().collect();
        let mut idx = 0;
        while idx < chars.len() {
            match chars[idx] {
                'a' => append = true,
                'h' => human = true,
                'l' => long_fmt = true,
                'p' => posix_fmt = true,
                'o' => {
                    let rest: String = chars[idx + 1..].iter().collect();
                    if !rest.is_empty() {
                        out_file = Some(OsString::from(rest));
                    } else {
                        i += 1;
                        if i >= args.len() {
                            return usage();
                        }
                        out_file = Some(args[i].clone());
                    }
                    break;
                }
                other => {
                    eprintln!("time: illegal option -- {other}");
                    return usage()
                }
            }
            idx += 1;
        }
        i += 1;
    }

    if i >= args.len() {
        return ExitCode::SUCCESS;
    }

    let mut writer: Box<dyn Write> = if let Some(ref path) = out_file {
        let mut oo = OpenOptions::new();
        oo.create(true).write(true);
        if append {
            oo.append(true);
        } else {
            oo.truncate(true);
        }
        match oo.open(path) {
            Ok(f) => Box::new(f),
            Err(e) => {
                eprintln!("time: {}: {e}", path.to_string_lossy());
                return ExitCode::FAILURE;
            }
        }
    } else {
        Box::new(io::stderr())
    };

    let start = Instant::now();
    let child = match Command::new(&args[i]).args(&args[i + 1..]).spawn() {
        Ok(c) => c,
        Err(e) => {
            let code = if e.kind() == io::ErrorKind::NotFound {
                127
            } else {
                126
            };
            eprintln!("time: {}: {e}", args[i].to_string_lossy());
            return ExitCode::from(code);
        }
    };

    let pid = child.id() as libc::pid_t;
    let mut status: libc::c_int = 0;
    let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
    loop {
        let rc = unsafe { libc::wait4(pid, &mut status, 0, &mut ru) };
        if rc == pid {
            break;
        }
        if rc < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            break;
        }
    }
    let elapsed = start.elapsed().as_secs_f64();
    let user_secs = ru.ru_utime.tv_sec as f64 + (ru.ru_utime.tv_usec as f64) / 1e6;
    let sys_secs = ru.ru_stime.tv_sec as f64 + (ru.ru_stime.tv_usec as f64) / 1e6;

    if posix_fmt {
        let _ = writeln!(writer, "real {elapsed:.2}");
        let _ = writeln!(writer, "user {user_secs:.2}");
        let _ = writeln!(writer, "sys {sys_secs:.2}");
    } else if human {
        let _ = writeln!(
            writer,
            "\t{elapsed:.2}s real\t\t{user_secs:.2}s user\t\t{sys_secs:.2}s sys"
        );
    } else {
        let _ = writeln!(
            writer,
            "{elapsed:9.2} real {user_secs:9.2} user {sys_secs:9.2} sys"
        );
    }

    if long_fmt {
        let _ = writeln!(writer, "{:10}  maximum resident set size", ru.ru_maxrss);
        let _ = writeln!(writer, "{:10}  page reclaims", ru.ru_minflt);
        let _ = writeln!(writer, "{:10}  page faults", ru.ru_majflt);
        let _ = writeln!(writer, "{:10}  block input operations", ru.ru_inblock);
        let _ = writeln!(writer, "{:10}  block output operations", ru.ru_oublock);
        let _ = writeln!(writer, "{:10}  voluntary context switches", ru.ru_nvcsw);
        let _ = writeln!(writer, "{:10}  involuntary context switches", ru.ru_nivcsw);
    }
    let _ = writer.flush();

    if libc::WIFEXITED(status) {
        ExitCode::from(libc::WEXITSTATUS(status) as u8)
    } else if libc::WIFSIGNALED(status) {
        ExitCode::from((128 + libc::WTERMSIG(status)) as u8)
    } else {
        ExitCode::FAILURE
    }
}
