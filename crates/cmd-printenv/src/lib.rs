use std::env;
use std::ffi::OsString;
use std::io::{self, BufWriter, Write};
use std::process::ExitCode;

use robust_core::{CmdResult, json_quote, os_str_bytes};

#[derive(Debug, Default, PartialEq, Eq)]
struct Options {
    json: bool,
    sort: bool,
    help: bool,
    name: Option<OsString>,
}

fn print_help() {
    println!("usage: printenv [name]");
    println!();
    println!("ROBUST extensions:");
    println!("  --json    Output environment variables as a JSON object");
    println!("  --sort    Sort environment variables alphabetically by key");
    println!("  --help    Display this help message");
}

fn parse_args(args: &[OsString]) -> Result<Options, ()> {
    let mut opts = Options::default();
    let mut i = 0;
    while i < args.len() {
        let bytes = os_str_bytes(&args[i]);
        if bytes.as_ref() == b"--" {
            i += 1;
            break;
        }
        if bytes.starts_with(b"--") {
            match bytes.as_ref() {
                b"--help" => {
                    opts.help = true;
                    return Ok(opts);
                }
                b"--json" => opts.json = true,
                b"--sort" => opts.sort = true,
                _ => return Err(()),
            }
            i += 1;
            continue;
        }
        if bytes.len() > 1 && bytes[0] == b'-' {
            eprintln!("printenv: illegal option -- {}", bytes[1] as char);
            return Err(());
        }
        break;
    }

    match args.len() - i {
        0 => {}
        1 => opts.name = Some(args[i].clone()),
        _ => return Err(()),
    }
    Ok(opts)
}

pub fn run(args: &[OsString]) -> CmdResult {
    if let Err(e) = robust_core::enter_sandbox() {
        eprintln!("printenv: capsicum: {e}");
        return ExitCode::FAILURE;
    }

    let opts = match parse_args(args) {
        Ok(o) => o,
        Err(()) => {
            eprintln!("usage: printenv [name]");
            return ExitCode::FAILURE;
        }
    };

    if opts.help {
        print_help();
        return ExitCode::SUCCESS;
    }

    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());

    match opts.name {
        None => {
            let mut vars: Vec<(OsString, OsString)> = env::vars_os().collect();
            if opts.sort || opts.json {
                vars.sort_by(|a, b| a.0.cmp(&b.0));
            }
            if opts.json {
                let res = (|| -> io::Result<()> {
                    write!(out, "{{")?;
                    for (idx, (k, v)) in vars.iter().enumerate() {
                        if idx > 0 {
                            write!(out, ",")?;
                        }
                        write!(
                            out,
                            "{}:{}",
                            json_quote(&k.to_string_lossy()),
                            json_quote(&v.to_string_lossy())
                        )?;
                    }
                    writeln!(out, "}}")
                })();
                if let Err(e) = res {
                    eprintln!("printenv: stdout: {e}");
                    return ExitCode::FAILURE;
                }
            } else {
                for (k, v) in vars {
                    if let Err(e) = out
                        .write_all(&os_str_bytes(&k))
                        .and_then(|()| out.write_all(b"="))
                        .and_then(|()| out.write_all(&os_str_bytes(&v)))
                        .and_then(|()| out.write_all(b"\n"))
                    {
                        eprintln!("printenv: stdout: {e}");
                        return ExitCode::FAILURE;
                    }
                }
            }
        }
        Some(key) => match env::var_os(&key) {
            Some(val) => {
                let res = if opts.json {
                    writeln!(
                        out,
                        "{{{}:{}}}",
                        json_quote(&key.to_string_lossy()),
                        json_quote(&val.to_string_lossy())
                    )
                } else {
                    out.write_all(&os_str_bytes(&val))
                        .and_then(|()| out.write_all(b"\n"))
                };
                if let Err(e) = res {
                    eprintln!("printenv: stdout: {e}");
                    return ExitCode::FAILURE;
                }
            }
            None => return ExitCode::FAILURE,
        },
    }

    if let Err(e) = out.flush() {
        eprintln!("printenv: stdout: {e}");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_zero_one_or_error() {
        assert_eq!(parse_args(&[]).unwrap().name, None);
        assert_eq!(
            parse_args(&[OsString::from("HOME")]).unwrap().name,
            Some(OsString::from("HOME"))
        );
        assert!(parse_args(&[OsString::from("A"), OsString::from("B")]).is_err());
        assert!(parse_args(&[OsString::from("-z")]).is_err());
    }
}
