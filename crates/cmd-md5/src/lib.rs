mod hash;

use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::ExitCode;

use hash::{HashAlgo, Hasher};
use robust_core::{CmdResult, json_quote};

fn expected_hex_len(algo: HashAlgo) -> usize {
    match algo {
        HashAlgo::Md5 => 32,
        HashAlgo::Sha1 => 40,
        HashAlgo::Sha224 => 56,
        HashAlgo::Sha256 => 64,
        HashAlgo::Sha384 => 96,
        HashAlgo::Sha512 => 128,
    }
}

fn self_test_expected(algo: HashAlgo) -> &'static str {
    match algo {
        HashAlgo::Md5 => "900150983cd24fb0d6963f7d28e17f72",
        HashAlgo::Sha1 => "a9993e364706816aba3e25717850c26c9cd0d89d",
        HashAlgo::Sha224 => "23097d223405d8228642a477bda255b32aadbce4bda0b3f7e36c9da7",
        HashAlgo::Sha256 => "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        HashAlgo::Sha384 => "cb00753f45a35e8bb5a03d699ac65007272c32ab0eded1631a8b605a43ff5bed8086072ba1e7cc2358baeca134c825a7",
        HashAlgo::Sha512 => "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f",
    }
}

fn run_self_test(algo: HashAlgo) -> CmdResult {
    let got = hash_bytes(algo, b"abc");
    let exp = self_test_expected(algo);
    println!("{} (\"abc\") = {got}", algo.bsd_name());
    if got == exp {
        ExitCode::SUCCESS
    } else {
        eprintln!("{}: self-test failed: expected {exp}, got {got}", algo.bsd_name());
        ExitCode::FAILURE
    }
}

fn hash_reader<R: Read>(algo: HashAlgo, mut reader: R, echo: bool) -> io::Result<String> {
    let mut hasher = Hasher::new(algo);
    let mut buf = [0u8; 64 * 1024];
    let stdout = io::stdout();
    let mut out = if echo { Some(stdout.lock()) } else { None };
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        if let Some(ref mut w) = out {
            w.write_all(&buf[..n])?;
        }
    }
    if let Some(ref mut w) = out {
        w.flush()?;
    }
    Ok(hasher.finalize_hex())
}

fn hash_bytes(algo: HashAlgo, data: &[u8]) -> String {
    let mut h = Hasher::new(algo);
    h.update(data);
    h.finalize_hex()
}

fn print_bsd_help(prog: &str) {
    println!("usage: {prog} [-pqr] [-c string] [-s string] [file ...]");
    println!();
    println!("ROBUST extensions:");
    println!("  --json    Output digests in structured JSON format");
    println!("  --help    Display this help message");
}

fn print_sum_help(prog: &str) {
    println!("usage: {prog} [-bctwz] [--check] [--quiet] [--status] [--tag] [--ignore-missing] [file ...]");
    println!();
    println!("ROBUST extensions:");
    println!("  --json    Output digests in structured JSON format");
    println!("  --help    Display this help message");
}

