use std::ffi::OsString;
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::process::ExitCode;

use robust_core::{CmdResult, os_str_bytes};

fn parse_args(args: &[OsString]) -> Result<(bool, Vec<String>), ()> {
    let mut hflag = false;
    let mut i = 0;

    while i < args.len() {
        let bytes = os_str_bytes(&args[i]);
        if bytes.as_ref() == b"--" {
            i += 1;
            break;
        }
        if bytes.len() > 1 && bytes[0] == b'-' {
            for &ch in &bytes[1..] {
                match ch {
                    b'h' => hflag = true,
                    other => {
                        eprintln!("factor: illegal option -- {}", other as char);
                        return Err(())
                    }
                }
            }
            i += 1;
        } else {
            break;
        }
    }

    let values = args[i..]
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    Ok((hflag, values))
}

fn parse_number(s: &str) -> Result<u128, String> {
    let t = s.trim();
    if t.starts_with('-') {
        return Err("negative numbers aren't permitted.".to_string());
    }
    let t = t.strip_prefix('+').unwrap_or(t);
    if let Some((int_part, frac_part)) = t.split_once('.') {
        if !int_part.is_empty()
            && int_part.bytes().all(|b| b.is_ascii_digit())
            && frac_part.bytes().all(|b| b.is_ascii_digit())
        {
            return int_part
                .parse::<u128>()
                .map_err(|_| format!("illegal numeric format: {t}"));
        }
    }
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        u128::from_str_radix(hex, 16).map_err(|_| format!("illegal numeric format: {t}"))
    } else if t.bytes().any(|b| matches!(b, b'a'..=b'f' | b'A'..=b'F')) {
        u128::from_str_radix(t, 16).map_err(|_| format!("illegal numeric format: {t}"))
    } else {
        t.parse::<u128>()
            .map_err(|_| format!("illegal numeric format: {t}"))
    }
}

fn mul_mod(a: u128, b: u128, m: u128) -> u128 {
    // Safe modular multiplication without u128 overflow for m <= 2^64,
    // and Russian peasant fallback for larger m.
    if m <= (1u128 << 64) {
        ((a % m) * (b % m)) % m
    } else {
        let mut res = 0u128;
        let mut x = a % m;
        let mut y = b % m;
        while y > 0 {
            if y & 1 == 1 {
                res = (res + x) % m;
            }
            x = (x + x) % m;
            y >>= 1;
        }
        res
    }
}

fn pow_mod(mut base: u128, mut exp: u128, m: u128) -> u128 {
    let mut res = 1u128;
    base %= m;
    while exp > 0 {
        if exp & 1 == 1 {
            res = mul_mod(res, base, m);
        }
        base = mul_mod(base, base, m);
        exp >>= 1;
    }
    res
}

fn gcd(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a
}

fn is_prime(n: u128) -> bool {
    if n < 2 {
        return false;
    }
    for p in [2u128, 3, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37] {
        if n == p {
            return true;
        }
        if n % p == 0 {
            return false;
        }
    }
    let mut d = n - 1;
    let mut s = 0u32;
    while d % 2 == 0 {
        d /= 2;
        s += 1;
    }
    for &a in &[2u128, 3, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37] {
        if a >= n {
            continue;
        }
        let mut x = pow_mod(a, d, n);
        if x == 1 || x == n - 1 {
            continue;
        }
        let mut composite = true;
        for _ in 1..s {
            x = mul_mod(x, x, n);
            if x == n - 1 {
                composite = false;
                break;
            }
        }
        if composite {
            return false;
        }
    }
    true
}

fn pollard_rho(n: u128) -> u128 {
    if n % 2 == 0 {
        return 2;
    }
    for c in 1u128.. {
        let mut x = 2u128;
        let mut y = 2u128;
        let mut d = 1u128;
        while d == 1 {
            x = (mul_mod(x, x, n) + c) % n;
            y = (mul_mod(y, y, n) + c) % n;
            y = (mul_mod(y, y, n) + c) % n;
            let diff = x.abs_diff(y);
            d = gcd(diff, n);
        }
        if d != n {
            return d;
        }
    }
    n
}

fn factor_recursive(n: u128, out: &mut Vec<u128>) {
    if n <= 1 {
        return;
    }
    if is_prime(n) {
        out.push(n);
        return;
    }
    let d = pollard_rho(n);
    factor_recursive(d, out);
    factor_recursive(n / d, out);
}

pub fn factorize(mut n: u128) -> Vec<u128> {
    let mut factors = Vec::new();
    while n % 2 == 0 {
        factors.push(2);
        n /= 2;
    }
    let mut d = 3u128;
    while d * d <= n && d <= 10000 {
        while n % d == 0 {
            factors.push(d);
            n /= d;
        }
        d += 2;
    }
    if n > 1 {
        let mut big = Vec::new();
        factor_recursive(n, &mut big);
        big.sort_unstable();
        factors.extend(big);
    }
    factors
}

fn print_factors<W: Write>(out: &mut W, n: u128, hflag: bool) -> io::Result<bool> {
    if n == 0 {
        return Ok(false); // Historical FreeBSD behavior: 0 exits immediately.
    }
    if n == 1 {
        writeln!(out, "1: 1")?;
        return Ok(true);
    }
    if hflag {
        write!(out, "0x{n:x}:")?;
    } else {
        write!(out, "{n}:")?;
    }
    for f in factorize(n) {
        if hflag {
            write!(out, " 0x{f:x}")?;
        } else {
            write!(out, " {f}")?;
        }
    }
    writeln!(out)?;
    out.flush()?;
    Ok(true)
}

pub fn run(args: &[OsString]) -> CmdResult {
    if let Err(e) = robust_core::enter_sandbox() {
        eprintln!("factor: capsicum: {e}");
        return ExitCode::FAILURE;
    }

    let (hflag, values) = match parse_args(args) {
        Ok(parsed) => parsed,
        Err(()) => {
            eprintln!("usage: factor [-h] [value ...]");
            return ExitCode::FAILURE;
        }
    };

    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());

    if values.is_empty() {
        let stdin = io::stdin();
        let br = BufReader::new(stdin.lock());
        for line_res in br.lines() {
            let line = match line_res {
                Ok(l) => l,
                Err(e) => {
                    eprintln!("factor: stdin: {e}");
                    return ExitCode::FAILURE;
                }
            };
            if line.trim().is_empty() {
                continue;
            }
            let n = match parse_number(&line) {
                Ok(v) => v,
                Err(msg) => {
                    eprintln!("factor: {msg}");
                    return ExitCode::FAILURE;
                }
            };
            match print_factors(&mut out, n, hflag) {
                Ok(true) => {}
                Ok(false) => return ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("factor: stdout: {e}");
                    return ExitCode::FAILURE;
                }
            }
        }
    } else {
        for v in &values {
            let n = match parse_number(v) {
                Ok(num) => num,
                Err(msg) => {
                    eprintln!("factor: {msg}");
                    return ExitCode::FAILURE;
                }
            };
            match print_factors(&mut out, n, hflag) {
                Ok(true) => {}
                Ok(false) => return ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("factor: stdout: {e}");
                    return ExitCode::FAILURE;
                }
            }
        }
    }

    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn factors_small_and_large_numbers() {
        assert_eq!(factorize(60), vec![2, 2, 3, 5]);
        assert_eq!(factorize(999_999_937), vec![999_999_937]);
        assert_eq!(factorize(1_000_000_007u128 * 1_000_000_009u128), vec![1_000_000_007, 1_000_000_009]);
    }
}
