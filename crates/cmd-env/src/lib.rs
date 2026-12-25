use std::collections::BTreeMap;
use std::env;
use std::ffi::OsString;
use std::io::{self, BufWriter, Write};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, ExitCode};

use robust_core::CmdResult;

const EXIT_CANCELED: u8 = 125;
const EXIT_CANNOT_INVOKE: u8 = 126;
const EXIT_ENOENT: u8 = 127;

fn usage() -> ExitCode {
    eprintln!("usage: env [-0iv] [-C workdir] [-P utilpath] [-S string] [-u name]");
    eprintln!("           [name=value ...] [utility [argument ...]]");
    ExitCode::FAILURE
}

/// FreeBSD `env -S` string splitter with quotes, escapes, and `${VAR}` expansion.
pub fn split_string(input: &str) -> Result<Vec<OsString>, String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_word = false;
    let mut in_single = false;
    let mut in_double = false;
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else {
                cur.push(ch);
            }
            i += 1;
            continue;
        }
        if in_double {
            if ch == '"' {
                in_double = false;
                i += 1;
                continue;
            }
            if ch == '\\' && i + 1 < chars.len() {
                i += 1;
                match chars[i] {
                    'c' => break,
                    'f' => cur.push('\x0c'),
                    'n' => cur.push('\n'),
                    'r' => cur.push('\r'),
                    't' => cur.push('\t'),
                    'v' => cur.push('\x0b'),
                    '_' => cur.push(' '),
                    other => cur.push(other),
                }
                i += 1;
                continue;
            }
            if ch == '$' && i + 1 < chars.len() && chars[i + 1] == '{' {
                if let Some(end) = chars[i + 2..].iter().position(|&c| c == '}') {
                    let var: String = chars[i + 2..i + 2 + end].iter().collect();
                    if let Ok(val) = env::var(&var) {
                        cur.push_str(&val);
                    }
                    i = i + 2 + end + 1;
                    continue;
                }
            }
            cur.push(ch);
            i += 1;
            continue;
        }

        // Unquoted
        match ch {
            ' ' | '\t' => {
                if in_word {
                    out.push(OsString::from(std::mem::take(&mut cur)));
                    in_word = false;
                }
            }
            '#' if !in_word => {
                // Comment to end of string
                break;
            }
            '\'' => {
                in_single = true;
                in_word = true;
            }
            '"' => {
                in_double = true;
                in_word = true;
            }
            '\\' => {
                in_word = true;
                if i + 1 < chars.len() {
                    i += 1;
                    match chars[i] {
                        'c' => break,
                        'f' => cur.push('\x0c'),
                        'n' => cur.push('\n'),
                        'r' => cur.push('\r'),
                        't' => cur.push('\t'),
                        'v' => cur.push('\x0b'),
                        '_' => {
                            if !cur.is_empty() {
                                out.push(OsString::from(std::mem::take(&mut cur)));
                            }
                            in_word = false;
                        }
                        other => cur.push(other),
                    }
                }
            }
            '$' if i + 1 < chars.len() && chars[i + 1] == '{' => {
                in_word = true;
                if let Some(end) = chars[i + 2..].iter().position(|&c| c == '}') {
                    let var: String = chars[i + 2..i + 2 + end].iter().collect();
                    if let Ok(val) = env::var(&var) {
                        cur.push_str(&val);
                    }
                    i = i + 2 + end + 1;
                    continue;
                } else {
                    cur.push(ch);
                }
            }
            _ => {
                in_word = true;
                cur.push(ch);
            }
        }
        i += 1;
    }

    if in_single || in_double {
        return Err("unterminated quote in -S argument".to_string());
    }
    if in_word {
        out.push(OsString::from(cur));
    }
    Ok(out)
}

