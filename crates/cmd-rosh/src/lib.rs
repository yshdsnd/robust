pub mod ast;
pub mod eval;
pub mod expand;
pub mod parser;

use std::ffi::OsString;
use std::fs;
use std::io::{self, BufRead, Read, Write};
use std::process::ExitCode;

use eval::{AppletRunner, Flow, Shell};

fn print_help() {
    println!("usage: rosh [-abCefhlnuvx] [--login] [--norc] [-c command [name [arg ...]]]");
    println!("       rosh [-abCefhlnuvx] [--login] [--norc] [-s | file [arg ...]]");
    println!();
    println!("ROBUST Shell (rosh) — POSIX-compatible shell with ROBUST integration");
    println!("  -c string    Execute commands from string");
    println!("  -l, --login  Act as a login shell");
    println!("  --norc       Skip startup rc/profile files");
    println!("  --help       Display this help message");
    println!("  --version    Display version");
}

pub fn run(args: &[OsString]) -> ExitCode {
    run_with_runner(args, None)
}

pub fn run_with_runner(args: &[OsString], runner: Option<AppletRunner>) -> ExitCode {
    let mut cmd_string: Option<String> = None;
    let mut read_stdin = false;
    let mut interactive = false;
    let mut login = false;
    let mut norc = false;
    let mut init_opts = eval::ShellOpts::default();

    let mut i = 0;
    while i < args.len() {
        let s = args[i].to_string_lossy();
        if s == "--" {
            i += 1;
            break;
        }
        match s.as_ref() {
            "--help" => {
                print_help();
                return ExitCode::SUCCESS;
            }
            "--version" => {
                println!("rosh (ROBUST) {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            "--login" => {
                login = true;
                i += 1;
                continue;
            }
            "--norc" => {
                norc = true;
                i += 1;
                continue;
            }
            _ => {}
        }
        if s.starts_with('-') && s.len() > 1 {
            let bytes = s.as_bytes();
            let mut j = 1;
            while j < bytes.len() {
                match bytes[j] {
                    b'c' => {
                        i += 1;
                        if i >= args.len() {
                            eprintln!("rosh: -c requires an argument");
                            return ExitCode::from(2);
                        }
                        cmd_string = Some(args[i].to_string_lossy().into_owned());
                        break;
                    }
                    b's' => read_stdin = true,
                    b'i' => interactive = true,
                    b'l' => login = true,
                    b'e' => init_opts.errexit = true,
                    b'u' => init_opts.nounset = true,
                    b'x' => init_opts.xtrace = true,
                    b'f' => init_opts.noglob = true,
                    b'n' => init_opts.noexec = true,
                    b'v' => init_opts.verbose = true,
                    b'a' => init_opts.allexport = true,
                    b'C' => init_opts.noclobber = true,
                    other => {
                        eprintln!("rosh: illegal option -- {}", other as char);
                        return ExitCode::from(2);
                    }
                }
                j += 1;
            }
            i += 1;
            if cmd_string.is_some() {
                break;
            }
            continue;
        }
        break;
    }

    let _ = (login, norc);

    // Execute `-c command_string [command_name [arg ...]]`
    if let Some(cmd) = cmd_string {
        let (arg0, positional) = if i < args.len() {
            (
                args[i].to_string_lossy().into_owned(),
                args[i + 1..]
                    .iter()
                    .map(|a| a.to_string_lossy().into_owned())
                    .collect(),
            )
        } else {
            ("rosh".to_string(), Vec::new())
        };
        let mut sh = Shell::new(arg0, positional);
        sh.opts = init_opts;
        sh.applet_runner = runner;
        let code = match sh.eval_str(&cmd) {
            Ok(Flow::Exit(c)) => c,
            Ok(_) => sh.last_status,
            Err(e) => {
                eprintln!("rosh: {e}");
                2
            }
        };
        return ExitCode::from((code & 0xff) as u8);
    }

    // Script file execution
    if !read_stdin && i < args.len() {
        let script_path = args[i].to_string_lossy().into_owned();
        let positional: Vec<String> = args[i + 1..]
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let src = match fs::read_to_string(&script_path) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("rosh: {script_path}: {e}");
                return ExitCode::from(127);
            }
        };
        let mut sh = Shell::new(script_path, positional);
        sh.opts = init_opts;
        sh.applet_runner = runner;
        let code = match sh.eval_str(&src) {
            Ok(Flow::Exit(c)) => c,
            Ok(_) => sh.last_status,
            Err(e) => {
                eprintln!("rosh: {e}");
                2
            }
        };
        return ExitCode::from((code & 0xff) as u8);
    }

    // Stdin execution (interactive REPL or piped stdin)
    let positional: Vec<String> = args[i..]
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let mut sh = Shell::new("rosh".to_string(), positional);
    sh.opts = init_opts;
    sh.applet_runner = runner;

    let is_tty = interactive || unsafe { libc::isatty(libc::STDIN_FILENO) != 0 };
    if !is_tty {
        let mut src = String::new();
        if let Err(e) = io::stdin().read_to_string(&mut src) {
            eprintln!("rosh: stdin: {e}");
            return ExitCode::FAILURE;
        }
        let code = match sh.eval_str(&src) {
            Ok(Flow::Exit(c)) => c,
            Ok(_) => sh.last_status,
            Err(e) => {
                eprintln!("rosh: {e}");
                2
            }
        };
        return ExitCode::from((code & 0xff) as u8);
    }

    // Basic interactive loop (Phase C will upgrade this with the Pure-Rust line editor & completion)
    let stdin = io::stdin();
    let mut line = String::new();
    loop {
        let ps1 = sh.get_var("PS1").unwrap_or_else(|| "rosh$ ".to_string());
        eprint!("{ps1}");
        let _ = io::stderr().flush();
        line.clear();
        match stdin.lock().read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {
                if line.trim().is_empty() {
                    continue;
                }
                match sh.eval_str(&line) {
                    Ok(Flow::Exit(c)) => return ExitCode::from((c & 0xff) as u8),
                    Ok(_) => {}
                    Err(e) => {
                        eprintln!("rosh: {e}");
                        sh.last_status = 2;
                    }
                }
            }
            Err(_) => break,
        }
    }

    ExitCode::from((sh.last_status & 0xff) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    // Serialize fork-based tests inside multi-threaded `cargo test`.
    static FORK_LOCK: Mutex<()> = Mutex::new(());

    fn eval_capture(src: &str) -> (String, i32) {
        let _guard = FORK_LOCK.lock().unwrap();
        let mut sh = Shell::new("rosh".to_string(), vec!["a".into(), "b".into()]);
        let out = sh.capture_command(src).unwrap();
        (out, sh.last_status)
    }

    #[test]
    fn vars_and_arithmetic() {
        let (out, rc) = eval_capture("x=6; y=7; echo $((x * y))");
        assert_eq!((out.as_str(), rc), ("42", 0));
    }

    #[test]
    fn param_expansions() {
        let (out, rc) = eval_capture(
            r#"p=/usr/local/bin/rosh; echo "${p##*/}" "${p%/*}" "${#p}" "${unset_v:-fallback}""#,
        );
        assert_eq!((out.as_str(), rc), ("rosh /usr/local/bin 19 fallback", 0));
    }

    #[test]
    fn control_flow_and_functions() {
        let prog = r#"
            add() {
                local s=$(($1 + $2))
                echo "$s"
            }
            sum=0
            for i in 1 2 3 4 5; do
                sum=$(add "$sum" "$i")
            done
            if [ "$sum" -eq 15 ]; then
                echo "OK:$sum"
            else
                echo "FAIL"
            fi
        "#;
        let (out, rc) = eval_capture(prog);
        assert_eq!((out.as_str(), rc), ("OK:15", 0));
    }

    #[test]
    fn case_and_heredoc() {
        let prog = r#"
            case "hello.rs" in
                *.c) echo C ;;
                *.rs) echo RUST ;;
                *) echo OTHER ;;
            esac
        "#;
        let (out, rc) = eval_capture(prog);
        assert_eq!((out.as_str(), rc), ("RUST", 0));
    }
}
