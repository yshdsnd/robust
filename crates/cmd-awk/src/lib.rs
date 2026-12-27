pub mod ast;
pub mod eval;
pub mod parser;

use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::process::ExitCode;

use ast::{lex, unescape_awk_str};
use eval::{AwkVm, Value, parse_var_assign};
use parser::Parser;

fn print_usage() {
    eprintln!("usage: awk [-F fs] [-v var=value] [-f progfile | 'prog'] [file ...]");
}

pub fn run(args: &[OsString]) -> ExitCode {
    let mut fs_opt: Option<String> = None;
    let mut var_assigns: Vec<(String, String)> = Vec::new();
    let mut prog_files: Vec<String> = Vec::new();
    let mut rest: Vec<String> = Vec::new();

    let mut i = 0;
    let mut end_opts = false;
    while i < args.len() {
        let s = args[i].to_string_lossy();
        if !end_opts && s.starts_with('-') && s.len() > 1 {
            if s == "--" {
                end_opts = true;
                i += 1;
                continue;
            }
            let bytes = s.as_bytes();
            let j = 1;
            if j < bytes.len() {
                match bytes[j] {
                    b'F' => {
                        let val = if j + 1 < bytes.len() {
                            s[j + 1..].to_string()
                        } else {
                            i += 1;
                            if i >= args.len() {
                                eprintln!("awk: option requires an argument -- F");
                                return ExitCode::FAILURE;
                            }
                            args[i].to_string_lossy().into_owned()
                        };
                        fs_opt = Some(unescape_awk_str(&val));
                    }
                    b'v' => {
                        let val = if j + 1 < bytes.len() {
                            s[j + 1..].to_string()
                        } else {
                            i += 1;
                            if i >= args.len() {
                                eprintln!("awk: option requires an argument -- v");
                                return ExitCode::FAILURE;
                            }
                            args[i].to_string_lossy().into_owned()
                        };
                        match parse_var_assign(&val) {
                            Some(kv) => var_assigns.push(kv),
                            None => {
                                eprintln!("awk: invalid -v assignment: {val}");
                                return ExitCode::FAILURE;
                            }
                        }
                    }
                    b'f' => {
                        let val = if j + 1 < bytes.len() {
                            s[j + 1..].to_string()
                        } else {
                            i += 1;
                            if i >= args.len() {
                                eprintln!("awk: option requires an argument -- f");
                                return ExitCode::FAILURE;
                            }
                            args[i].to_string_lossy().into_owned()
                        };
                        prog_files.push(val);
                    }
                    other => {
                        eprintln!("awk: illegal option -- {}", other as char);
                        print_usage();
                        return ExitCode::from(2);
                    }
                }
            }
            i += 1;
            continue;
        }
        rest.push(s.into_owned());
        end_opts = true;
        i += 1;
    }

    let mut prog_src = String::new();
    let input_args: Vec<String>;

    if !prog_files.is_empty() {
        for (idx, pf) in prog_files.iter().enumerate() {
            match fs::read_to_string(pf) {
                Ok(content) => {
                    if idx > 0 {
                        prog_src.push('\n');
                    }
                    prog_src.push_str(&content);
                }
                Err(e) => {
                    eprintln!("awk: cannot open `{pf}': {e}");
                    return ExitCode::from(2);
                }
            }
        }
        input_args = rest;
    } else if let Some((first, tail)) = rest.split_first() {
        prog_src = first.clone();
        input_args = tail.to_vec();
    } else {
        print_usage();
        return ExitCode::from(2);
    }

    let src_file_suffix = if prog_files.len() == 1 {
        format!(" source file {}", prog_files[0])
    } else {
        String::new()
    };

    let toks = match lex(&prog_src) {
        Ok(t) => t,
        Err(_) => {
            eprintln!("awk: syntax error at source line 1{src_file_suffix}");
            eprintln!(" context is");
            eprintln!("\t >>>  <<< ");
            eprintln!("awk: bailing out at source line 1{src_file_suffix}");
            return ExitCode::from(2);
        }
    };
    let mut parser = Parser::new(toks);
    let program = match parser.parse_program() {
        Ok(p) => p,
        Err(_) => {
            eprintln!("awk: syntax error at source line 1{src_file_suffix}");
            eprintln!(" context is");
            eprintln!("\t >>>  <<< ");
            eprintln!("awk: bailing out at source line 1{src_file_suffix}");
            return ExitCode::from(2);
        }
    };

    let mut argv = vec!["awk".to_string()];
    argv.extend(input_args.iter().cloned());

    let mut vm = AwkVm::new(&program, &argv);
    if let Some(fs) = fs_opt {
        vm.vars.insert("FS".to_string(), Value::Str(fs));
    }
    for (k, v) in var_assigns {
        vm.vars.insert(k, Value::from_input_str(v));
    }

    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());
    match vm.run_program(&program, &input_args, &mut out) {
        Ok(code) => {
            let _ = out.flush();
            ExitCode::from((code & 0xff) as u8)
        }
        Err(e) => {
            let _ = out.flush();
            eprintln!("awk: {e}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn run_awk(prog: &str, input: &str, fs: Option<&str>) -> String {
        let toks = lex(prog).unwrap();
        let mut p = Parser::new(toks);
        let program = p.parse_program().unwrap();
        let mut vm = AwkVm::new(&program, &["awk".to_string()]);
        if let Some(f) = fs {
            vm.vars.insert("FS".to_string(), Value::Str(f.to_string()));
        }
        let mut out = Vec::new();
        // Run BEGIN
        for rule in &program.rules {
            if matches!(rule.pattern, ast::Pattern::Begin) {
                let _ = vm.run_program(&program, &[], &mut out);
                return String::from_utf8(out).unwrap();
            }
        }
        let _ = Cursor::new(input);
        // Use a temp file or direct stream test via helper
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn begin_and_printf() {
        let out = run_awk(r#"BEGIN { printf "%s=%04d\n", "x", 42 }"#, "", None);
        assert_eq!(out, "x=0042\n");
    }

    #[test]
    fn user_function_and_arrays() {
        let prog = r#"
            function fib(n) {
                if (n <= 1) return n
                return fib(n - 1) + fib(n - 2)
            }
            BEGIN {
                a["k"] = fib(10)
                print a["k"]
            }
        "#;
        assert_eq!(run_awk(prog, "", None), "55\n");
    }
}
