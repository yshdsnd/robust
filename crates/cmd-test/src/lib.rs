use std::ffi::{CString, OsString};
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::Path;
use std::process::ExitCode;

use robust_core::CmdResult;

fn is_unary_op(s: &str) -> bool {
    matches!(
        s,
        "-r" | "-w"
            | "-x"
            | "-e"
            | "-f"
            | "-d"
            | "-c"
            | "-b"
            | "-p"
            | "-S"
            | "-L"
            | "-h"
            | "-s"
            | "-t"
            | "-u"
            | "-g"
            | "-k"
            | "-O"
            | "-G"
            | "-z"
            | "-n"
    )
}

fn is_binary_op(s: &str) -> bool {
    matches!(
        s,
        "=" | "=="
            | "!="
            | "<"
            | ">"
            | "-eq"
            | "-ne"
            | "-gt"
            | "-ge"
            | "-lt"
            | "-le"
            | "-nt"
            | "-ot"
            | "-ef"
    )
}

fn parse_int(s: &str) -> Result<i128, String> {
    s.trim()
        .parse::<i128>()
        .map_err(|_| format!("{s}: bad number"))
}

fn eval_unary(op: &str, arg: &OsString) -> Result<bool, String> {
    let s = arg.to_string_lossy();
    let p = Path::new(arg);
    match op {
        "-z" => Ok(arg.is_empty()),
        "-n" => Ok(!arg.is_empty()),
        "-t" => {
            let fd: i32 = parse_int(&s)? as i32;
            Ok(unsafe { libc::isatty(fd) != 0 })
        }
        "-e" => Ok(fs::metadata(p).is_ok()),
        "-f" => Ok(fs::metadata(p).is_ok_and(|m| m.is_file())),
        "-d" => Ok(fs::metadata(p).is_ok_and(|m| m.is_dir())),
        "-L" | "-h" => Ok(fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink())),
        "-s" => Ok(fs::metadata(p).is_ok_and(|m| m.len() > 0)),
        "-b" => Ok(fs::metadata(p).is_ok_and(|m| m.file_type().is_block_device())),
        "-c" => Ok(fs::metadata(p).is_ok_and(|m| m.file_type().is_char_device())),
        "-p" => Ok(fs::metadata(p).is_ok_and(|m| m.file_type().is_fifo())),
        "-S" => Ok(fs::metadata(p).is_ok_and(|m| m.file_type().is_socket())),
        "-u" => Ok(fs::metadata(p).is_ok_and(|m| (m.mode() & 0o4000) != 0)),
        "-g" => Ok(fs::metadata(p).is_ok_and(|m| (m.mode() & 0o2000) != 0)),
        "-k" => Ok(fs::metadata(p).is_ok_and(|m| (m.mode() & 0o1000) != 0)),
        "-O" => Ok(fs::metadata(p).is_ok_and(|m| m.uid() == unsafe { libc::geteuid() })),
        "-G" => Ok(fs::metadata(p).is_ok_and(|m| m.gid() == unsafe { libc::getegid() })),
        "-r" | "-w" | "-x" => {
            let mode = match op {
                "-r" => libc::R_OK,
                "-w" => libc::W_OK,
                _ => libc::X_OK,
            };
            let Ok(c) = CString::new(arg.as_bytes()) else {
                return Ok(false);
            };
            Ok(unsafe { libc::access(c.as_ptr(), mode) == 0 })
        }
        _ => Err(format!("{op}: unknown operator")),
    }
}

