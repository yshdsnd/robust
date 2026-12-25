use std::ffi::{CString, OsString};
use std::fs::OpenOptions;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::io::{AsRawFd, RawFd};
use std::process::ExitCode;

fn usage() -> ExitCode {
    eprintln!("usage: stty [-a | -e | -g] [-f file] [operands]");
    ExitCode::FAILURE
}

fn format_cc(ch: libc::cc_t) -> String {
    if ch == 0 || ch == 0xff {
        return "<undef>".to_string();
    }
    if ch == 0x7f {
        return "^?".to_string();
    }
    if ch < 0x20 {
        return format!("^{}", (ch + b'@') as char);
    }
    if ch < 0x7f {
        return (ch as char).to_string();
    }
    format!("M-^{}", ((ch & 0x7f) + b'@') as char)
}

fn parse_cc(s: &str) -> Result<libc::cc_t, String> {
    if s == "undef" || s == "^-" {
        return Ok(0xff);
    }
    if s == "^?" {
        return Ok(0x7f);
    }
    let b = s.as_bytes();
    if b.len() == 2 && b[0] == b'^' {
        let c = b[1].to_ascii_uppercase();
        if (b'@'..=b'_').contains(&c) {
            return Ok((c - b'@') as libc::cc_t);
        }
    }
    if b.len() == 1 {
        return Ok(b[0] as libc::cc_t);
    }
    Err(format!("invalid control character: {s}"))
}

fn get_winsize(fd: RawFd) -> libc::winsize {
    let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
    unsafe {
        libc::ioctl(fd, libc::TIOCGWINSZ as _, &mut ws);
    }
    ws
}

fn print_gfmt(t: &libc::termios) {
    print!(
        "gfmt1:cflag={:x}:iflag={:x}:lflag={:x}:oflag={:x}",
        t.c_cflag as u64, t.c_iflag as u64, t.c_lflag as u64, t.c_oflag as u64
    );
    for (idx, &cc) in t.c_cc.iter().enumerate() {
        print!(":cc{idx}={cc:x}");
    }
    let ispeed = unsafe { libc::cfgetispeed(t) } as u64;
    let ospeed = unsafe { libc::cfgetospeed(t) } as u64;
    println!(":ispeed={ispeed}:ospeed={ospeed}");
}

