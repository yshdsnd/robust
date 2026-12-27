use std::ffi::OsString;
use std::process::ExitCode;

use regex::Regex;
use robust_core::{CmdResult, bre_to_ere};

#[derive(Debug, Clone, PartialEq, Eq)]
enum Val {
    Int(i64),
    Str(String),
}

impl Val {
    fn is_zero_or_empty(&self) -> bool {
        match self {
            Val::Int(n) => *n == 0,
            Val::Str(s) => s.is_empty() || s.parse::<i64>() == Ok(0),
        }
    }

    fn as_int(&self) -> Result<i64, String> {
        match self {
            Val::Int(n) => Ok(*n),
            Val::Str(s) => s
                .parse::<i64>()
                .map_err(|_| "not a decimal number within range".to_string()),
        }
    }

    fn as_str(&self) -> String {
        match self {
            Val::Int(n) => n.to_string(),
            Val::Str(s) => s.clone(),
        }
    }
}

struct Parser<'a> {
    tokens: &'a [String],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&'a str> {
        self.tokens.get(self.pos).map(String::as_str)
    }

    fn next(&mut self) -> Option<&'a str> {
        let s = self.tokens.get(self.pos).map(String::as_str)?;
        self.pos += 1;
        Some(s)
    }

    fn parse_or(&mut self) -> Result<Val, String> {
        let mut lhs = self.parse_and()?;
        while self.peek() == Some("|") {
            self.next();
            let rhs = self.parse_and()?;
            if lhs.is_zero_or_empty() {
                lhs = if rhs.is_zero_or_empty() {
                    Val::Int(0)
                } else {
                    rhs
                };
            }
        }
        Ok(lhs)
    }

    fn parse_and(&mut self) -> Result<Val, String> {
        let mut lhs = self.parse_rel()?;
        while self.peek() == Some("&") {
            self.next();
            let rhs = self.parse_rel()?;
            if lhs.is_zero_or_empty() || rhs.is_zero_or_empty() {
                lhs = Val::Int(0);
            }
        }
        Ok(lhs)
    }

    fn parse_rel(&mut self) -> Result<Val, String> {
        let mut lhs = self.parse_add()?;
        while let Some(op @ ("=" | "!=" | "<" | "<=" | ">" | ">=")) = self.peek() {
            self.next();
            let rhs = self.parse_add()?;
            let cmp = match (lhs.as_int(), rhs.as_int()) {
                (Ok(a), Ok(b)) => a.cmp(&b),
                _ => lhs.as_str().cmp(&rhs.as_str()),
            };
            let res = match op {
                "=" => cmp.is_eq(),
                "!=" => cmp.is_ne(),
                "<" => cmp.is_lt(),
                "<=" => cmp.is_le(),
                ">" => cmp.is_gt(),
                ">=" => cmp.is_ge(),
                _ => unreachable!(),
            };
            lhs = Val::Int(i64::from(res));
        }
        Ok(lhs)
    }

    fn parse_add(&mut self) -> Result<Val, String> {
        let mut lhs = self.parse_mul()?;
        while let Some(op @ ("+" | "-")) = self.peek() {
            self.next();
            let rhs = self.parse_mul()?;
            let a = lhs.as_int()?;
            let b = rhs.as_int()?;
            let res = if op == "+" {
                a.checked_add(b).ok_or("overflow")?
            } else {
                a.checked_sub(b).ok_or("overflow")?
            };
            lhs = Val::Int(res);
        }
        Ok(lhs)
    }

    fn parse_mul(&mut self) -> Result<Val, String> {
        let mut lhs = self.parse_match()?;
        while let Some(op @ ("*" | "/" | "%")) = self.peek() {
            self.next();
            let rhs = self.parse_match()?;
            let a = lhs.as_int()?;
            let b = rhs.as_int()?;
            let res = match op {
                "*" => a.checked_mul(b).ok_or("overflow")?,
                "/" => {
                    if b == 0 {
                        return Err("division by zero".to_string());
                    }
                    a.checked_div(b).ok_or("overflow")?
                }
                "%" => {
                    if b == 0 {
                        return Err("division by zero".to_string());
                    }
                    a.checked_rem(b).ok_or("overflow")?
                }
                _ => unreachable!(),
            };
            lhs = Val::Int(res);
        }
        Ok(lhs)
    }

    fn parse_match(&mut self) -> Result<Val, String> {
        let mut lhs = self.parse_primary()?;
        while self.peek() == Some(":") {
            self.next();
            let rhs = self.parse_primary()?;
            let text = lhs.as_str();
            let pat = rhs.as_str();
            let ere = bre_to_ere(&pat);
            let anchored = format!("^(?:{ere})");
            let re = Regex::new(&anchored).map_err(|e| format!("regex error: {e}"))?;
            let has_group = re.captures_len() > 1;
            if let Some(caps) = re.captures(&text) {
                if has_group {
                    lhs = Val::Str(
                        caps.get(1)
                            .map(|m| m.as_str().to_string())
                            .unwrap_or_default(),
                    );
                } else {
                    lhs = Val::Int(caps.get(0).map(|m| m.as_str().chars().count()).unwrap_or(0) as i64);
                }
            } else if has_group {
                lhs = Val::Str(String::new());
            } else {
                lhs = Val::Int(0);
            }
        }
        Ok(lhs)
    }

    fn parse_primary(&mut self) -> Result<Val, String> {
        let Some(tok) = self.next() else {
            return Err("syntax error".to_string());
        };
        if tok == "(" {
            let val = self.parse_or()?;
            if self.next() != Some(")") {
                return Err("syntax error".to_string());
            }
            return Ok(val);
        }
        if matches!(
            tok,
            ")" | "|" | "&" | "=" | "!=" | "<" | "<=" | ">" | ">=" | "+" | "-" | "*" | "/" | "%" | ":"
        ) {
            return Err("syntax error".to_string());
        }
        if let Ok(n) = tok.parse::<i64>() {
            Ok(Val::Int(n))
        } else {
            Ok(Val::Str(tok.to_string()))
        }
    }
}