fn eval_binary(lhs: &OsString, op: &str, rhs: &OsString) -> Result<bool, String> {
    match op {
        "=" | "==" => Ok(lhs == rhs),
        "!=" => Ok(lhs != rhs),
        "<" => Ok(lhs.as_bytes() < rhs.as_bytes()),
        ">" => Ok(lhs.as_bytes() > rhs.as_bytes()),
        "-eq" | "-ne" | "-gt" | "-ge" | "-lt" | "-le" => {
            let a = parse_int(&lhs.to_string_lossy())?;
            let b = parse_int(&rhs.to_string_lossy())?;
            Ok(match op {
                "-eq" => a == b,
                "-ne" => a != b,
                "-gt" => a > b,
                "-ge" => a >= b,
                "-lt" => a < b,
                "-le" => a <= b,
                _ => unreachable!(),
            })
        }
        "-nt" | "-ot" => {
            let m1 = fs::metadata(Path::new(lhs));
            let m2 = fs::metadata(Path::new(rhs));
            match (m1, m2) {
                (Ok(a), Ok(b)) => {
                    let t1 = (a.mtime(), a.mtime_nsec());
                    let t2 = (b.mtime(), b.mtime_nsec());
                    Ok(if op == "-nt" { t1 > t2 } else { t1 < t2 })
                }
                (Ok(_), Err(_)) => Ok(op == "-nt"),
                (Err(_), Ok(_)) => Ok(op == "-ot"),
                (Err(_), Err(_)) => Ok(false),
            }
        }
        "-ef" => {
            let Ok(a) = fs::metadata(Path::new(lhs)) else {
                return Ok(false);
            };
            let Ok(b) = fs::metadata(Path::new(rhs)) else {
                return Ok(false);
            };
            Ok(a.dev() == b.dev() && a.ino() == b.ino())
        }
        _ => Err(format!("{op}: unknown operator")),
    }
}

struct Parser<'a> {
    args: &'a [OsString],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&'a OsString> {
        self.args.get(self.pos)
    }

    fn peek_str(&self) -> Option<String> {
        self.peek().map(|s| s.to_string_lossy().into_owned())
    }

    fn peek_at_str(&self, offset: usize) -> Option<String> {
        self.args
            .get(self.pos + offset)
            .map(|s| s.to_string_lossy().into_owned())
    }

    fn next(&mut self) -> Option<&'a OsString> {
        let v = self.args.get(self.pos)?;
        self.pos += 1;
        Some(v)
    }

    fn parse_or(&mut self) -> Result<bool, String> {
        let mut val = self.parse_and()?;
        while self.peek_str().as_deref() == Some("-o") {
            self.next();
            let rhs = self.parse_and()?;
            val = val || rhs;
        }
        Ok(val)
    }

    fn parse_and(&mut self) -> Result<bool, String> {
        let mut val = self.parse_not()?;
        while self.peek_str().as_deref() == Some("-a") {
            self.next();
            let rhs = self.parse_not()?;
            val = val && rhs;
        }
        Ok(val)
    }

    fn parse_not(&mut self) -> Result<bool, String> {
        if self.peek_str().as_deref() == Some("!") && self.pos + 1 < self.args.len() {
            // If next token is a binary operator (e.g. `! = foo`), treat `!` as operand
            if let Some(op) = self.peek_at_str(1) {
                if is_binary_op(&op) && self.pos + 2 < self.args.len() {
                    return self.parse_primary();
                }
            }
            self.next();
            return Ok(!self.parse_not()?);
        }
        self.parse_primary()
    }

    fn parse_primary(&mut self) -> Result<bool, String> {
        let Some(first) = self.peek() else {
            return Err("argument expected".to_string());
        };
        let first_s = first.to_string_lossy();

        // Parenthesized expression
        if first_s == "(" {
            // Check if `(` is LHS of a binary operator like `( = (`
            if let Some(op) = self.peek_at_str(1) {
                if is_binary_op(&op) && self.pos + 2 < self.args.len() {
                    let lhs = self.next().unwrap();
                    let _ = self.next().unwrap();
                    let rhs = self.next().unwrap();
                    return eval_binary(lhs, &op, rhs);
                }
            }
            self.next();
            let val = self.parse_or()?;
            if self.peek_str().as_deref() != Some(")") {
                return Err("closing paren expected".to_string());
            }
            self.next();
            return Ok(val);
        }

        // Binary operator check: operand BINOP operand
        if let Some(op) = self.peek_at_str(1) {
            if is_binary_op(&op) && self.pos + 2 < self.args.len() {
                let lhs = self.next().unwrap();
                let _ = self.next().unwrap();
                let rhs = self.next().unwrap();
                return eval_binary(lhs, &op, rhs);
            }
        }

        // Unary operator check
        if is_unary_op(&first_s) && self.pos + 1 < self.args.len() {
            let op = first_s.into_owned();
            self.next();
            let operand = self.next().unwrap();
            return eval_unary(&op, operand);
        }

        // Plain string operand: true if non-empty
        let operand = self.next().unwrap();
        Ok(!operand.is_empty())
    }
}