pub fn run(args: &[OsString]) -> CmdResult {
    let mut env_map: BTreeMap<OsString, OsString> = env::vars_os().collect();
    let mut workdir: Option<OsString> = None;
    let mut altpath: Option<OsString> = None;
    let mut term = b'\n';
    let mut verbosity = 0usize;

    // Work on a mutable queue so -S can splice arguments in-place
    let mut queue: Vec<OsString> = args.to_vec();
    let mut i = 0;

    while i < queue.len() {
        let s = queue[i].to_string_lossy().into_owned();
        if s == "--" {
            i += 1;
            break;
        }
        if s == "-" {
            env_map.clear();
            i += 1;
            continue;
        }
        if !s.starts_with('-') {
            break;
        }
        let chars: Vec<char> = s[1..].chars().collect();
        let mut idx = 0;
        while idx < chars.len() {
            match chars[idx] {
                'i' => {
                    if verbosity > 0 {
                        eprintln!("#env clearing environ");
                    }
                    env_map.clear();
                }
                '0' => term = b'\0',
                'v' => verbosity += 1,
                'C' | 'P' | 'u' | 'S' => {
                    let flag = chars[idx];
                    let rest: String = chars[idx + 1..].iter().collect();
                    let val = if !rest.is_empty() {
                        OsString::from(rest)
                    } else {
                        i += 1;
                        if i >= queue.len() {
                            return usage();
                        }
                        queue[i].clone()
                    };
                    match flag {
                        'C' => workdir = Some(val),
                        'P' => altpath = Some(val),
                        'u' => {
                            if verbosity > 0 {
                                eprintln!("#env unset:\t{}", val.to_string_lossy());
                            }
                            env_map.remove(&val);
                        }
                        'S' => {
                            let val_str = val.to_string_lossy();
                            match split_string(&val_str) {
                                Ok(expanded) => {
                                    queue.splice(i + 1..i + 1, expanded);
                                }
                                Err(msg) => {
                                    eprintln!("env: {msg}");
                                    return ExitCode::from(EXIT_CANCELED);
                                }
                            }
                        }
                        _ => unreachable!(),
                    }
                    break;
                }
                other => {
                    eprintln!("env: illegal option -- {other}");
                    return usage()
                }
            }
            idx += 1;
        }
        i += 1;
    }

    // Parse NAME=VALUE assignments
    while i < queue.len() {
        let s = queue[i].to_string_lossy();
        if let Some((k, v)) = s.split_once('=') {
            if verbosity > 0 {
                eprintln!("#env setenv:\t{k}={v}");
            }
            env_map.insert(OsString::from(k), OsString::from(v));
            i += 1;
        } else {
            break;
        }
    }

    // No utility -> print environment
    if i >= queue.len() {
        let stdout = io::stdout();
        let mut out = BufWriter::new(stdout.lock());
        for (k, v) in &env_map {
            let _ = out.write_all(k.to_string_lossy().as_bytes());
            let _ = out.write_all(b"=");
            let _ = out.write_all(v.to_string_lossy().as_bytes());
            let _ = out.write_all(&[term]);
        }
        let _ = out.flush();
        return ExitCode::SUCCESS;
    }

    if term == b'\0' {
        eprintln!("env: cannot specify -0 with command");
        return ExitCode::from(EXIT_CANCELED);
    }

    if let Some(ref wd) = workdir {
        if let Err(e) = env::set_current_dir(Path::new(wd)) {
            eprintln!("env: cannot change directory to '{}': {e}", wd.to_string_lossy());
            return ExitCode::from(EXIT_CANCELED);
        }
    }

    let util = &queue[i];
    let util_args = &queue[i + 1..];

    // Resolve via altpath (-P) if provided and util does not contain '/'
    let resolved_util: OsString = if let Some(ref ap) = altpath {
        let us = util.to_string_lossy();
        if us.contains('/') {
            util.clone()
        } else {
            let mut found = None;
            for dir in ap.to_string_lossy().split(':') {
                let d = if dir.is_empty() { "." } else { dir };
                let cand = Path::new(d).join(util);
                if cand.is_file() {
                    found = Some(cand.into_os_string());
                    break;
                }
            }
            found.unwrap_or_else(|| util.clone())
        }
    } else {
        util.clone()
    };

    if verbosity > 0 {
        eprintln!("#env executing:\t{}", resolved_util.to_string_lossy());
    }

    let mut cmd = Command::new(&resolved_util);
    cmd.args(util_args);
    cmd.env_clear();
    for (k, v) in &env_map {
        cmd.env(k, v);
    }

    let err = cmd.exec();
    let code = if err.kind() == io::ErrorKind::NotFound {
        EXIT_ENOENT
    } else {
        EXIT_CANNOT_INVOKE
    };
    eprintln!("env: {}: {err}", util.to_string_lossy());
    ExitCode::from(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_freebsd_dash_s_strings() {
        let res = split_string("FOO=1 'hello world' \"a\\nb\"").unwrap();
        assert_eq!(
            res,
            vec![
                OsString::from("FOO=1"),
                OsString::from("hello world"),
                OsString::from("a\nb")
            ]
        );
        let res2 = split_string("cmd arg1 # comment ignored").unwrap();
        assert_eq!(res2, vec![OsString::from("cmd"), OsString::from("arg1")]);
    }
}
