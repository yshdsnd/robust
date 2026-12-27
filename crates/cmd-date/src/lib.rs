use std::ffi::{CStr, CString, OsString};
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use robust_core::{init_locale_time, json_quote, set_locale_time_c};

#[cfg(target_os = "freebsd")]
const DEFAULT_FMT: &str = "%+";
#[cfg(not(target_os = "freebsd"))]
const DEFAULT_FMT: &str = "%a %b %e %T %Z %Y";
const RFC2822_FMT: &str = "%a, %d %b %Y %T %z";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IsoPrec {
    Date,
    Hours,
    Minutes,
    Seconds,
    Ns,
}

fn usage() -> ExitCode {
    eprintln!("usage: date [-jnRu] [-I[date|hours|minutes|seconds|ns]] [-f input_fmt] [-r filename|seconds] [-v[+|-]val[y|m|w|d|H|M|S]] [-z output_zone] [+output_fmt]");
    ExitCode::FAILURE
}

fn print_help() {
    println!("usage: date [-jnRu] [-I[date|hours|minutes|seconds|ns]] [-f input_fmt] [-r filename|seconds] [-v[+|-]val[y|m|w|d|H|M|S]] [-z output_zone] [+output_fmt]");
    println!();
    println!("ROBUST extensions:");
    println!("  --json    Output date/time information as JSON");
    println!("  --help    Display this help message");
}

fn now_timespec() -> (i64, i64) {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(d) => (d.as_secs() as i64, d.subsec_nanos() as i64),
        Err(e) => {
            let d = e.duration();
            (-(d.as_secs() as i64), 0)
        }
    }
}

fn to_tm(sec: i64, utc: bool) -> libc::tm {
    let t = sec as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe {
        if utc {
            libc::gmtime_r(&t, &mut tm);
        } else {
            libc::localtime_r(&t, &mut tm);
        }
    }
    tm
}

fn from_tm(tm: &mut libc::tm, utc: bool) -> i64 {
    unsafe {
        if utc {
            libc::timegm(tm) as i64
        } else {
            tm.tm_isdst = -1;
            libc::mktime(tm) as i64
        }
    }
}

