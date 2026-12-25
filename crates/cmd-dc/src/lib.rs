pub mod bigdec;

use std::cmp::Ordering;
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::io::{self, BufRead, Read, Write};
use std::process::ExitCode;

use bigdec::BigDec;

#[derive(Debug, Clone)]
enum Val {
    Num(BigDec),
    Str(String),
}

impl Val {
    fn as_num(&self) -> Result<&BigDec, String> {
        match self {
            Val::Num(n) => Ok(n),
            Val::Str(_) => Err("non-numeric value".to_string()),
        }
    }
}

struct DcState {
    stack: Vec<Val>,
    registers: HashMap<char, Vec<Val>>,
    arrays: HashMap<char, HashMap<i64, Val>>,
    scale: usize,
    ibase: u32,
    obase: u32,
    quit_levels: usize,
}

impl DcState {
    fn new() -> Self {
        Self {
            stack: Vec::new(),
            registers: HashMap::new(),
            arrays: HashMap::new(),
            scale: 0,
            ibase: 10,
            obase: 10,
            quit_levels: 0,
        }
    }

    fn pop(&mut self) -> Result<Val, String> {
        self.stack
            .pop()
            .ok_or_else(|| "stack empty".to_string())
    }

    fn pop_num(&mut self) -> Result<BigDec, String> {
        match self.pop()? {
            Val::Num(n) => Ok(n),
            Val::Str(_) => Err("non-numeric value".to_string()),
        }
    }

    fn format_val(&self, v: &Val) -> String {
        match v {
            Val::Num(n) => n.format_in_base(self.obase),
            Val::Str(s) => s.clone(),
        }
    }