fn run_bsd(algo: HashAlgo, prog: &str, args: &[OsString]) -> CmdResult {
    let mut pflag = false;
    let mut qflag = false;
    let mut rflag = false;
    let mut json = false;
    let mut check_str: Option<String> = None;
    let mut strings: Vec<String> = Vec::new();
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
        if s == "--help" {
            print_bsd_help(prog);
            return ExitCode::SUCCESS;
        }
        if s == "--self-test" {
            return run_self_test(algo);
        }
        if s == "--json" {
            json = true;
            i += 1;
            continue;
        }
        let chars: Vec<char> = s[1..].chars().collect();
        let mut idx = 0;
        while idx < chars.len() {
            match chars[idx] {
                'p' => pflag = true,
                'q' => qflag = true,
                'r' => rflag = true,
                'x' => return run_self_test(algo),
                'c' | 's' => {
                    let flag = chars[idx];
                    let rest: String = chars[idx + 1..].iter().collect();
                    let val = if !rest.is_empty() {
                        rest
                    } else {
                        i += 1;
                        if i >= args.len() {
                            eprintln!("usage: {prog} [-pqr] [-c string] [-s string] [file ...]");
                            return ExitCode::FAILURE;
                        }
                        args[i].to_string_lossy().into_owned()
                    };
                    if flag == 'c' {
                        check_str = Some(val);
                    } else {
                        strings.push(val);
                    }
                    break;
                }
                other => {
                    eprintln!("{prog}: illegal option -- {other}");
                    eprintln!("usage: {prog} [-pqr] [-c string] [-s string] [file ...]");
                    return ExitCode::FAILURE;
                }
            }
            idx += 1;
        }
        i += 1;
    }

    let files = &args[i..];
    let mut exit_code = ExitCode::SUCCESS;
    let mut json_items: Vec<(String, String)> = Vec::new();

    // -s strings
    for st in &strings {
        let digest = hash_bytes(algo, st.as_bytes());
        if let Some(ref expected) = check_str {
            if !digest.eq_ignore_ascii_case(expected) {
                exit_code = ExitCode::FAILURE;
            }
        }
        if json {
            json_items.push((st.clone(), digest));
        } else if rflag && !qflag {
            println!("{digest} {st}");
        } else {
            println!("{digest}");
        }
    }

    // stdin if -p or no strings and no files
    if pflag || (strings.is_empty() && files.is_empty()) {
        if files.is_empty() {
            let _ = robust_core::enter_sandbox();
        }
        let stdin = io::stdin();
        match hash_reader(algo, stdin.lock(), pflag) {
            Ok(digest) => {
                if let Some(ref expected) = check_str {
                    if !digest.eq_ignore_ascii_case(expected) {
                        exit_code = ExitCode::FAILURE;
                    }
                }
                if json {
                    json_items.push(("-".to_string(), digest));
                } else {
                    println!("{digest}");
                }
            }
            Err(e) => {
                eprintln!("{prog}: stdin: {e}");
                return ExitCode::FAILURE;
            }
        }
    }

    for arg in files {
        let name = arg.to_string_lossy().into_owned();
        let res = if arg == "-" {
            let stdin = io::stdin();
            hash_reader(algo, stdin.lock(), false)
        } else {
            File::open(Path::new(arg)).and_then(|f| hash_reader(algo, f, false))
        };
        match res {
            Ok(digest) => {
                let mut ok = true;
                if let Some(ref expected) = check_str {
                    if !digest.eq_ignore_ascii_case(expected) {
                        ok = false;
                        exit_code = ExitCode::FAILURE;
                    }
                }
                if json {
                    json_items.push((name, digest));
                } else if qflag {
                    println!("{digest}");
                } else if rflag {
                    if ok {
                        println!("{digest} {name}");
                    } else {
                        println!("{digest} {name} [FAILED]");
                    }
                } else if ok {
                    println!("{} ({name}) = {digest}", algo.bsd_name());
                } else {
                    println!("{} ({name}) = {digest} [FAILED]", algo.bsd_name());
                }
            }
            Err(e) => {
                eprintln!("{prog}: {name}: {e}");
                exit_code = ExitCode::FAILURE;
            }
        }
    }

    if json {
        print!("[");
        for (idx, (name, digest)) in json_items.iter().enumerate() {
            if idx > 0 {
                print!(",");
            }
            print!(
                "{{\"algorithm\":{},\"input\":{},\"digest\":{}}}",
                json_quote(algo.bsd_name()),
                json_quote(name),
                json_quote(digest)
            );
        }
        println!("]");
    }

    exit_code
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CheckMode {
    Raw,
    UniversalNewlines, // 'U'
    Bits,              // '^'
}

fn hash_file_with_mode(algo: HashAlgo, path: &str, mode: CheckMode) -> io::Result<String> {
    let mut f = File::open(path)?;
    match mode {
        CheckMode::Raw => hash_reader(algo, f, false),
        CheckMode::UniversalNewlines => {
            let mut raw = Vec::new();
            f.read_to_end(&mut raw)?;
            let mut norm = Vec::with_capacity(raw.len());
            let mut i = 0;
            while i < raw.len() {
                if raw[i] == b'\r' {
                    norm.push(b'\n');
                    if i + 1 < raw.len() && raw[i + 1] == b'\n' {
                        i += 2;
                    } else {
                        i += 1;
                    }
                } else {
                    norm.push(raw[i]);
                    i += 1;
                }
            }
            Ok(hash_bytes(algo, &norm))
        }
        CheckMode::Bits => {
            let mut raw = Vec::new();
            f.read_to_end(&mut raw)?;
            let mut packed = Vec::new();
            let mut cur: u8 = 0;
            let mut nbits: u8 = 0;
            for &b in &raw {
                if b == b'0' || b == b'1' {
                    cur = (cur << 1) | (b - b'0');
                    nbits += 1;
                    if nbits == 8 {
                        packed.push(cur);
                        cur = 0;
                        nbits = 0;
                    }
                }
            }
            Ok(hash_bytes(algo, &packed))
        }
    }
}

enum ParsedCheckLine {
    Skip,
    Malformed,
    Entry {
        fname: String,
        expected: String,
        mode: CheckMode,
    },
}

