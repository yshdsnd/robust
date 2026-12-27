use std::ffi::OsString;
use std::io::{self, BufWriter, Write};
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use robust_core::CmdResult;

const REPS_DEF: i64 = 100;
const BEGIN_DEF: f64 = 1.0;
const ENDER_DEF: f64 = 100.0;
const STEP_DEF: f64 = 1.0;

const HAVE_STEP: u8 = 1;
const HAVE_ENDER: u8 = 2;
const HAVE_BEGIN: u8 = 4;
const HAVE_REPS: u8 = 8;

#[derive(Debug, Default)]
struct Options {
    boring: bool,
    word: Option<String>,
    chardata: bool,
    nofinalnl: bool,
    prec: Option<usize>,
    randomize: bool,
    sep: String,
    positional: Vec<String>,
}

fn is_default(s: &str) -> bool {
    s.is_empty() || s == "-"
}

fn get_prec(s: &str) -> usize {
    if let Some((_, frac)) = s.split_once('.') {
        frac.bytes().take_while(u8::is_ascii_digit).count()
    } else {
        0
    }
}

fn parse_args(args: &[OsString]) -> Result<Options, Option<String>> {
    let mut opts = Options {
        sep: "\n".to_string(),
        ..Options::default()
    };
    let mut i = 0;

    while i < args.len() {
        let s = args[i].to_str().ok_or(None)?;
        if s == "--" {
            i += 1;
            break;
        }
        if s.starts_with('-') && s.len() > 1 && !s.as_bytes()[1].is_ascii_digit() {
            let bytes = s.as_bytes();
            let mut j = 1;
            while j < bytes.len() {
                match bytes[j] {
                    b'c' => {
                        opts.chardata = true;
                        j += 1;
                    }
                    b'n' => {
                        opts.nofinalnl = true;
                        j += 1;
                    }
                    b'r' => {
                        opts.randomize = true;
                        j += 1;
                    }
                    b'b' | b'w' | b'p' | b's' => {
                        let flag = bytes[j];
                        let val = if j + 1 < bytes.len() {
                            &s[j + 1..]
                        } else {
                            i += 1;
                            if i >= args.len() {
                                return Err(None);
                            }
                            args[i].to_str().ok_or(None)?
                        };
                        match flag {
                            b'b' => {
                                opts.boring = true;
                                opts.word = Some(val.to_string());
                            }
                            b'w' => {
                                opts.word = Some(val.to_string());
                            }
                            b'p' => {
                                let p: i64 = val
                                    .parse()
                                    .map_err(|_| Some("bad precision value".to_string()))?;
                                if p < 0 {
                                    return Err(Some("bad precision value".to_string()));
                                }
                                opts.prec = Some(p as usize);
                            }
                            b's' => {
                                opts.sep = val.to_string();
                            }
                            _ => unreachable!(),
                        }
                        break;
                    }
                    other => {
                        eprintln!("jot: illegal option -- {}", other as char);
                        return Err(None)
                    }
                }
            }
            i += 1;
        } else {
            break;
        }
    }

    let rest = &args[i..];
    if rest.is_empty() {
        return Err(None);
    }
    if rest.len() > 4 {
        return Err(Some(format!(
            "too many arguments.  What do you mean by {}?",
            rest[4].to_string_lossy()
        )));
    }
    opts.positional = rest
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();

    Ok(opts)
}

fn format_sci(x: f64, prec: usize, upper: bool) -> String {
    let raw = if upper {
        format!("{x:.prec$E}")
    } else {
        format!("{x:.prec$e}")
    };
    let sep = if upper { 'E' } else { 'e' };
    if let Some((mant, exp_str)) = raw.split_once(sep) {
        let (sign, digits) = if let Some(rest) = exp_str.strip_prefix('-') {
            ('-', rest)
        } else {
            ('+', exp_str.strip_prefix('+').unwrap_or(exp_str))
        };
        if digits.len() < 2 {
            format!("{mant}{sep}{sign}0{digits}")
        } else {
            format!("{mant}{sep}{sign}{digits}")
        }
    } else {
        raw
    }
}

