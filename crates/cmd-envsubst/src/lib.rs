//! `envsubst` — substitute environment variables in shell format strings.

use std::collections::{HashMap, HashSet};
use std::env;
use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::process::ExitCode;

fn print_help() {
    println!("usage: envsubst [-v | --variables] [--help] [SHELL-FORMAT]");
    println!();
    println!("Substitutes the values of environment variables ($VAR and ${{VAR}}) in stdin.");
    println!();
    println!("Options:");
    println!("  -v, --variables   Output the variables occurring in SHELL-FORMAT");
    println!("  --help            Display this help message");
}

fn is_var_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_var_cont(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Extract shell variable references (`$VAR` and `${VAR}`) from `s` in order of appearance.
pub fn extract_variables(s: &str) -> Vec<String> {
    let bytes = s.as_bytes();
    let mut vars = Vec::new();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'$' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'{' {
                let start = i + 2;
                if start < bytes.len() && is_var_start(bytes[start]) {
                    let mut end = start + 1;
                    while end < bytes.len() && is_var_cont(bytes[end]) {
                        end += 1;
                    }
                    if end < bytes.len() && bytes[end] == b'}' {
                        vars.push(s[start..end].to_string());
                        i = end + 1;
                        continue;
                    }
                }
            } else if is_var_start(bytes[i + 1]) {
                let start = i + 1;
                let mut end = start + 1;
                while end < bytes.len() && is_var_cont(bytes[end]) {
                    end += 1;
                }
                vars.push(s[start..end].to_string());
                i = end;
                continue;
            }
        }
        i += 1;
    }
    vars
}

/// Substitute `$VAR` and `${VAR}` in `input` using `env_map`, optionally restricted to `allowed`.
pub fn substitute(
    input: &str,
    env_map: &HashMap<String, String>,
    allowed: Option<&HashSet<String>>,
) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'$' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'{' {
                let start = i + 2;
                if start < bytes.len() && is_var_start(bytes[start]) {
                    let mut end = start + 1;
                    while end < bytes.len() && is_var_cont(bytes[end]) {
                        end += 1;
                    }
                    if end < bytes.len() && bytes[end] == b'}' {
                        let name = &input[start..end];
                        if allowed.is_none_or(|set| set.contains(name)) {
                            if let Some(val) = env_map.get(name) {
                                out.push_str(val);
                            }
                            i = end + 1;
                            continue;
                        }
                    }
                }
            } else if is_var_start(bytes[i + 1]) {
                let start = i + 1;
                let mut end = start + 1;
                while end < bytes.len() && is_var_cont(bytes[end]) {
                    end += 1;
                }
                let name = &input[start..end];
                if allowed.is_none_or(|set| set.contains(name)) {
                    if let Some(val) = env_map.get(name) {
                        out.push_str(val);
                    }
                    i = end;
                    continue;
                }
            }
        }
        // Advance one UTF-8 character safely
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

pub fn run(args: &[OsString]) -> ExitCode {
    let mut show_vars = false;
    let mut shell_format: Option<String> = None;
    let mut end_opts = false;

    for arg in args {
        let s = arg.to_string_lossy();
        if !end_opts {
            match s.as_ref() {
                "--" => {
                    end_opts = true;
                    continue;
                }
                "--help" | "-h" => {
                    print_help();
                    return ExitCode::SUCCESS;
                }
                "-v" | "--variables" => {
                    show_vars = true;
                    continue;
                }
                _ if s.starts_with('-') && s.len() > 1 => {
                    eprintln!(
                        "envsubst: illegal option -- {}",
                        s.chars().nth(1).unwrap_or('?')
                    );
                    eprintln!("usage: envsubst [-v | --variables] [SHELL-FORMAT]");
                    return ExitCode::FAILURE;
                }
                _ => {}
            }
        }
        if shell_format.is_none() {
            shell_format = Some(s.into_owned());
        } else {
            eprintln!("envsubst: too many arguments");
            return ExitCode::FAILURE;
        }
    }

    if show_vars {
        let _ = robust_core::enter_sandbox();
        if let Some(fmt) = shell_format {
            let mut out = io::stdout().lock();
            for v in extract_variables(&fmt) {
                let _ = writeln!(out, "{v}");
            }
        }
        return ExitCode::SUCCESS;
    }

    // Snapshot environment before entering Capsicum
    let env_map: HashMap<String, String> = env::vars().collect();
    let _ = robust_core::enter_sandbox();

    let allowed: Option<HashSet<String>> = shell_format.map(|fmt| {
        extract_variables(&fmt).into_iter().collect()
    });

    let mut input = String::new();
    if let Err(e) = io::stdin().read_to_string(&mut input) {
        eprintln!("envsubst: read error: {e}");
        return ExitCode::FAILURE;
    }

    let result = substitute(&input, &env_map, allowed.as_ref());
    let mut out = io::stdout().lock();
    if let Err(e) = out.write_all(result.as_bytes()) {
        eprintln!("envsubst: write error: {e}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn substitutes_all_and_filtered() {
        let mut env = HashMap::new();
        env.insert("HOST".into(), "jail0".into());
        env.insert("PORT".into(), "8080".into());

        let tpl = "http://$HOST:${PORT}/$MISSING/日本語";
        assert_eq!(substitute(tpl, &env, None), "http://jail0:8080//日本語");

        let allow: HashSet<String> = extract_variables("$HOST").into_iter().collect();
        assert_eq!(
            substitute(tpl, &env, Some(&allow)),
            "http://jail0:${PORT}/$MISSING/日本語"
        );
    }

    #[test]
    fn extracts_vars() {
        assert_eq!(
            extract_variables("$FOO ${BAR_1} $123 ${BAD-VAR} $_OK"),
            vec!["FOO", "BAR_1", "_OK"]
        );
    }
}
