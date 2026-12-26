//! `clear` — clear the terminal screen.

use std::ffi::OsString;
use std::io::{self, Write};
use std::process::ExitCode;

fn print_help() {
    println!("usage: clear [-x] [-T type]");
    println!();
    println!("ROBUST extensions:");
    println!("  --help    Display this help message");
}

pub fn run(args: &[OsString]) -> ExitCode {
    let mut keep_scrollback = false;
    let mut i = 0;

    while i < args.len() {
        let s = args[i].to_string_lossy();
        if s == "--help" {
            print_help();
            return ExitCode::SUCCESS;
        }
        if s == "-x" {
            keep_scrollback = true;
            i += 1;
            continue;
        }
        if s == "-T" {
            i += 1;
            if i >= args.len() {
                eprintln!("clear: option requires an argument -- T");
                return ExitCode::FAILURE;
            }
            i += 1;
            continue;
        }
        if s.starts_with('-') && s.len() > 1 {
            eprintln!("clear: illegal option -- {}", s.chars().nth(1).unwrap_or('?'));
            eprintln!("usage: clear [-x] [-T type]");
            return ExitCode::FAILURE;
        }
        i += 1;
    }

    let _ = robust_core::enter_sandbox();

    let seq = if keep_scrollback {
        "\x1b[H\x1b[2J"
    } else {
        "\x1b[H\x1b[2J\x1b[3J"
    };
    let mut out = io::stdout().lock();
    let _ = out.write_all(seq.as_bytes());
    let _ = out.flush();
    ExitCode::SUCCESS
}
