use std::env;
use std::ffi::{CString, OsString};
use std::fs::File;
use std::io::{self, BufRead, BufReader};
use std::path::Path;
use std::process::ExitCode;

use robust_core::CmdResult;

fn parse_level(s: &str) -> Option<libc::c_int> {
    match s.to_ascii_lowercase().as_str() {
        "emerg" | "panic" => Some(libc::LOG_EMERG),
        "alert" => Some(libc::LOG_ALERT),
        "crit" => Some(libc::LOG_CRIT),
        "err" | "error" => Some(libc::LOG_ERR),
        "warning" | "warn" => Some(libc::LOG_WARNING),
        "notice" => Some(libc::LOG_NOTICE),
        "info" => Some(libc::LOG_INFO),
        "debug" => Some(libc::LOG_DEBUG),
        _ => None,
    }
}

fn parse_facility(s: &str) -> Option<libc::c_int> {
    match s.to_ascii_lowercase().as_str() {
        "kern" => Some(libc::LOG_KERN),
        "user" => Some(libc::LOG_USER),
        "mail" => Some(libc::LOG_MAIL),
        "daemon" => Some(libc::LOG_DAEMON),
        "auth" | "security" => Some(libc::LOG_AUTH),
        "syslog" => Some(libc::LOG_SYSLOG),
        "lpr" => Some(libc::LOG_LPR),
        "news" => Some(libc::LOG_NEWS),
        "uucp" => Some(libc::LOG_UUCP),
        "cron" => Some(libc::LOG_CRON),
        "authpriv" => Some(libc::LOG_AUTHPRIV),
        "ftp" => Some(libc::LOG_FTP),
        "local0" => Some(libc::LOG_LOCAL0),
        "local1" => Some(libc::LOG_LOCAL1),
        "local2" => Some(libc::LOG_LOCAL2),
        "local3" => Some(libc::LOG_LOCAL3),
        "local4" => Some(libc::LOG_LOCAL4),
        "local5" => Some(libc::LOG_LOCAL5),
        "local6" => Some(libc::LOG_LOCAL6),
        "local7" => Some(libc::LOG_LOCAL7),
        _ => None,
    }
}

fn parse_priority(spec: &str) -> Option<libc::c_int> {
    if let Some((fac, lev)) = spec.split_once('.') {
        Some(parse_facility(fac)? | parse_level(lev)?)
    } else {
        Some(libc::LOG_USER | parse_level(spec)?)
    }
}

fn send_syslog(pri: libc::c_int, msg: &str) {
    let clean = msg.replace('\0', "");
    if let Ok(c_msg) = CString::new(clean) {
        let fmt = CString::new("%s").unwrap();
        unsafe {
            libc::syslog(pri, fmt.as_ptr(), c_msg.as_ptr());
        }
    }
}

pub fn run(args: &[OsString]) -> CmdResult {
    let mut logflags: libc::c_int = 0;
    let mut pri: libc::c_int = libc::LOG_USER | libc::LOG_NOTICE;
    let mut tag: Option<String> = None;
    let mut input_file: Option<OsString> = None;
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
                'i' => logflags |= libc::LOG_PID,
                's' => logflags |= libc::LOG_PERROR,
                'f' | 'p' | 't' => {
                    let flag = chars[idx];
                    let rest: String = chars[idx + 1..].iter().collect();
                    let val = if !rest.is_empty() {
                        rest
                    } else {
                        i += 1;
                        if i >= args.len() {
                            eprintln!("usage: logger [-is] [-f file] [-p pri] [-t tag] [message ...]");
                            return ExitCode::FAILURE;
                        }
                        args[i].to_string_lossy().into_owned()
                    };
                    match flag {
                        'f' => input_file = Some(OsString::from(val)),
                        'p' => match parse_priority(&val) {
                            Some(p) => pri = p,
                            None => {
                                eprintln!("logger: unknown priority name: {val}");
                                return ExitCode::FAILURE;
                            }
                        },
                        't' => tag = Some(val),
                        _ => unreachable!(),
                    }
                    break;
                }
                other => {
                    eprintln!("logger: illegal option -- {other}");
                    eprintln!("usage: logger [-is] [-f file] [-p pri] [-t tag] [message ...]");
                    return ExitCode::FAILURE;
                }
            }
            idx += 1;
        }
        i += 1;
    }

    let tag_str = tag
        .or_else(|| env::var("USER").ok())
        .unwrap_or_else(|| "logger".to_string());
    let c_tag = CString::new(tag_str).unwrap_or_else(|_| CString::new("logger").unwrap());

    unsafe {
        libc::openlog(c_tag.as_ptr(), logflags, 0);
    }

    if i < args.len() {
        let msg = args[i..]
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(" ");
        send_syslog(pri, &msg);
    } else {
        let reader: Box<dyn io::Read> = if let Some(ref f) = input_file {
            match File::open(Path::new(f)) {
                Ok(file) => Box::new(file),
                Err(e) => {
                    eprintln!("logger: {}: {e}", f.to_string_lossy());
                    unsafe { libc::closelog() };
                    return ExitCode::FAILURE;
                }
            }
        } else {
            Box::new(io::stdin())
        };
        let br = BufReader::new(reader);
        for line in br.lines().map_while(Result::ok) {
            send_syslog(pri, &line);
        }
    }

    unsafe {
        libc::closelog();
    }
    ExitCode::SUCCESS
}