fn expand_nanos(fmt: &str, nsec: i64) -> String {
    let ns_str = format!("{:09}", nsec.clamp(0, 999_999_999));
    let mut out = String::with_capacity(fmt.len() + 16);
    let bytes = fmt.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'%' {
                out.push_str("%%");
                i += 2;
                continue;
            }
            if bytes[i + 1] == b'N' {
                out.push_str(&ns_str);
                i += 2;
                continue;
            }
            // Support %<width>N (e.g. %3N, %6N, %9N, %12N)
            if bytes[i + 1].is_ascii_digit() {
                let mut j = i + 1;
                while j < bytes.len() && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'N' {
                    if let Ok(width) = std::str::from_utf8(&bytes[i + 1..j])
                        .unwrap_or("")
                        .parse::<usize>()
                    {
                        if width == 0 || width == 9 {
                            out.push_str(&ns_str);
                        } else if width < 9 {
                            out.push_str(&ns_str[..width]);
                        } else {
                            for _ in 0..(width - 9) {
                                out.push('0');
                            }
                            out.push_str(&ns_str);
                        }
                        i = j + 1;
                        continue;
                    }
                }
            }
        }
        let ch = fmt[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn strftime_fmt(tm: &libc::tm, fmt: &str, nsec: i64) -> String {
    let expanded = expand_nanos(fmt, nsec);
    let Ok(c_fmt) = CString::new(expanded.as_str()) else {
        return String::new();
    };
    let mut buf = [0u8; 512];
    let n = unsafe {
        libc::strftime(
            buf.as_mut_ptr() as *mut libc::c_char,
            buf.len(),
            c_fmt.as_ptr(),
            tm,
        )
    };
    String::from_utf8_lossy(&buf[..n]).into_owned()
}

fn format_iso8601(tm: &libc::tm, nsec: i64, prec: IsoPrec, utc: bool) -> String {
    let base = match prec {
        IsoPrec::Date => return strftime_fmt(tm, "%Y-%m-%d", nsec),
        IsoPrec::Hours => strftime_fmt(tm, "%Y-%m-%dT%H", nsec),
        IsoPrec::Minutes => strftime_fmt(tm, "%Y-%m-%dT%H:%M", nsec),
        IsoPrec::Seconds => strftime_fmt(tm, "%Y-%m-%dT%H:%M:%S", nsec),
        IsoPrec::Ns => format!(
            "{},{:09}",
            strftime_fmt(tm, "%Y-%m-%dT%H:%M:%S", nsec),
            nsec.clamp(0, 999_999_999)
        ),
    };
    if utc {
        format!("{base}+00:00")
    } else {
        let z = strftime_fmt(tm, "%z", nsec);
        if z.len() == 5 {
            format!("{base}{}:{}", &z[..3], &z[3..])
        } else {
            format!("{base}{z}")
        }
    }
}

fn apply_v_adjust(tm: &mut libc::tm, spec: &str, utc: bool) -> Result<(), String> {
    if spec.is_empty() {
        return Err("empty -v adjustment".to_string());
    }
    let (sign, rest) = match spec.as_bytes()[0] {
        b'+' => (1i32, &spec[1..]),
        b'-' => (-1i32, &spec[1..]),
        _ => (0i32, spec),
    };
    if rest.is_empty() {
        return Err(format!("invalid -v adjustment: {spec}"));
    }
    let unit = rest.as_bytes()[rest.len() - 1] as char;
    let num_str = &rest[..rest.len() - 1];
    let val: i32 = num_str
        .parse()
        .map_err(|_| format!("invalid -v adjustment: {spec}"))?;

    match unit {
        'y' => {
            if sign == 0 {
                tm.tm_year = if val < 100 { val + 100 } else { val - 1900 };
            } else {
                tm.tm_year += sign * val;
            }
        }
        'm' => {
            if sign == 0 {
                if !(1..=12).contains(&val) {
                    return Err(format!("invalid month in -v: {spec}"));
                }
                tm.tm_mon = val - 1;
            } else {
                tm.tm_mon += sign * val;
            }
        }
        'w' => {
            if sign == 0 {
                return Err(format!("absolute week not supported in -v: {spec}"));
            }
            tm.tm_mday += sign * val * 7;
        }
        'd' => {
            if sign == 0 {
                tm.tm_mday = val;
            } else {
                tm.tm_mday += sign * val;
            }
        }
        'H' => {
            if sign == 0 {
                tm.tm_hour = val;
            } else {
                tm.tm_hour += sign * val;
            }
        }
        'M' => {
            if sign == 0 {
                tm.tm_min = val;
            } else {
                tm.tm_min += sign * val;
            }
        }
        'S' => {
            if sign == 0 {
                tm.tm_sec = val;
            } else {
                tm.tm_sec += sign * val;
            }
        }
        other => {
            eprintln!("date: illegal option -- {other}");
            return Err(format!("invalid unit in -v: {spec}"))
        }
    }

    let normalized = from_tm(tm, utc);
    *tm = to_tm(normalized, utc);
    Ok(())
}

unsafe extern "C" {
    fn strptime(
        s: *const libc::c_char,
        format: *const libc::c_char,
        tm: *mut libc::tm,
    ) -> *mut libc::c_char;
}

fn parse_with_strptime(fmt: &str, input: &str, utc: bool) -> Result<i64, String> {
    let mut tm = to_tm(now_timespec().0, utc);
    tm.tm_sec = 0;
    let c_fmt = CString::new(fmt).map_err(|_| "invalid format".to_string())?;
    let c_in = CString::new(input).map_err(|_| "invalid date string".to_string())?;
    let res = unsafe { strptime(c_in.as_ptr(), c_fmt.as_ptr(), &mut tm) };
    if res.is_null() {
        return Err(format!("Failed conversion of ``{input}'' using format ``{fmt}''"));
    }
    Ok(from_tm(&mut tm, utc))
}

fn parse_iso_prec(s: &str) -> Option<IsoPrec> {
    match s {
        "" | "date" => Some(IsoPrec::Date),
        "hours" => Some(IsoPrec::Hours),
        "minutes" => Some(IsoPrec::Minutes),
        "seconds" => Some(IsoPrec::Seconds),
        "ns" => Some(IsoPrec::Ns),
        _ => None,
    }
}

pub fn run(args: &[OsString]) -> ExitCode {
    init_locale_time();

    let mut utc = false;
    let mut rfc2822 = false;
    let mut iso: Option<IsoPrec> = None;
    let mut json = false;
    let mut _no_set = false;
    let mut input_fmt: Option<String> = None;
    let mut ref_arg: Option<String> = None;
    let mut output_tz: Option<String> = None;
    let mut adjustments: Vec<String> = Vec::new();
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
            if b == b"--help" {
                print_help();
                return ExitCode::SUCCESS;
            }
            if b == b"--json" {
                json = true;
                i += 1;
                continue;
            }
            if b.len() > 1 && b[0] == b'-' {
                let mut j = 1;
                while j < b.len() {
                    match b[j] {
                        b'u' => utc = true,
                        b'R' => rfc2822 = true,
                        b'j' | b'n' => _no_set = true,
                        b'I' => {
                            let rest = String::from_utf8_lossy(&b[j + 1..]).into_owned();
                            match parse_iso_prec(&rest) {
                                Some(p) => iso = Some(p),
                                None => {
                                    eprintln!("date: invalid argument `{rest}' for `-I'");
                                    return ExitCode::FAILURE;
                                }
                            }
                            break;
                        }
                        b'f' => {
                            let val = if j + 1 < b.len() {
                                String::from_utf8_lossy(&b[j + 1..]).into_owned()
                            } else if i + 1 < args.len() {
                                i += 1;
                                args[i].to_string_lossy().into_owned()
                            } else {
                                return usage();
                            };
                            input_fmt = Some(val);
                            break;
                        }
                        b'r' => {
                            let val = if j + 1 < b.len() {
                                String::from_utf8_lossy(&b[j + 1..]).into_owned()
                            } else if i + 1 < args.len() {
                                i += 1;
                                args[i].to_string_lossy().into_owned()
                            } else {
                                return usage();
                            };
                            ref_arg = Some(val);
                            break;
                        }
                        b'v' => {
                            let val = if j + 1 < b.len() {
                                String::from_utf8_lossy(&b[j + 1..]).into_owned()
                            } else if i + 1 < args.len() {
                                i += 1;
                                args[i].to_string_lossy().into_owned()
                            } else {
                                return usage();
                            };
                            adjustments.push(val);
                            break;
                        }
                        b'z' => {
                            let val = if j + 1 < b.len() {
                                String::from_utf8_lossy(&b[j + 1..]).into_owned()
                            } else if i + 1 < args.len() {
                                i += 1;
                                args[i].to_string_lossy().into_owned()
                            } else {
                                return usage();
                            };
                            output_tz = Some(val);
                            break;
                        }
                        other => {
                            eprintln!("date: illegal option -- {}", other as char);
                            return usage()
                        }
                    }
                    j += 1;
                }
                i += 1;
                continue;
            }
            parsing_opts = false;
        }
        operands.push(args[i].to_string_lossy().into_owned());
        i += 1;
    }

    if let Some(ref tz) = output_tz {
        unsafe {
            std::env::set_var("TZ", tz);
            libc::tzset();
        }
    }

    let mut out_fmt: Option<String> = None;
    let mut date_arg: Option<String> = None;
    for op in operands {
        if let Some(f) = op.strip_prefix('+') {
            out_fmt = Some(f.to_string());
        } else if date_arg.is_none() {
            date_arg = Some(op);
        } else {
            return usage();
        }
    }

    let (mut sec, mut nsec) = now_timespec();

    if let Some(ref r) = ref_arg {
        if let Ok(epoch) = r.parse::<i64>() {
            sec = epoch;
            nsec = 0;
        } else if let Some(hex) = r.strip_prefix("0x").or_else(|| r.strip_prefix("0X")) {
            match i64::from_str_radix(hex, 16) {
                Ok(epoch) => {
                    sec = epoch;
                    nsec = 0;
                }
                Err(_) => {
                    eprintln!("date: invalid time: {r}");
                    return ExitCode::FAILURE;
                }
            }
        } else {
            match fs::metadata(r) {
                Ok(m) => {
                    sec = m.mtime();
                    nsec = m.mtime_nsec();
                }
                Err(e) => {
                    eprintln!("date: {r}: {e}");
                    return ExitCode::FAILURE;
                }
            }
        }
    }

    if let Some(ref in_fmt) = input_fmt {
        let Some(ref d_str) = date_arg else {
            return usage();
        };
        match parse_with_strptime(in_fmt, d_str, utc) {
            Ok(parsed) => {
                sec = parsed;
                nsec = 0;
            }
            Err(e) => {
                eprintln!("date: {e}");
                return ExitCode::FAILURE;
            }
        }
    }

    let mut tm = to_tm(sec, utc);
    for adj in &adjustments {
        if let Err(e) = apply_v_adjust(&mut tm, adj, utc) {
            eprintln!("date: {e}");
            return ExitCode::FAILURE;
        }
    }
    sec = from_tm(&mut tm, utc);
    tm = to_tm(sec, utc);

    if json {
        let iso_s = format_iso8601(&tm, nsec, IsoPrec::Seconds, utc);
        set_locale_time_c();
        let rfc_s = strftime_fmt(&tm, RFC2822_FMT, nsec);
        init_locale_time();
        let tz_s = if utc {
            "UTC".to_string()
        } else if !tm.tm_zone.is_null() {
            unsafe { CStr::from_ptr(tm.tm_zone) }
                .to_string_lossy()
                .into_owned()
        } else {
            strftime_fmt(&tm, "%Z", nsec)
        };
        println!(
            "{{\"epoch\":{},\"nsec\":{},\"iso8601\":{},\"rfc2822\":{},\"utc\":{},\"timezone\":{}}}",
            sec,
            nsec,
            json_quote(&iso_s),
            json_quote(&rfc_s),
            utc,
            json_quote(&tz_s)
        );
        return ExitCode::SUCCESS;
    }

    if let Some(prec) = iso {
        println!("{}", format_iso8601(&tm, nsec, prec, utc));
    } else if rfc2822 {
        set_locale_time_c();
        println!("{}", strftime_fmt(&tm, RFC2822_FMT, nsec));
        init_locale_time();
    } else if let Some(ref fmt) = out_fmt {
        println!("{}", strftime_fmt(&tm, fmt, nsec));
    } else {
        println!("{}", strftime_fmt(&tm, DEFAULT_FMT, nsec));
    }

    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adjust_days_and_hours() {
        let mut tm = to_tm(1_700_000_000, true); // 2023-11-14 22:13:20 UTC
        apply_v_adjust(&mut tm, "+1d", true).unwrap();
        assert_eq!(strftime_fmt(&tm, "%Y-%m-%d %H:%M:%S", 0), "2023-11-15 22:13:20");
        apply_v_adjust(&mut tm, "-2H", true).unwrap();
        assert_eq!(strftime_fmt(&tm, "%Y-%m-%d %H:%M:%S", 0), "2023-11-15 20:13:20");
    }

    #[test]
    fn expand_nanoseconds() {
        assert_eq!(expand_nanos("%S.%N", 123_456_789), "%S.123456789");
        assert_eq!(expand_nanos("%S.%3N", 123_456_789), "%S.123");
    }
}