fn parse_check_line(line: &str, algo: HashAlgo) -> ParsedCheckLine {
    let trimmed = line.trim_end_matches(['\n', '\r']);
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return ParsedCheckLine::Skip;
    }
    let hex_len = expected_hex_len(algo);
    let is_valid_hex = |s: &str| s.len() == hex_len && s.bytes().all(|b| b.is_ascii_hexdigit());

    // BSD tag format: ALG (filename) = hex
    if let Some((left, right)) = trimmed.split_once(") = ") {
        if let Some((_, fname)) = left.split_once(" (") {
            let hex = right.trim();
            if is_valid_hex(hex) && !fname.is_empty() {
                return ParsedCheckLine::Entry {
                    fname: fname.to_string(),
                    expected: hex.to_string(),
                    mode: CheckMode::Raw,
                };
            }
            return ParsedCheckLine::Malformed;
        }
    }
    // GNU / BSD-reverse / Perl format:
    //   hex  filename  (text)
    //   hex *filename  (binary)
    //   hex ^filename  (bits)
    //   hex Ufilename  (universal newlines)
    //   hex filename   (BSD -r)
    if let Some((hex, rest)) = trimmed.split_once(' ') {
        if is_valid_hex(hex) && !rest.is_empty() {
            let (mode, fname) = if let Some(f) = rest.strip_prefix(' ') {
                (CheckMode::Raw, f)
            } else if let Some(f) = rest.strip_prefix('*') {
                (CheckMode::Raw, f)
            } else if let Some(f) = rest.strip_prefix('^') {
                (CheckMode::Bits, f)
            } else if let Some(f) = rest.strip_prefix('U') {
                (CheckMode::UniversalNewlines, f)
            } else {
                (CheckMode::Raw, rest)
            };
            if !fname.is_empty() {
                return ParsedCheckLine::Entry {
                    fname: fname.to_string(),
                    expected: hex.to_string(),
                    mode,
                };
            }
        }
    }
    ParsedCheckLine::Malformed
}

fn run_sum_mode(algo: HashAlgo, prog: &str, args: &[OsString]) -> CmdResult {
    let mut check = false;
    let mut binary = false;
    let mut quiet = false;
    let mut status_only = false;
    let mut tag = false;
    let mut zero = false;
    let mut ignore_missing = false;
    let mut json = false;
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
        if s.starts_with("--") {
            match s.as_ref() {
                "--help" => {
                    print_sum_help(prog);
                    return ExitCode::SUCCESS;
                }
                "--json" => json = true,
                "--check" => check = true,
                "--binary" => binary = true,
                "--text" => binary = false,
                "--quiet" => quiet = true,
                "--status" => status_only = true,
                "--tag" => tag = true,
                "--zero" => zero = true,
                "--ignore-missing" => ignore_missing = true,
                "--warn" => {}
                _ => {
                    eprintln!("usage: {prog} [-bctwz] [file ...]");
                    return ExitCode::FAILURE;
                }
            }
            i += 1;
            continue;
        }
        for ch in s[1..].chars() {
            match ch {
                'b' => binary = true,
                't' => binary = false,
                'c' => check = true,
                'q' => quiet = true,
                'z' => zero = true,
                'w' => {}
                other => {
                    eprintln!("{prog}: illegal option -- {other}");
                    eprintln!("usage: {prog} [-bctwz] [file ...]");
                    return ExitCode::FAILURE;
                }
            }
        }
        i += 1;
    }

    let files: Vec<OsString> = if i >= args.len() {
        vec![OsString::from("-")]
    } else {
        args[i..].to_vec()
    };

    if check {
        let mut failed = 0usize;
        let mut malformed = 0usize;
        let mut open_failed = 0usize;
        for cf in &files {
            let reader: Box<dyn Read> = if cf == "-" {
                Box::new(io::stdin())
            } else {
                match File::open(Path::new(cf)) {
                    Ok(f) => Box::new(f),
                    Err(e) => {
                        eprintln!("{prog}: {}: {e}", cf.to_string_lossy());
                        return ExitCode::FAILURE;
                    }
                }
            };
            let br = BufReader::new(reader);
            for line_res in br.lines() {
                let Ok(line) = line_res else {
                    break;
                };
                let (fname, expected, mode) = match parse_check_line(&line, algo) {
                    ParsedCheckLine::Skip => continue,
                    ParsedCheckLine::Malformed => {
                        malformed += 1;
                        continue;
                    }
                    ParsedCheckLine::Entry {
                        fname,
                        expected,
                        mode,
                    } => (fname, expected, mode),
                };
                match hash_file_with_mode(algo, &fname, mode) {
                    Ok(actual) => {
                        if actual.eq_ignore_ascii_case(&expected) {
                            if !quiet && !status_only {
                                println!("{fname}: OK");
                            }
                        } else {
                            failed += 1;
                            if !status_only {
                                println!("{fname}: FAILED");
                            }
                        }
                    }
                    Err(e) => {
                        if ignore_missing && e.kind() == io::ErrorKind::NotFound {
                            continue;
                        }
                        open_failed += 1;
                        if !status_only {
                            eprintln!("{prog}: {fname}: {e}");
                        }
                    }
                }
            }
        }
        if !status_only {
            if malformed == 1 {
                eprintln!("{prog}: WARNING: 1 line is improperly formatted");
            } else if malformed > 1 {
                eprintln!("{prog}: WARNING: {malformed} lines are improperly formatted");
            }
            if failed == 1 {
                eprintln!("{prog}: WARNING: 1 computed checksum did NOT match");
            } else if failed > 1 {
                eprintln!("{prog}: WARNING: {failed} computed checksums did NOT match");
            }
        }
        if failed > 0 || malformed > 0 || open_failed > 0 {
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }

    let term = if zero { '\0' } else { '\n' };
    let mode_char = if binary { '*' } else { ' ' };
    let mut exit_code = ExitCode::SUCCESS;
    let mut json_items: Vec<(String, String)> = Vec::new();

    for arg in &files {
        let name = arg.to_string_lossy().into_owned();
        let res = if arg == "-" {
            let stdin = io::stdin();
            hash_reader(algo, stdin.lock(), false)
        } else {
            File::open(Path::new(arg)).and_then(|f| hash_reader(algo, f, false))
        };
        match res {
            Ok(digest) => {
                if json {
                    json_items.push((name, digest));
                } else if tag {
                    print!("{} ({name}) = {digest}{term}", algo.bsd_name());
                } else {
                    print!("{digest} {mode_char}{name}{term}");
                }
            }
            Err(e) => {
                eprintln!("{prog}: {name}: {e}");
                exit_code = ExitCode::FAILURE;
            }
        }
    }

    if json {
        print!("[");
        for (idx, (name, digest)) in json_items.iter().enumerate() {
            if idx > 0 {
                print!(",");
            }
            print!(
                "{{\"algorithm\":{},\"input\":{},\"digest\":{}}}",
                json_quote(algo.bsd_name()),
                json_quote(name),
                json_quote(digest)
            );
        }
        println!("]");
    }

    exit_code
}