fn eval_expr(args: &[OsString]) -> Result<bool, String> {
    match args.len() {
        0 => Ok(false),
        1 => Ok(!args[0].is_empty()),
        2 => {
            let s0 = args[0].to_string_lossy();
            if s0 == "!" {
                Ok(args[1].is_empty())
            } else if is_unary_op(&s0) {
                eval_unary(&s0, &args[1])
            } else {
                Err(format!("{s0}: unexpected operator"))
            }
        }
        3 => {
            let s0 = args[0].to_string_lossy();
            let s1 = args[1].to_string_lossy();
            let s2 = args[2].to_string_lossy();
            if is_binary_op(&s1) {
                eval_binary(&args[0], &s1, &args[2])
            } else if s0 == "!" {
                Ok(!eval_expr(&args[1..])?)
            } else if s0 == "(" && s2 == ")" {
                Ok(!args[1].is_empty())
            } else if s1 == "-a" {
                Ok(!args[0].is_empty() && !args[2].is_empty())
            } else if s1 == "-o" {
                Ok(!args[0].is_empty() || !args[2].is_empty())
            } else {
                Err(format!("{s1}: unexpected operator"))
            }
        }
        4 => {
            let s0 = args[0].to_string_lossy();
            let s3 = args[3].to_string_lossy();
            if s0 == "!" {
                Ok(!eval_expr(&args[1..])?)
            } else if s0 == "(" && s3 == ")" {
                eval_expr(&args[1..3])
            } else {
                let mut p = Parser { args, pos: 0 };
                let val = p.parse_or()?;
                if p.pos < args.len() {
                    return Err(format!("{}: unexpected operator", args[p.pos].to_string_lossy()));
                }
                Ok(val)
            }
        }
        _ => {
            let mut p = Parser { args, pos: 0 };
            let val = p.parse_or()?;
            if p.pos < args.len() {
                return Err(format!("{}: unexpected operator", args[p.pos].to_string_lossy()));
            }
            Ok(val)
        }
    }
}

pub fn run(args: &[OsString]) -> CmdResult {
    match eval_expr(args) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(msg) => {
            eprintln!("test: {msg}");
            ExitCode::from(2)
        }
    }
}

pub fn run_bracket(args: &[OsString]) -> CmdResult {
    if args.last().and_then(|s| s.to_str()) != Some("]") {
        eprintln!("[: missing ]");
        return ExitCode::from(2);
    }
    match eval_expr(&args[..args.len() - 1]) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(msg) => {
            eprintln!("[: {msg}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(v: &[&str]) -> Vec<OsString> {
        v.iter().map(OsString::from).collect()
    }

    #[test]
    fn evaluates_strings_ints_and_logic() {
        assert_eq!(eval_expr(&os(&[])), Ok(false));
        assert_eq!(eval_expr(&os(&["hello"])), Ok(true));
        assert_eq!(eval_expr(&os(&[""])), Ok(false));
        assert_eq!(eval_expr(&os(&["-z", ""])), Ok(true));
        assert_eq!(eval_expr(&os(&["-n", "x"])), Ok(true));
        assert_eq!(eval_expr(&os(&["a", "=", "a"])), Ok(true));
        assert_eq!(eval_expr(&os(&["10", "-gt", "2"])), Ok(true));
        assert_eq!(eval_expr(&os(&["(", "1", "-eq", "1", ")", "-a", "!", "(", "2", "-eq", "3", ")"])), Ok(true));
    }
}
