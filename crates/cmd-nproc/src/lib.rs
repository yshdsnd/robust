use std::ffi::OsString;
use std::process::ExitCode;

use robust_core::CmdResult;

const EX_USAGE: u8 = 64;

#[derive(Debug, Default, PartialEq, Eq)]
enum Action {
    #[default]
    Run,
    Help,
    Version,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Options {
    action: Action,
    all: bool,
    json: bool,
    ignore: usize,
}

#[derive(Debug)]
enum ParseError {
    Usage,
    BadIgnore(String),
}

fn parse_ignore(s: &str) -> Result<usize, ParseError> {
    match s.parse::<i32>() {
        Ok(v) if v >= 0 => Ok(v as usize),
        _ => Err(ParseError::BadIgnore(s.to_string())),
    }
}

fn parse_args(args: &[OsString]) -> Result<Options, ParseError> {
    let mut opts = Options::default();
    let mut i = 0;

    while i < args.len() {
        let s = args[i].to_str().ok_or(ParseError::Usage)?;
        if s == "--" {
            i += 1;
            break;
        }
        if s == "--all" {
            opts.all = true;
        } else if s == "--json" {
            opts.json = true;
        } else if s == "--help" {
            opts.action = Action::Help;
            return Ok(opts);
        } else if s == "--version" {
            opts.action = Action::Version;
            return Ok(opts);
        } else if let Some(val) = s.strip_prefix("--ignore=") {
            opts.ignore = parse_ignore(val)?;
        } else if s == "--ignore" {
            i += 1;
            if i >= args.len() {
                return Err(ParseError::Usage);
            }
            let val = args[i].to_str().ok_or(ParseError::Usage)?;
            opts.ignore = parse_ignore(val)?;
        } else {
            if s.starts_with("--") {
                eprintln!("nproc: unrecognized option `{s}'");
            } else if s.starts_with('-') && s.len() > 1 {
                eprintln!("nproc: illegal option -- {}", s.chars().nth(1).unwrap_or('?'));
            }
            return Err(ParseError::Usage);
        }
        i += 1;
    }

    if i < args.len() {
        return Err(ParseError::Usage);
    }

    Ok(opts)
}

fn print_usage() {
    eprintln!("usage: nproc [--all] [--ignore=count]");
    eprintln!("       nproc --help");
    eprintln!("       nproc --version");
}

fn print_help() {
    println!("usage: nproc [--all] [--ignore=count]");
    println!("       nproc --help");
    println!("       nproc --version");
    println!();
    println!("ROBUST extensions:");
    println!("  --json    Output CPU count in structured JSON format");
    println!("  --help    Display this help message");
}

fn get_cpu_count(all: bool) -> Result<usize, std::io::Error> {
    if all {
        #[cfg(unix)]
        {
            let n = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_CONF) };
            if n > 0 {
                return Ok(n as usize);
            }
            return Err(std::io::Error::last_os_error());
        }
    }
    std::thread::available_parallelism().map(|n| n.get())
}

pub fn run(args: &[OsString]) -> CmdResult {
    let opts = match parse_args(args) {
        Ok(o) => o,
        Err(ParseError::Usage) => {
            print_usage();
            return ExitCode::from(EX_USAGE);
        }
        Err(ParseError::BadIgnore(val)) => {
            eprintln!("nproc: bad ignore count: {val}");
            return ExitCode::FAILURE;
        }
    };

    match opts.action {
        Action::Help => {
            print_help();
            return ExitCode::SUCCESS;
        }
        Action::Version => {
            println!("nproc (robust) {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Action::Run => {}
    }

    let cpus = match get_cpu_count(opts.all) {
        Ok(n) => n,
        Err(e) => {
            eprintln!("nproc: {e}");
            return ExitCode::FAILURE;
        }
    };

    let result = cpus.saturating_sub(opts.ignore).max(1);
    if opts.json {
        println!("{{\"nproc\":{result}}}");
    } else {
        println!("{result}");
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_long_options() {
        let o = parse_args(&[OsString::from("--all"), OsString::from("--ignore=2")]).unwrap();
        assert!(o.all);
        assert_eq!(o.ignore, 2);

        let o2 = parse_args(&[OsString::from("--ignore"), OsString::from("3")]).unwrap();
        assert!(!o2.all);
        assert_eq!(o2.ignore, 3);

        assert!(parse_args(&[OsString::from("--ignore=-1")]).is_err());
        assert!(parse_args(&[OsString::from("extra")]).is_err());
    }
}