    fn exec<W: Write>(&mut self, src: &str, out: &mut W) -> Result<(), String> {
        let chars: Vec<char> = src.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            if self.quit_levels > 0 {
                return Ok(());
            }
            let ch = chars[i];
            if ch.is_ascii_whitespace() {
                i += 1;
                continue;
            }
            if ch == '#' {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
                continue;
            }

            // Number literal: optional '_', digits 0-9 / A-F, optional '.'
            if ch == '_' || ch.is_ascii_digit() || matches!(ch, 'A'..='F') || ch == '.' {
                let start = i;
                if ch == '_' {
                    i += 1;
                }
                let mut seen_dot = false;
                while i < chars.len() {
                    let c = chars[i];
                    if c.is_ascii_digit() || matches!(c, 'A'..='F') {
                        i += 1;
                    } else if c == '.' && !seen_dot {
                        seen_dot = true;
                        i += 1;
                    } else {
                        break;
                    }
                }
                let token: String = chars[start..i].iter().collect();
                let num = BigDec::parse_in_base(&token, self.ibase)?;
                self.stack.push(Val::Num(num));
                continue;
            }

            // String literal [...] with nesting
            if ch == '[' {
                i += 1;
                let mut depth = 1usize;
                let mut s = String::new();
                while i < chars.len() && depth > 0 {
                    let c = chars[i];
                    i += 1;
                    if c == '[' {
                        depth += 1;
                        s.push(c);
                    } else if c == ']' {
                        depth -= 1;
                        if depth > 0 {
                            s.push(c);
                        }
                    } else {
                        s.push(c);
                    }
                }
                self.stack.push(Val::Str(s));
                continue;
            }

            i += 1;
            match ch {
                '+' => {
                    let b = self.pop_num()?;
                    let a = self.pop_num()?;
                    self.stack.push(Val::Num(a.add(&b)));
                }
                '-' => {
                    let b = self.pop_num()?;
                    let a = self.pop_num()?;
                    self.stack.push(Val::Num(a.sub(&b)));
                }
                '*' => {
                    let b = self.pop_num()?;
                    let a = self.pop_num()?;
                    self.stack.push(Val::Num(a.mul(&b, self.scale)));
                }
                '/' => {
                    let b = self.pop_num()?;
                    let a = self.pop_num()?;
                    self.stack.push(Val::Num(a.div(&b, self.scale)?));
                }
                '%' => {
                    let b = self.pop_num()?;
                    let a = self.pop_num()?;
                    self.stack.push(Val::Num(a.rem(&b, self.scale)?));
                }
                '~' => {
                    let b = self.pop_num()?;
                    let a = self.pop_num()?;
                    let q = a.div(&b, self.scale)?;
                    let r = a.rem(&b, self.scale)?;
                    self.stack.push(Val::Num(q));
                    self.stack.push(Val::Num(r));
                }
                '^' => {
                    let exp = self.pop_num()?;
                    let base = self.pop_num()?;
                    self.stack.push(Val::Num(base.pow(&exp, self.scale)?));
                }
                'v' => {
                    let a = self.pop_num()?;
                    self.stack.push(Val::Num(a.sqrt(self.scale)?));
                }
                '|' => {
                    let modulus = self.pop_num()?;
                    let exp = self.pop_num()?;
                    let base = self.pop_num()?;
                    let p = base.pow(&exp, 0)?;
                    let r = p.rem(&modulus, 0)?;
                    self.stack.push(Val::Num(r));
                }
                'p' => {
                    let top = self
                        .stack
                        .last()
                        .ok_or_else(|| "stack empty".to_string())?;
                    writeln!(out, "{}", self.format_val(top)).map_err(|e| e.to_string())?;
                }
                'n' => {
                    let top = self.pop()?;
                    write!(out, "{}", self.format_val(&top)).map_err(|e| e.to_string())?;
                }
                'P' => {
                    let top = self.pop()?;
                    match top {
                        Val::Str(s) => write!(out, "{s}").map_err(|e| e.to_string())?,
                        Val::Num(n) => {
                            let v = n.to_i64_trunc().unwrap_or(0);
                            if (0..=255).contains(&v) {
                                out.write_all(&[v as u8]).map_err(|e| e.to_string())?;
                            } else {
                                write!(out, "{}", n.format_in_base(self.obase))
                                    .map_err(|e| e.to_string())?;
                            }
                        }
                    }
                }
                'f' => {
                    for v in self.stack.iter().rev() {
                        writeln!(out, "{}", self.format_val(v)).map_err(|e| e.to_string())?;
                    }
                }
                'c' => {
                    self.stack.clear();
                }
                'd' => {
                    let top = self
                        .stack
                        .last()
                        .ok_or_else(|| "stack empty".to_string())?
                        .clone();
                    self.stack.push(top);
                }
                'r' => {
                    let len = self.stack.len();
                    if len < 2 {
                        return Err("stack empty".to_string());
                    }
                    self.stack.swap(len - 1, len - 2);
                }
                'R' => {
                    self.pop()?;
                }
                'z' => {
                    self.stack
                        .push(Val::Num(BigDec::from_i64(self.stack.len() as i64)));
                }
                'Z' => {
                    let top = self.pop()?;
                    let len = match top {
                        Val::Num(n) => n.digit_length(),
                        Val::Str(s) => s.len(),
                    };
                    self.stack.push(Val::Num(BigDec::from_i64(len as i64)));
                }
                'X' => {
                    let top = self.pop()?;
                    let sc = match top {
                        Val::Num(n) => n.scale,
                        Val::Str(_) => 0,
                    };
                    self.stack.push(Val::Num(BigDec::from_i64(sc as i64)));
                }
                'k' => {
                    let n = self.pop_num()?;
                    let v = n.to_i64_trunc().unwrap_or(-1);
                    if v < 0 {
                        return Err("scale must be a nonnegative number".to_string());
                    }
                    self.scale = v as usize;
                }
                'K' => {
                    self.stack
                        .push(Val::Num(BigDec::from_i64(self.scale as i64)));
                }
                'i' => {
                    let n = self.pop_num()?;
                    let v = n.to_i64_trunc().unwrap_or(0);
                    if !(2..=16).contains(&v) {
                        return Err("input base must be between 2 and 16".to_string());
                    }
                    self.ibase = v as u32;
                }
                'I' => {
                    self.stack
                        .push(Val::Num(BigDec::from_i64(self.ibase as i64)));
                }
                'o' => {
                    let n = self.pop_num()?;
                    let v = n.to_i64_trunc().unwrap_or(0);
                    if v < 2 {
                        return Err("output base must be at least 2".to_string());
                    }
                    self.obase = v as u32;
                }
                'O' => {
                    self.stack
                        .push(Val::Num(BigDec::from_i64(self.obase as i64)));
                }
                's' => {
                    let reg = *chars.get(i).ok_or_else(|| "missing register name".to_string())?;
                    i += 1;
                    let val = self.pop()?;
                    let entry = self.registers.entry(reg).or_default();
                    if entry.is_empty() {
                        entry.push(val);
                    } else {
                        *entry.last_mut().unwrap() = val;
                    }
                }
                'l' => {
                    let reg = *chars.get(i).ok_or_else(|| "missing register name".to_string())?;
                    i += 1;
                    let val = self
                        .registers
                        .get(&reg)
                        .and_then(|v| v.last())
                        .cloned()
                        .unwrap_or_else(|| Val::Num(BigDec::zero()));
                    self.stack.push(val);
                }
                'S' => {
                    let reg = *chars.get(i).ok_or_else(|| "missing register name".to_string())?;
                    i += 1;
                    let val = self.pop()?;
                    self.registers.entry(reg).or_default().push(val);
                }
                'L' => {
                    let reg = *chars.get(i).ok_or_else(|| "missing register name".to_string())?;
                    i += 1;
                    let val = self
                        .registers
                        .get_mut(&reg)
                        .and_then(|v| v.pop())
                        .ok_or_else(|| format!("register `{reg}' is empty"))?;
                    self.stack.push(val);
                }
                ':' => {
                    let reg = *chars.get(i).ok_or_else(|| "missing array name".to_string())?;
                    i += 1;
                    let idx = self.pop_num()?.to_i64_trunc().unwrap_or(0);
                    let val = self.pop()?;
                    self.arrays.entry(reg).or_default().insert(idx, val);
                }
                ';' => {
                    let reg = *chars.get(i).ok_or_else(|| "missing array name".to_string())?;
                    i += 1;
                    let idx = self.pop_num()?.to_i64_trunc().unwrap_or(0);
                    let val = self
                        .arrays
                        .get(&reg)
                        .and_then(|m| m.get(&idx))
                        .cloned()
                        .unwrap_or_else(|| Val::Num(BigDec::zero()));
                    self.stack.push(val);
                }
                'x' => {
                    let top = self.pop()?;
                    match top {
                        Val::Str(macro_src) => {
                            self.exec(&macro_src, out)?;
                            if self.quit_levels > 0 {
                                self.quit_levels -= 1;
                            }
                        }
                        Val::Num(n) => self.stack.push(Val::Num(n)),
                    }
                }
                '=' | '>' | '<' | '!' => {
                    let (negated, op) = if ch == '!' {
                        let next = *chars
                            .get(i)
                            .ok_or_else(|| "incomplete conditional".to_string())?;
                        i += 1;
                        if !matches!(next, '=' | '>' | '<') {
                            return Err(format!("unsupported command `!{next}'"));
                        }
                        (true, next)
                    } else {
                        (false, ch)
                    };
                    let reg = *chars.get(i).ok_or_else(|| "missing register name".to_string())?;
                    i += 1;
                    let top = self.pop()?;
                    let second = self.pop()?;
                    let ord = top.as_num()?.cmp_val(second.as_num()?);
                    let cond = match op {
                        '=' => ord == Ordering::Equal,
                        '>' => ord == Ordering::Greater,
                        '<' => ord == Ordering::Less,
                        _ => false,
                    };
                    let fire = if negated { !cond } else { cond };
                    if fire {
                        if let Some(Val::Str(macro_src)) =
                            self.registers.get(&reg).and_then(|v| v.last()).cloned()
                        {
                            self.exec(&macro_src, out)?;
                            if self.quit_levels > 0 {
                                self.quit_levels -= 1;
                            }
                        }
                    }
                }
                '?' => {
                    let mut line = String::new();
                    let stdin = io::stdin();
                    let _ = stdin.lock().read_line(&mut line);
                    self.exec(&line, out)?;
                }
                'q' => {
                    self.quit_levels = 2;
                    return Ok(());
                }
                'Q' => {
                    let n = self.pop_num()?.to_i64_trunc().unwrap_or(1);
                    if n > 0 {
                        self.quit_levels = n as usize;
                        return Ok(());
                    }
                }
                other => {
                    return Err(format!("`{other}' ({:#x}) unimplemented", other as u32));
                }
            }
        }
        Ok(())
    }
}