fn parse_gfmt(s: &str, t: &mut libc::termios) -> Result<(), String> {
    let rest = s
        .strip_prefix("gfmt1:")
        .ok_or_else(|| "invalid gfmt1 string".to_string())?;
    for part in rest.split(':') {
        let Some((k, v)) = part.split_once('=') else {
            return Err(format!("invalid gfmt1 field: {part}"));
        };
        match k {
            "cflag" => {
                t.c_cflag = u64::from_str_radix(v, 16)
                    .map_err(|_| format!("invalid cflag: {v}"))? as libc::tcflag_t;
            }
            "iflag" => {
                t.c_iflag = u64::from_str_radix(v, 16)
                    .map_err(|_| format!("invalid iflag: {v}"))? as libc::tcflag_t;
            }
            "lflag" => {
                t.c_lflag = u64::from_str_radix(v, 16)
                    .map_err(|_| format!("invalid lflag: {v}"))? as libc::tcflag_t;
            }
            "oflag" => {
                t.c_oflag = u64::from_str_radix(v, 16)
                    .map_err(|_| format!("invalid oflag: {v}"))? as libc::tcflag_t;
            }
            "ispeed" => {
                let sp = v.parse::<u64>().map_err(|_| format!("invalid ispeed: {v}"))?;
                unsafe {
                    libc::cfsetispeed(t, sp as libc::speed_t);
                }
            }
            "ospeed" => {
                let sp = v.parse::<u64>().map_err(|_| format!("invalid ospeed: {v}"))?;
                unsafe {
                    libc::cfsetospeed(t, sp as libc::speed_t);
                }
            }
            _ if k.starts_with("cc") => {
                let idx: usize = k[2..]
                    .parse()
                    .map_err(|_| format!("invalid cc index: {k}"))?;
                let val = u8::from_str_radix(v, 16)
                    .map_err(|_| format!("invalid cc value: {v}"))?;
                if idx < t.c_cc.len() {
                    t.c_cc[idx] = val as libc::cc_t;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn fmt_flag(name: &str, set: bool) -> String {
    if set {
        name.to_string()
    } else {
        format!("-{name}")
    }
}

fn print_all(t: &libc::termios, ws: &libc::winsize) {
    let speed = unsafe { libc::cfgetospeed(t) } as u64;
    println!("speed {speed} baud; {} rows; {} columns;", ws.ws_row, ws.ws_col);

    let lflags = [
        ("icanon", libc::ICANON),
        ("isig", libc::ISIG),
        ("iexten", libc::IEXTEN),
        ("echo", libc::ECHO),
        ("echoe", libc::ECHOE),
        ("echok", libc::ECHOK),
        ("echonl", libc::ECHONL),
        ("noflsh", libc::NOFLSH),
        ("tostop", libc::TOSTOP),
    ];
    let l_str: Vec<String> = lflags
        .iter()
        .map(|&(n, f)| fmt_flag(n, (t.c_lflag & f) != 0))
        .collect();
    println!("lflags: {}", l_str.join(" "));

    let iflags = [
        ("istrip", libc::ISTRIP),
        ("icrnl", libc::ICRNL),
        ("inlcr", libc::INLCR),
        ("igncr", libc::IGNCR),
        ("ixon", libc::IXON),
        ("ixoff", libc::IXOFF),
        ("ixany", libc::IXANY),
        ("ignbrk", libc::IGNBRK),
        ("brkint", libc::BRKINT),
        ("ignpar", libc::IGNPAR),
        ("parmrk", libc::PARMRK),
        ("inpck", libc::INPCK),
    ];
    let i_str: Vec<String> = iflags
        .iter()
        .map(|&(n, f)| fmt_flag(n, (t.c_iflag & f) != 0))
        .collect();
    println!("iflags: {}", i_str.join(" "));

    let oflags = [("opost", libc::OPOST), ("onlcr", libc::ONLCR)];
    let o_str: Vec<String> = oflags
        .iter()
        .map(|&(n, f)| fmt_flag(n, (t.c_oflag & f) != 0))
        .collect();
    println!("oflags: {}", o_str.join(" "));

    let cflags = [
        ("cread", libc::CREAD),
        ("parenb", libc::PARENB),
        ("parodd", libc::PARODD),
        ("hupcl", libc::HUPCL),
        ("clocal", libc::CLOCAL),
        ("cstopb", libc::CSTOPB),
    ];
    let c_str: Vec<String> = cflags
        .iter()
        .map(|&(n, f)| fmt_flag(n, (t.c_cflag & f) != 0))
        .collect();
    println!("cflags: {}", c_str.join(" "));

    let cchars = [
        ("eof", libc::VEOF),
        ("eol", libc::VEOL),
        ("erase", libc::VERASE),
        ("intr", libc::VINTR),
        ("kill", libc::VKILL),
        ("min", libc::VMIN),
        ("quit", libc::VQUIT),
        ("start", libc::VSTART),
        ("stop", libc::VSTOP),
        ("susp", libc::VSUSP),
        ("time", libc::VTIME),
    ];
    let cc_str: Vec<String> = cchars
        .iter()
        .map(|&(n, idx)| {
            if idx == libc::VMIN || idx == libc::VTIME {
                format!("{n} = {}", t.c_cc[idx])
            } else {
                format!("{n} = {}", format_cc(t.c_cc[idx]))
            }
        })
        .collect();
    println!("cchars: {};", cc_str.join("; "));
}

fn apply_flag(t: &mut libc::termios, name: &str, enable: bool) -> bool {
    macro_rules! set_bit {
        ($field:expr, $bit:expr) => {{
            if enable {
                $field |= $bit;
            } else {
                $field &= !$bit;
            }
            return true;
        }};
    }
    match name {
        // lflag
        "icanon" => set_bit!(t.c_lflag, libc::ICANON),
        "isig" => set_bit!(t.c_lflag, libc::ISIG),
        "iexten" => set_bit!(t.c_lflag, libc::IEXTEN),
        "echo" => set_bit!(t.c_lflag, libc::ECHO),
        "echoe" => set_bit!(t.c_lflag, libc::ECHOE),
        "echok" => set_bit!(t.c_lflag, libc::ECHOK),
        "echonl" => set_bit!(t.c_lflag, libc::ECHONL),
        "noflsh" => set_bit!(t.c_lflag, libc::NOFLSH),
        "tostop" => set_bit!(t.c_lflag, libc::TOSTOP),
        // iflag
        "istrip" => set_bit!(t.c_iflag, libc::ISTRIP),
        "icrnl" => set_bit!(t.c_iflag, libc::ICRNL),
        "inlcr" => set_bit!(t.c_iflag, libc::INLCR),
        "igncr" => set_bit!(t.c_iflag, libc::IGNCR),
        "ixon" => set_bit!(t.c_iflag, libc::IXON),
        "ixoff" => set_bit!(t.c_iflag, libc::IXOFF),
        "ixany" => set_bit!(t.c_iflag, libc::IXANY),
        "ignbrk" => set_bit!(t.c_iflag, libc::IGNBRK),
        "brkint" => set_bit!(t.c_iflag, libc::BRKINT),
        "ignpar" => set_bit!(t.c_iflag, libc::IGNPAR),
        "parmrk" => set_bit!(t.c_iflag, libc::PARMRK),
        "inpck" => set_bit!(t.c_iflag, libc::INPCK),
        // oflag
        "opost" => set_bit!(t.c_oflag, libc::OPOST),
        "onlcr" => set_bit!(t.c_oflag, libc::ONLCR),
        // cflag
        "cread" => set_bit!(t.c_cflag, libc::CREAD),
        "parenb" => set_bit!(t.c_cflag, libc::PARENB),
        "parodd" => set_bit!(t.c_cflag, libc::PARODD),
        "hupcl" => set_bit!(t.c_cflag, libc::HUPCL),
        "clocal" => set_bit!(t.c_cflag, libc::CLOCAL),
        "cstopb" => set_bit!(t.c_cflag, libc::CSTOPB),
        _ => false,
    }
}

fn cchar_index(name: &str) -> Option<usize> {
    match name {
        "eof" => Some(libc::VEOF),
        "eol" => Some(libc::VEOL),
        "erase" => Some(libc::VERASE),
        "intr" => Some(libc::VINTR),
        "kill" => Some(libc::VKILL),
        "min" => Some(libc::VMIN),
        "quit" => Some(libc::VQUIT),
        "start" => Some(libc::VSTART),
        "stop" => Some(libc::VSTOP),
        "susp" => Some(libc::VSUSP),
        "time" => Some(libc::VTIME),
        _ => None,
    }
}

pub fn run(args: &[OsString]) -> ExitCode {
    let mut fmt_all = false;
    let mut fmt_g = false;
    let mut dev_file: Option<OsString> = None;
    let mut operands: Vec<String> = Vec::new();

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
            if b.len() == 2 && b[0] == b'-' && matches!(b[1], b'a' | b'e' | b'g' | b'f') {
                match b[1] {
                    b'a' | b'e' => fmt_all = true,
                    b'g' => fmt_g = true,
                    b'f' => {
                        if i + 1 < args.len() {
                            i += 1;
                            dev_file = Some(args[i].clone());
                        } else {
                            return usage();
                        }
                    }
                    _ => unreachable!(),
                }
                i += 1;
                continue;
            }
            parsing_opts = false;
        }
        operands.push(args[i].to_string_lossy().into_owned());
        i += 1;
    }

    let _owned_file;
    let fd: RawFd = if let Some(ref f) = dev_file {
        let Ok(c) = CString::new(f.as_bytes()) else {
            eprintln!("stty: invalid file path");
            return ExitCode::FAILURE;
        };
        let _ = c;
        match OpenOptions::new().read(true).open(f) {
            Ok(file) => {
                _owned_file = file;
                _owned_file.as_raw_fd()
            }
            Err(e) => {
                eprintln!("stty: {}: {e}", f.to_string_lossy());
                return ExitCode::FAILURE;
            }
        }
    } else {
        libc::STDIN_FILENO
    };

    let mut t: libc::termios = unsafe { std::mem::zeroed() };
    if unsafe { libc::tcgetattr(fd, &mut t) } != 0 {
        eprintln!("stty: stdin isn't a terminal: {}", io::Error::last_os_error());
        return ExitCode::FAILURE;
    }
    let mut ws = get_winsize(fd);

    if operands.is_empty() {
        if fmt_g {
            print_gfmt(&t);
        } else if fmt_all {
            print_all(&t, &ws);
        } else {
            let speed = unsafe { libc::cfgetospeed(&t) } as u64;
            println!("speed {speed} baud;");
            print_all(&t, &ws);
        }
        return ExitCode::SUCCESS;
    }

    let mut set_termios = false;
    let mut set_win = false;
    let mut k = 0;
    while k < operands.len() {
        let op = operands[k].as_str();
        match op {
            "size" => {
                println!("{} {}", ws.ws_row, ws.ws_col);
            }
            "speed" => {
                let speed = unsafe { libc::cfgetospeed(&t) } as u64;
                println!("{speed}");
            }
            "rows" => {
                k += 1;
                let Some(val) = operands.get(k).and_then(|s| s.parse::<u16>().ok()) else {
                    eprintln!("stty: rows requires a numeric argument");
                    return ExitCode::FAILURE;
                };
                ws.ws_row = val;
                set_win = true;
            }
            "cols" | "columns" => {
                k += 1;
                let Some(val) = operands.get(k).and_then(|s| s.parse::<u16>().ok()) else {
                    eprintln!("stty: columns requires a numeric argument");
                    return ExitCode::FAILURE;
                };
                ws.ws_col = val;
                set_win = true;
            }
            "raw" => {
                unsafe {
                    libc::cfmakeraw(&mut t);
                }
                set_termios = true;
            }
            "-raw" | "cooked" | "sane" => {
                t.c_iflag |= libc::BRKINT | libc::IGNPAR | libc::ICRNL | libc::IXON;
                t.c_iflag &= !(libc::IGNBRK | libc::INLCR | libc::IGNCR);
                t.c_oflag |= libc::OPOST | libc::ONLCR;
                t.c_lflag |= libc::ICANON | libc::ISIG | libc::IEXTEN | libc::ECHO | libc::ECHOE | libc::ECHOK;
                t.c_cflag |= libc::CREAD;
                set_termios = true;
            }
            "cbreak" => {
                t.c_lflag &= !libc::ICANON;
                t.c_cc[libc::VMIN] = 1;
                t.c_cc[libc::VTIME] = 0;
                set_termios = true;
            }
            "-cbreak" => {
                t.c_lflag |= libc::ICANON;
                set_termios = true;
            }
            "ek" => {
                t.c_cc[libc::VERASE] = 0x7f;
                t.c_cc[libc::VKILL] = 0x15;
                set_termios = true;
            }
            "nl" => {
                t.c_iflag &= !libc::ICRNL;
                t.c_oflag &= !libc::ONLCR;
                set_termios = true;
            }
            "-nl" => {
                t.c_iflag |= libc::ICRNL;
                t.c_oflag |= libc::ONLCR;
                t.c_iflag &= !(libc::INLCR | libc::IGNCR);
                set_termios = true;
            }
            _ if op.starts_with("gfmt1:") => {
                if let Err(e) = parse_gfmt(op, &mut t) {
                    eprintln!("stty: {e}");
                    return ExitCode::FAILURE;
                }
                set_termios = true;
            }
            _ => {
                if let Some(idx) = cchar_index(op) {
                    k += 1;
                    let Some(val_str) = operands.get(k) else {
                        eprintln!("stty: {op} requires an argument");
                        return ExitCode::FAILURE;
                    };
                    if idx == libc::VMIN || idx == libc::VTIME {
                        match val_str.parse::<u8>() {
                            Ok(v) => t.c_cc[idx] = v as libc::cc_t,
                            Err(_) => {
                                eprintln!("stty: invalid value for {op}: {val_str}");
                                return ExitCode::FAILURE;
                            }
                        }
                    } else {
                        match parse_cc(val_str) {
                            Ok(c) => t.c_cc[idx] = c,
                            Err(e) => {
                                eprintln!("stty: {e}");
                                return ExitCode::FAILURE;
                            }
                        }
                    }
                    set_termios = true;
                } else if let Some(rest) = op.strip_prefix('-') {
                    if apply_flag(&mut t, rest, false) {
                        set_termios = true;
                    } else {
                        eprintln!("stty: illegal option -- {op}");
                        return ExitCode::FAILURE;
                    }
                } else if apply_flag(&mut t, op, true) {
                    set_termios = true;
                } else if let Ok(speed) = op.parse::<u64>() {
                    unsafe {
                        libc::cfsetspeed(&mut t, speed as libc::speed_t);
                    }
                    set_termios = true;
                } else {
                    eprintln!("stty: illegal option -- {op}");
                    return ExitCode::FAILURE;
                }
            }
        }
        k += 1;
    }

    if set_termios && unsafe { libc::tcsetattr(fd, libc::TCSADRAIN, &t) } != 0 {
        eprintln!("stty: tcsetattr: {}", io::Error::last_os_error());
        return ExitCode::FAILURE;
    }
    if set_win && unsafe { libc::ioctl(fd, libc::TIOCSWINSZ as _, &ws) } != 0 {
        eprintln!("stty: TIOCSWINSZ: {}", io::Error::last_os_error());
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_char_roundtrip() {
        assert_eq!(parse_cc("^C").unwrap(), 3);
        assert_eq!(format_cc(3), "^C");
        assert_eq!(parse_cc("^?").unwrap(), 0x7f);
        assert_eq!(format_cc(0x7f), "^?");
        assert_eq!(parse_cc("undef").unwrap(), 0xff);
        assert_eq!(format_cc(0xff), "<undef>");
    }
}