fn format_item(x: f64, opts: &Options, prec: usize) -> Result<String, &'static str> {
    if opts.boring {
        return Ok(opts.word.clone().unwrap_or_default());
    }
    if let Some(ref w) = opts.word {
        // Printf-like formatting for %d/%i/%u/%x/%X/%o/%c/%e/%E/%f/%g
        let mut out = String::new();
        let bytes = w.as_bytes();
        let mut i = 0;
        let mut used = false;
        while i < bytes.len() {
            if bytes[i] != b'%' {
                out.push(bytes[i] as char);
                i += 1;
                continue;
            }
            i += 1;
            if i >= bytes.len() {
                out.push('%');
                break;
            }
            if bytes[i] == b'%' {
                out.push('%');
                i += 1;
                continue;
            }
            used = true;
            let mut zero_pad = false;
            let mut left_align = false;
            let mut width: usize = 0;
            let mut fprec: Option<usize> = None;
            while i < bytes.len() && matches!(bytes[i], b'0' | b'-' | b'+' | b' ' | b'#') {
                if bytes[i] == b'0' {
                    zero_pad = true;
                } else if bytes[i] == b'-' {
                    left_align = true;
                }
                i += 1;
            }
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                width = width * 10 + (bytes[i] - b'0') as usize;
                i += 1;
            }
            if i < bytes.len() && bytes[i] == b'.' {
                i += 1;
                let mut p = 0usize;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    p = p * 10 + (bytes[i] - b'0') as usize;
                    i += 1;
                }
                fprec = Some(p);
            }
            if i < bytes.len() {
                let conv = bytes[i];
                i += 1;
                let s = match conv {
                    b'd' | b'i' => {
                        if x > i32::MAX as f64 || x < i32::MIN as f64 {
                            return Err("range error in conversion");
                        }
                        format!("{}", x as i64)
                    }
                    b'u' | b'x' | b'X' | b'o' => {
                        if x < 0.0 || x > u32::MAX as f64 {
                            return Err("range error in conversion");
                        }
                        let v = x as u64;
                        match conv {
                            b'u' => format!("{v}"),
                            b'x' => format!("{v:x}"),
                            b'X' => format!("{v:X}"),
                            _ => format!("{v:o}"),
                        }
                    }
                    b'c' => ((x as i64 as u8) as char).to_string(),
                    b'e' => format_sci(x, fprec.unwrap_or(6), false),
                    b'E' => format_sci(x, fprec.unwrap_or(6), true),
                    b'f' | b'F' => {
                        let p = fprec.unwrap_or(prec);
                        format!("{x:.p$}")
                    }
                    b'g' | b'G' => {
                        if let Some(p) = fprec {
                            format!("{x:.p$}")
                        } else {
                            format!("{x}")
                        }
                    }
                    _ => format!("{x:.prec$}"),
                };
                if s.len() < width {
                    let pad_len = width - s.len();
                    if left_align {
                        out.push_str(&s);
                        for _ in 0..pad_len {
                            out.push(' ');
                        }
                    } else {
                        let pad = if zero_pad { '0' } else { ' ' };
                        for _ in 0..pad_len {
                            out.push(pad);
                        }
                        out.push_str(&s);
                    }
                } else {
                    out.push_str(&s);
                }
            }
        }
        if !used {
            if opts.chardata {
                out.push((x as i64 as u8) as char);
            } else {
                out.push_str(&format!("{x:.prec$}"));
            }
        }
        return Ok(out);
    }

    if opts.chardata {
        Ok(((x as i64 as u8) as char).to_string())
    } else {
        Ok(format!("{x:.prec$}"))
    }
}

