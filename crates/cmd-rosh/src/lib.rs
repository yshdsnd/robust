pub mod ast;
pub mod complete;
pub mod eval;
pub mod expand;
pub mod lineedit;
pub mod parser;

use std::ffi::OsString;
use std::fs;
use std::io::{self, Read};
use std::process::ExitCode;

use complete::AppletMeta;
use eval::{AppletRunner, Flow, Shell};
use lineedit::{ReadOutcome, read_line_interactive};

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
    run_with_integration(args, None, &[], false)
}

pub fn run_with_runner(args: &[OsString], runner: Option<AppletRunner>) -> ExitCode {
    run_with_integration(args, runner, &[], false)
}

pub fn run_with_integration(
    args: &[OsString],
    runner: Option<AppletRunner>,
    meta: &'static [AppletMeta],
    posix_sh_mode: bool,
) -> ExitCode {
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

    let init_shell = |arg0: String, positional: Vec<String>| -> Shell {
        let mut sh = Shell::new(arg0, positional);
        sh.opts = init_opts.clone();
        sh.applet_runner = runner;
        sh.applet_meta = meta;
        sh.posix_sh_mode = posix_sh_mode;
        if posix_sh_mode && sh.get_var("ROSH_PREFER_BUILTIN").is_none() {
            sh.prefer_builtin = false;
        }
        sh
    };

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
            (
                if posix_sh_mode { "sh" } else { "rosh" }.to_string(),
                Vec::new(),
            )
        };
        let mut sh = init_shell(arg0, positional);
        if login {
            sh.load_startup_files(true, false, norc);
        }
        let code = match sh.eval_str(&cmd) {
            Ok(Flow::Exit(c)) => c,
            Ok(_) => sh.last_status,
            Err(e) => {
                eprintln!("rosh: {e}");
                2
            }
        };
        sh.run_logout_files(login, norc);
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
        let mut sh = init_shell(script_path, positional);
        if login {
            sh.load_startup_files(true, false, norc);
        }
        let code = match sh.eval_str(&src) {
            Ok(Flow::Exit(c)) => c,
            Ok(_) => sh.last_status,
            Err(e) => {
                eprintln!("rosh: {e}");
                2
            }
        };
        sh.run_logout_files(login, norc);
        return ExitCode::from((code & 0xff) as u8);
    }

    // Stdin execution (interactive REPL or piped stdin)
    let positional: Vec<String> = args[i..]
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let mut sh = init_shell(
        if posix_sh_mode { "sh" } else { "rosh" }.to_string(),
        positional,
    );

    let is_tty = interactive || unsafe { libc::isatty(libc::STDIN_FILENO) != 0 };
    if !is_tty {
        if login {
            sh.load_startup_files(true, false, norc);
        }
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
        sh.run_logout_files(login, norc);
        return ExitCode::from((code & 0xff) as u8);
    }

    sh.interactive = true;
    sh.load_startup_files(login, true, norc);
    sh.load_history();

    let mut exit_code: Option<i32> = None;
    loop {
        sh.reap_jobs();
        match read_line_interactive(&sh) {
            ReadOutcome::Eof => break,
            ReadOutcome::Interrupted => {
                sh.last_status = 130;
                continue;
            }
            ReadOutcome::Line(line) => {
                if line.trim().is_empty() {
                    continue;
                }
                sh.push_history(&line);
                match sh.eval_str(&line) {
                    Ok(Flow::Exit(c)) => {
                        exit_code = Some(c);
                        break;
                    }
                    Ok(_) => {}
                    Err(e) => {
                        eprintln!("rosh: {e}");
                        sh.last_status = 2;
                    }
                }
            }
        }
    }

    sh.save_history();
    sh.run_logout_files(login, norc);
    ExitCode::from((exit_code.unwrap_or(sh.last_status) & 0xff) as u8)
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

    #[test]
    fn zero_config_completion() {
        static META: &[AppletMeta] = &[
            AppletMeta {
                name: "less",
                category: "text",
                extensions: &["--md", "--markdown", "--help"],
            },
            AppletMeta {
                name: "ls",
                category: "file",
                extensions: &["--json", "--help"],
            },
        ];
        let mut sh = Shell::new("rosh".to_string(), vec![]);
        sh.applet_meta = META;
        sh.set_var("MY_ROSH_VAR", "123").unwrap();

        // Option completion for `less --m`
        let r = complete::complete_line("less --m", 8, &sh);
        let texts: Vec<&str> = r.candidates.iter().map(|c| c.text.as_str()).collect();
        assert!(texts.contains(&"--md"), "{texts:?}");
        assert!(texts.contains(&"--markdown=auto"), "{texts:?}");

        // Variable completion
        let rv = complete::complete_line("echo $MY_ROSH", 13, &sh);
        assert_eq!(rv.candidates.len(), 1);
        assert_eq!(rv.candidates[0].text, "$MY_ROSH_VAR");
    }

    #[test]
    fn cmd_subst_case_getopts_setvar() {
        let prog = r#"
            res=$(
                case "foo" in
                bar|foo) echo MATCHED ;;
                esac
            )
            false
            x=1
            st=$?
            setvar myvar "hello"
            parse() {
                local OPTIND=1 opt out=""
                while getopts ab: opt; do
                    out="${out}${opt}${OPTARG}"
                done
                shift $((OPTIND - 1))
                echo "$out:$1"
            }
            echo "$res:$st:$myvar:$(parse -a -b42 tail)"
        "#;
        let (out, rc) = eval_capture(prog);
        assert_eq!((out.as_str(), rc), ("MATCHED:0:hello:ab42:tail", 0));
    }

    #[test]
    fn case_fallthrough_set_o_and_char_class() {
        let prog = r#"
            out=""
            case "inet6 fe80::1" in
            inet6[[:space:]]*)
                out="v6"
                ;&
            *)
                out="${out}+tunnel"
                ;;
            esac
            set -o noglob
            g="$-"
            set +o noglob
            echo "$out:$g"
        "#;
        let (out, rc) = eval_capture(prog);
        assert_eq!(rc, 0);
        assert!(out.starts_with("v6+tunnel:") && out.contains('f'), "got {out}");
    }

    #[test]
    fn ansi_c_quoting_ifs_and_local_dash() {
        let prog = r#"
            f() {
                local -
                local IFS=$'\n'
                set -o noglob
                for x in $(printf 'a\nb\n'); do
                    if [ "$x" = "a" ]; then
                        continue
                    fi
                    echo "GOT:$x:$-"
                done
            }
            f
            echo "AFTER:$-"
        "#;
        let (out, rc) = eval_capture(prog);
        assert_eq!(rc, 0);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 2, "got {out:?}");
        assert!(lines[0].starts_with("GOT:b:") && lines[0].contains('f'), "{lines:?}");
        assert!(!lines[1].contains('f'), "local - should restore noglob: {lines:?}");
    }

    #[test]
    fn alias_expansion_self_ref_and_quoting() {
        let prog = r#"
            alias greet='echo HELLO'
            alias echo='echo PREFIX'
            alias run='echo '
            alias hi='WORLD'
            alias piped='echo a b | tr a-z A-Z'
            greet
            echo test
            \echo raw1
            'echo' raw2
            run hi
            piped
            unalias echo
            echo plain
        "#;
        let (out, rc) = eval_capture(prog);
        assert_eq!(rc, 0);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(
            lines,
            vec![
                "PREFIX HELLO",
                "PREFIX test",
                "raw1",
                "raw2",
                "PREFIX WORLD",
                "PREFIX A B",
                "plain",
            ]
        );
    }

    #[test]
    fn zsh_equals_expansion() {
        let prog = r#"
            echo =sh
            echo \=sh '=sh' "=sh" = ==
            p==sh
            echo "$p"
        "#;
        let (out, rc) = eval_capture(prog);
        assert_eq!(rc, 0);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 3, "got {lines:?}");
        assert!(lines[0].ends_with("/sh"), "expected path to sh, got {}", lines[0]);
        assert_eq!(lines[1], "=sh =sh =sh = ==");
        assert_eq!(lines[2], lines[0]);

        // Non-existent command returns error
        let (_, rc_err) = eval_capture("echo =definitely_no_such_cmd_rosh_999");
        assert_ne!(rc_err, 0);
    }

    #[test]
    fn test_builtin_negation_and_compound_parens() {
        let prog = r#"
            [ ! -f /nonexistent_rosh_test_path_999 ] && echo NEG_FILE_OK
            [ -d / -a ! -f /nonexistent_rosh_test_path_999 ] && echo CLEANVAR_STYLE_OK
            [ ! "a" = "b" ] && echo NEG_EQ_OK
            [ \( "a" = "a" \) -o \( "b" = "c" \) ] && echo COMPOUND_PAREN_OK
        "#;
        let (out, rc) = eval_capture(prog);
        assert_eq!(rc, 0);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(
            lines,
            vec![
                "NEG_FILE_OK",
                "CLEANVAR_STYLE_OK",
                "NEG_EQ_OK",
                "COMPOUND_PAREN_OK",
            ]
        );
    }
}