pub fn run(args: &[OsString]) -> CmdResult {
    let mut start = 0;
    while start < args.len() {
        let s = args[start].to_string_lossy();
        if s == "--" {
            start += 1;
            break;
        }
        if s == "-e" {
            start += 1;
            continue;
        }
        if s.starts_with('-') && s.len() > 1 && !s[1..].bytes().all(|b| b.is_ascii_digit()) {
            eprintln!("expr: illegal option -- {}", s.chars().nth(1).unwrap_or('?'));
            eprintln!("expr: usage: expr [-e] expression");
            return ExitCode::from(2);
        }
        break;
    }

    let tokens: Vec<String> = args[start..]
        .iter()
        .map(|s| s.to_string_lossy().into_owned())
        .collect();

    if tokens.is_empty() {
        eprintln!("expr: syntax error");
        return ExitCode::from(2);
    }

    let mut parser = Parser {
        tokens: &tokens,
        pos: 0,
    };

    match parser.parse_or() {
        Ok(val) => {
            if parser.pos < tokens.len() {
                eprintln!("expr: syntax error");
                return ExitCode::from(2);
            }
            println!("{}", val.as_str());
            if val.is_zero_or_empty() {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            }
        }
        Err(msg) => {
            eprintln!("expr: {msg}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval(v: &[&str]) -> Result<Val, String> {
        let tokens: Vec<String> = v.iter().map(|s| s.to_string()).collect();
        let mut p = Parser {
            tokens: &tokens,
            pos: 0,
        };
        let res = p.parse_or()?;
        assert_eq!(p.pos, tokens.len());
        Ok(res)
    }

    #[test]
    fn evaluates_arithmetic_and_regex() {
        assert_eq!(eval(&["2", "+", "3", "*", "4"]), Ok(Val::Int(14)));
        assert_eq!(eval(&["(", "2", "+", "3", ")", "*", "4"]), Ok(Val::Int(20)));
        assert_eq!(eval(&["foobar", ":", "foo\\(.*\\)"]), Ok(Val::Str("bar".to_string())));
        assert_eq!(eval(&["foobar", ":", "foo"]), Ok(Val::Int(3)));
        assert_eq!(eval(&["", "|", "fallback"]), Ok(Val::Str("fallback".to_string())));
    }
}