pub fn run(args: &[OsString]) -> CmdResult {
    if let Err(e) = robust_core::enter_sandbox() {
        eprintln!("jot: capsicum: {e}");
        return ExitCode::FAILURE;
    }

    let opts = match parse_args(args) {
        Ok(o) => o,
        Err(Some(msg)) => {
            eprintln!("jot: {msg}");
            return ExitCode::FAILURE;
        }
        Err(None) => {
            eprintln!("usage: jot [-cnr] [-b word] [-w word] [-s string] [-p precision] [reps [begin [end [s]]]]");
            return ExitCode::FAILURE;
        }
    };

    let mut mask: u8 = 0;
    let mut reps: i64 = REPS_DEF;
    let mut begin: f64 = BEGIN_DEF;
    let mut ender: f64 = ENDER_DEF;
    let mut step: f64 = STEP_DEF;
    let mut prec: Option<usize> = opts.prec;
    let mut seed: Option<u64> = None;

    if opts.positional.len() >= 4 && !is_default(&opts.positional[3]) {
        match opts.positional[3].parse::<f64>() {
            Ok(v) => {
                step = v;
                mask |= HAVE_STEP;
                if opts.randomize {
                    seed = Some(v as u64);
                }
            }
            Err(_) => {
                eprintln!("jot: bad s value: {}", opts.positional[3]);
                return ExitCode::FAILURE;
            }
        }
    }
    let mut ender_prec = 0usize;
    if opts.positional.len() >= 3 && !is_default(&opts.positional[2]) {
        if let Ok(v) = opts.positional[2].parse::<f64>() {
            ender = v;
        } else {
            ender = opts.positional[2].as_bytes().last().copied().unwrap_or(0) as f64;
        }
        mask |= HAVE_ENDER;
        if prec.is_none() {
            ender_prec = get_prec(&opts.positional[2]);
        }
    }
    if opts.positional.len() >= 2 && !is_default(&opts.positional[1]) {
        if let Ok(v) = opts.positional[1].parse::<f64>() {
            begin = v;
        } else {
            begin = opts.positional[1].as_bytes().last().copied().unwrap_or(0) as f64;
        }
        mask |= HAVE_BEGIN;
        if prec.is_none() {
            prec = Some(get_prec(&opts.positional[1]).max(ender_prec));
        }
    } else if prec.is_none() && ender_prec > 0 {
        prec = Some(ender_prec);
    }
    if !opts.positional.is_empty() && !is_default(&opts.positional[0]) {
        match opts.positional[0].parse::<i64>() {
            Ok(v) => {
                reps = v;
                mask |= HAVE_REPS;
            }
            Err(_) => {
                eprintln!("jot: bad reps value: {}", opts.positional[0]);
                return ExitCode::FAILURE;
            }
        }
    }

    let prec = prec.unwrap_or(0);

    while mask != 0 {
        match mask {
            HAVE_STEP | HAVE_ENDER | 3 | HAVE_BEGIN | 5 => {
                reps = REPS_DEF;
                mask |= HAVE_REPS;
            }
            6 => {
                // HAVE_BEGIN | HAVE_ENDER
                step = if ender > begin { 1.0 } else { -1.0 };
                mask |= HAVE_STEP;
            }
            7 => {
                // HAVE_BEGIN | HAVE_ENDER | HAVE_STEP
                if opts.randomize {
                    reps = REPS_DEF;
                } else if step == 0.0 {
                    reps = 0;
                } else {
                    reps = ((ender - begin + step) / step) as i64;
                }
                if reps <= 0 {
                    eprintln!("jot: impossible stepsize");
                    return ExitCode::FAILURE;
                }
                mask = 0;
            }
            HAVE_REPS | 9 => {
                begin = BEGIN_DEF;
                mask |= HAVE_BEGIN;
            }
            10 => {
                step = STEP_DEF;
                mask |= HAVE_STEP;
            }
            11 => {
                if opts.randomize {
                    begin = BEGIN_DEF;
                } else if reps == 0 {
                    eprintln!("jot: must specify begin if reps == 0");
                    return ExitCode::FAILURE;
                } else {
                    begin = ender - (reps as f64) * step + step;
                }
                mask = 0;
            }
            12 => {
                step = STEP_DEF;
                mask |= HAVE_STEP;
            }
            13 => {
                if opts.randomize {
                    ender = ENDER_DEF;
                } else {
                    ender = begin + (reps as f64) * step - step;
                }
                mask = 0;
            }
            14 => {
                // HAVE_REPS | HAVE_BEGIN | HAVE_ENDER
                if !opts.randomize {
                    if reps == 0 {
                        eprintln!("jot: impossible stepsize");
                        return ExitCode::FAILURE;
                    } else if reps == 1 {
                        step = 0.0;
                    } else {
                        step = (ender - begin) / ((reps - 1) as f64);
                    }
                }
                mask = 0;
            }
            15 => {
                mask = 0;
            }
            _ => break,
        }
    }

    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());

    if opts.randomize {
        let mut rng_state = seed.unwrap_or_else(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0x5eed_cafe)
        });
        let (lo, hi) = if begin <= ender {
            (begin, ender)
        } else {
            (ender, begin)
        };
        let count = if reps <= 0 { i64::MAX } else { reps };
        for i in 0..count {
            // Simple xorshift64* PRNG
            rng_state ^= rng_state >> 12;
            rng_state ^= rng_state << 25;
            rng_state ^= rng_state >> 27;
            let r = rng_state.wrapping_mul(0x2545F4914F6CDD1D);
            let frac = (r as f64) / (u64::MAX as f64);
            let val = if prec == 0 && !opts.word.as_deref().is_some_and(|w| w.contains('f')) {
                (lo + frac * (hi - lo + 1.0)).floor().min(hi)
            } else {
                lo + frac * (hi - lo)
            };
            let s = match format_item(val, &opts, prec) {
                Ok(s) => s,
                Err(msg) => {
                    eprintln!("jot: {msg}");
                    return ExitCode::FAILURE;
                }
            };
            if out.write_all(s.as_bytes()).is_err() {
                return ExitCode::FAILURE;
            }
            if i + 1 < count {
                if out.write_all(opts.sep.as_bytes()).is_err() {
                    return ExitCode::FAILURE;
                }
            }
        }
        if !opts.nofinalnl && count > 0 {
            let _ = out.write_all(b"\n");
        }
        let _ = out.flush();
        return ExitCode::SUCCESS;
    }

    let count = if reps <= 0 { i64::MAX } else { reps };
    let mut x = begin;
    for i in 0..count {
        let s = match format_item(x, &opts, prec) {
            Ok(s) => s,
            Err(msg) => {
                eprintln!("jot: {msg}");
                return ExitCode::FAILURE;
            }
        };
        if out.write_all(s.as_bytes()).is_err() {
            return ExitCode::FAILURE;
        }
        if i + 1 < count {
            if out.write_all(opts.sep.as_bytes()).is_err() {
                return ExitCode::FAILURE;
            }
        }
        x += step;
    }

    if !opts.nofinalnl && count > 0 {
        let _ = out.write_all(b"\n");
    }
    if out.flush().is_err() {
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_item_variants() {
        let opts = Options::default();
        assert_eq!(format_item(5.0, &opts, 0).unwrap(), "5");
        assert_eq!(format_item(1.5, &opts, 2).unwrap(), "1.50");

        let copts = Options {
            chardata: true,
            ..Options::default()
        };
        assert_eq!(format_item(65.0, &copts, 0).unwrap(), "A");
    }
}