fn print_usage() {
    eprintln!("usage: dc [-x] [-e expression] [-f file] [file ...]");
}

pub fn run(args: &[OsString]) -> ExitCode {
    enum Input {
        Expr(String),
        File(String),
    }

    let mut inputs: Vec<Input> = Vec::new();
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
            if s == "--help" || s == "-h" {
                print_usage();
                return ExitCode::SUCCESS;
            }
            let bytes = s.as_bytes();
            let mut j = 1;
            while j < bytes.len() {
                match bytes[j] {
                    b'x' => {}
                    b'e' => {
                        let expr = if j + 1 < bytes.len() {
                            s[j + 1..].to_string()
                        } else {
                            i += 1;
                            if i >= args.len() {
                                eprintln!("dc: option requires an argument -- e");
                                return ExitCode::FAILURE;
                            }
                            args[i].to_string_lossy().into_owned()
                        };
                        inputs.push(Input::Expr(expr));
                        break;
                    }
                    b'f' => {
                        let file = if j + 1 < bytes.len() {
                            s[j + 1..].to_string()
                        } else {
                            i += 1;
                            if i >= args.len() {
                                eprintln!("dc: option requires an argument -- f");
                                return ExitCode::FAILURE;
                            }
                            args[i].to_string_lossy().into_owned()
                        };
                        inputs.push(Input::File(file));
                        break;
                    }
                    other => {
                        eprintln!("dc: illegal option -- {}", other as char);
                        print_usage();
                        return ExitCode::FAILURE;
                    }
                }
                j += 1;
            }
            i += 1;
            continue;
        }
        inputs.push(Input::File(s.into_owned()));
        i += 1;
    }

    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());
    let mut state = DcState::new();
    let mut had_err = false;

    if inputs.is_empty() {
        let _ = robust_core::enter_sandbox();
        let mut src = String::new();
        if let Err(e) = io::stdin().read_to_string(&mut src) {
            eprintln!("dc: stdin: {e}");
            return ExitCode::FAILURE;
        }
        if let Err(e) = state.exec(&src, &mut out) {
            eprintln!("dc: {e}");
            had_err = true;
        }
    } else {
        for inp in inputs {
            if state.quit_levels > 0 {
                break;
            }
            let src = match inp {
                Input::Expr(e) => e,
                Input::File(path) => match fs::read_to_string(&path) {
                    Ok(c) => c,
                    Err(e) => {
                        eprintln!("dc: {path}: {e}");
                        had_err = true;
                        continue;
                    }
                },
            };
            if let Err(e) = state.exec(&src, &mut out) {
                eprintln!("dc: {e}");
                had_err = true;
            }
        }
    }

    let _ = out.flush();
    if had_err {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval_dc(src: &str) -> String {
        let mut state = DcState::new();
        let mut buf = Vec::new();
        state.exec(src, &mut buf).unwrap();
        String::from_utf8(buf).unwrap()
    }

    #[test]
    fn basic_rpn() {
        assert_eq!(eval_dc("3 4 + p"), "7\n");
        assert_eq!(eval_dc("10 k 2 v p"), "1.4142135623\n");
        assert_eq!(eval_dc("16 o 255 p"), "FF\n");
    }

    #[test]
    fn registers_and_macros() {
        assert_eq!(eval_dc("5 sa la la * p"), "25\n");
        assert_eq!(eval_dc("[2 *] sm 21 lm x p"), "42\n");
        assert_eq!(eval_dc("[99 p] sm 5 5 =m"), "99\n");
    }
}