pub fn run(args: &[OsString]) -> CmdResult {
    run_bsd(HashAlgo::Md5, "md5", args)
}
pub fn run_sha1(args: &[OsString]) -> CmdResult {
    run_bsd(HashAlgo::Sha1, "sha1", args)
}
pub fn run_sha224(args: &[OsString]) -> CmdResult {
    run_bsd(HashAlgo::Sha224, "sha224", args)
}
pub fn run_sha256(args: &[OsString]) -> CmdResult {
    run_bsd(HashAlgo::Sha256, "sha256", args)
}
pub fn run_sha384(args: &[OsString]) -> CmdResult {
    run_bsd(HashAlgo::Sha384, "sha384", args)
}
pub fn run_sha512(args: &[OsString]) -> CmdResult {
    run_bsd(HashAlgo::Sha512, "sha512", args)
}

pub fn run_md5sum(args: &[OsString]) -> CmdResult {
    run_sum_mode(HashAlgo::Md5, "md5sum", args)
}
pub fn run_sha1sum(args: &[OsString]) -> CmdResult {
    run_sum_mode(HashAlgo::Sha1, "sha1sum", args)
}
pub fn run_sha224sum(args: &[OsString]) -> CmdResult {
    run_sum_mode(HashAlgo::Sha224, "sha224sum", args)
}
pub fn run_sha256sum(args: &[OsString]) -> CmdResult {
    run_sum_mode(HashAlgo::Sha256, "sha256sum", args)
}
pub fn run_sha384sum(args: &[OsString]) -> CmdResult {
    run_sum_mode(HashAlgo::Sha384, "sha384sum", args)
}
pub fn run_sha512sum(args: &[OsString]) -> CmdResult {
    run_sum_mode(HashAlgo::Sha512, "sha512sum", args)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_test_vectors() {
        assert_eq!(
            hash_bytes(HashAlgo::Md5, b"abc"),
            "900150983cd24fb0d6963f7d28e17f72"
        );
        assert_eq!(
            hash_bytes(HashAlgo::Sha1, b"abc"),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            hash_bytes(HashAlgo::Sha224, b"abc"),
            "23097d223405d8228642a477bda255b32aadbce4bda0b3f7e36c9da7"
        );
        assert_eq!(
            hash_bytes(HashAlgo::Sha256, b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hash_bytes(HashAlgo::Sha384, b"abc"),
            "cb00753f45a35e8bb5a03d699ac65007272c32ab0eded1631a8b605a43ff5bed8086072ba1e7cc2358baeca134c825a7"
        );
        assert_eq!(
            hash_bytes(HashAlgo::Sha512, b"abc"),
            "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f"
        );
    }
}
