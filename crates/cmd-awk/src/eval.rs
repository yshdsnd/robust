use std::cmp::Ordering;
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};

use regex::Regex;

use crate::ast::*;

#[derive(Debug, Clone)]
pub enum Value {
    Uninit,
    Num(f64),
    Str(String),
    NumStr(String, f64),
}

impl Value {
    pub fn from_input_str(s: String) -> Self {
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            if let Ok(n) = trimmed.parse::<f64>() {
                if n.is_finite() {
                    return Value::NumStr(s, n);
                }
            }
        }
        Value::Str(s)
    }

    pub fn to_num(&self) -> f64 {
        match self {
            Value::Uninit => 0.0,
            Value::Num(n) | Value::NumStr(_, n) => *n,
            Value::Str(s) => parse_awk_leading_num(s),
        }
    }

    pub fn to_str(&self, convfmt: &str) -> String {
        match self {
            Value::Uninit => String::new(),
            Value::Str(s) | Value::NumStr(s, _) => s.clone(),
            Value::Num(n) => format_awk_num(*n, convfmt),
        }
    }

    pub fn is_truthy(&self) -> bool {
        match self {
            Value::Uninit => false,
            Value::Num(n) => *n != 0.0 && !n.is_nan(),
            Value::Str(s) => !s.is_empty(),
            Value::NumStr(s, n) => !s.is_empty() && *n != 0.0,
        }
    }

    pub fn is_numeric_for_cmp(&self) -> bool {
        matches!(self, Value::Uninit | Value::Num(_) | Value::NumStr(_, _))
    }
}

fn parse_awk_leading_num(s: &str) -> f64 {
    let s = s.trim_start();
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut neg = false;
    if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
        neg = bytes[i] == b'-';
        i += 1;
    }
    let rest = &s[i..];
    // Handle exact inf / infinity / nan (not prefixes like "inform" or "nancy")
    let rest_trim_end = rest.trim_end();
    if rest_trim_end.eq_ignore_ascii_case("inf") || rest_trim_end.eq_ignore_ascii_case("infinity") {
        return if neg { f64::NEG_INFINITY } else { f64::INFINITY };
    }
    if rest_trim_end.eq_ignore_ascii_case("nan") {
        return if neg { -f64::NAN } else { f64::NAN };
    }
    let mut has_digit = false;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        has_digit = true;
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            has_digit = true;
            i += 1;
        }
    }
    if !has_digit {
        return 0.0;
    }
    if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
        let save = i;
        i += 1;
        if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
            i += 1;
        }
        let exp_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == exp_start {
            i = save;
        }
    }
    s[..i].parse::<f64>().unwrap_or(0.0)
}

fn format_hex_float(n: f64, prec: Option<usize>, upper: bool, plus_sign: bool, space_sign: bool, alt_form: bool) -> String {
    let sign = if n.is_sign_negative() {
        "-"
    } else if plus_sign {
        "+"
    } else if space_sign {
        " "
    } else {
        ""
    };
    if n.is_nan() {
        return format!("{sign}{}", if upper { "NAN" } else { "nan" });
    }
    if n.is_infinite() {
        return format!("{sign}{}", if upper { "INF" } else { "inf" });
    }
    let bits = n.to_bits();
    let biased_exp = ((bits >> 52) & 0x7ff) as i32;
    let frac = bits & ((1u64 << 52) - 1);
    let (lead, exp) = if biased_exp == 0 {
        if frac == 0 {
            ('0', 0)
        } else {
            ('0', -1022)
        }
    } else {
        ('1', biased_exp - 1023)
    };
    let mut frac_hex = format!("{:013x}", frac);
    if let Some(p) = prec {
        if p < frac_hex.len() {
            frac_hex.truncate(p);
        } else if p > frac_hex.len() {
            frac_hex.push_str(&"0".repeat(p - frac_hex.len()));
        }
    } else {
        while frac_hex.ends_with('0') {
            frac_hex.pop();
        }
    }
    if upper {
        frac_hex = frac_hex.to_ascii_uppercase();
    }
    let p_ch = if upper { 'P' } else { 'p' };
    let x_pfx = if upper { "0X" } else { "0x" };
    let exp_sign = if exp < 0 { '-' } else { '+' };
    if frac_hex.is_empty() && !alt_form {
        format!("{sign}{x_pfx}{lead}{p_ch}{exp_sign}{}", exp.abs())
    } else {
        format!("{sign}{x_pfx}{lead}.{frac_hex}{p_ch}{exp_sign}{}", exp.abs())
    }
}

pub fn format_awk_num(n: f64, fmt: &str) -> String {
    if n.is_nan() {
        return if n.is_sign_negative() {
            "-nan".to_string()
        } else {
            "+nan".to_string()
        };
    }
    if n.is_infinite() {
        return if n.is_sign_negative() {
            "-inf".to_string()
        } else {
            "+inf".to_string()
        };
    }
    if n == 0.0 {
        return "0".to_string();
    }
    if n.fract() == 0.0 && n.abs() < 9_007_199_254_740_992.0 {
        return format!("{}", n as i64);
    }
    let mut s = format_printf(fmt, &[Value::Num(n)], "%.6g").unwrap_or_default();
    if s.len() > 255 {
        s.truncate(255);
    }
    s
}

pub fn format_printf(fmt: &str, args: &[Value], convfmt: &str) -> Result<String, String> {
    let mut out = String::new();
    let chars: Vec<char> = fmt.chars().collect();
    let mut i = 0;
    let mut arg_idx = 0usize;

    let next_arg = |idx: &mut usize| -> Result<Value, String> {
        if *idx >= args.len() {
            return Err(format!("not enough args in printf({fmt})\n source line number 1"));
        }
        let v = args[*idx].clone();
        *idx += 1;
        Ok(v)
    };

    while i < chars.len() {
        if chars[i] != '%' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        i += 1;
        if i >= chars.len() {
            out.push('%');
            break;
        }
        if chars[i] == '%' {
            out.push('%');
            i += 1;
            continue;
        }

        // Flags
        let mut left_align = false;
        let mut plus_sign = false;
        let mut space_sign = false;
        let mut zero_pad = false;
        let mut alt_form = false;
        while i < chars.len() {
            match chars[i] {
                '-' => left_align = true,
                '+' => plus_sign = true,
                ' ' => space_sign = true,
                '0' => zero_pad = true,
                '#' => alt_form = true,
                _ => break,
            }
            i += 1;
        }

        // Width
        let mut width: Option<usize> = None;
        if i < chars.len() && chars[i] == '*' {
            let w = next_arg(&mut arg_idx)?.to_num() as isize;
            if w < 0 {
                left_align = true;
                width = Some((-w) as usize);
            } else {
                width = Some(w as usize);
            }
            i += 1;
        } else {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            if i > start {
                let s: String = chars[start..i].iter().collect();
                width = s.parse().ok();
            }
        }

        // Precision
        let mut prec: Option<usize> = None;
        if i < chars.len() && chars[i] == '.' {
            i += 1;
            if i < chars.len() && chars[i] == '*' {
                let p = next_arg(&mut arg_idx)?.to_num() as isize;
                prec = if p >= 0 { Some(p as usize) } else { None };
                i += 1;
            } else {
                let start = i;
                while i < chars.len() && chars[i].is_ascii_digit() {
                    i += 1;
                }
                if i > start {
                    let s: String = chars[start..i].iter().collect();
                    prec = s.parse().ok();
                } else {
                    prec = Some(0);
                }
            }
        }

        // Optional length modifier (l, h, etc.)
        while i < chars.len() && matches!(chars[i], 'l' | 'h' | 'z' | 'j') {
            i += 1;
        }

        if i >= chars.len() {
            break;
        }
        let spec = chars[i];
        i += 1;

        let val = next_arg(&mut arg_idx)?;
        let raw = match spec {
            's' => {
                let mut s = val.to_str(convfmt);
                if let Some(p) = prec {
                    s = s.chars().take(p).collect();
                }
                s
            }
            'd' | 'i' => {
                let n = val.to_num() as i64;
                let neg = n < 0;
                let mut digits = n.unsigned_abs().to_string();
                if let Some(p) = prec {
                    if p == 0 && n == 0 {
                        digits.clear();
                    } else if digits.len() < p {
                        digits = format!("{}{digits}", "0".repeat(p - digits.len()));
                    }
                }
                let sign = if neg {
                    "-"
                } else if plus_sign {
                    "+"
                } else if space_sign {
                    " "
                } else {
                    ""
                };
                format!("{sign}{digits}")
            }
            'u' => {
                let n = val.to_num() as u64;
                let mut digits = n.to_string();
                if let Some(p) = prec {
                    if p == 0 && n == 0 {
                        digits.clear();
                    } else if digits.len() < p {
                        digits = format!("{}{digits}", "0".repeat(p - digits.len()));
                    }
                }
                digits
            }
            'o' => {
                let n = val.to_num() as u64;
                let mut digits = format!("{n:o}");
                if alt_form && !digits.starts_with('0') {
                    digits.insert(0, '0');
                }
                digits
            }
            'x' | 'X' => {
                let n = val.to_num() as u64;
                let digits = if spec == 'x' {
                    format!("{n:x}")
                } else {
                    format!("{n:X}")
                };
                let prefix = if alt_form && n != 0 {
                    if spec == 'x' { "0x" } else { "0X" }
                } else {
                    ""
                };
                format!("{prefix}{digits}")
            }
            'f' | 'F' => {
                let n = val.to_num();
                let p = prec.unwrap_or(6);
                let sign = if n < 0.0 {
                    "-"
                } else if plus_sign {
                    "+"
                } else if space_sign {
                    " "
                } else {
                    ""
                };
                format!("{sign}{:.*}", p, n.abs())
            }
            'e' | 'E' => {
                let n = val.to_num();
                let p = prec.unwrap_or(6);
                let sign = if n < 0.0 {
                    "-"
                } else if plus_sign {
                    "+"
                } else if space_sign {
                    " "
                } else {
                    ""
                };
                let body = if spec == 'e' {
                    format!("{:.*e}", p, n.abs())
                } else {
                    format!("{:.*E}", p, n.abs())
                };
                format!("{sign}{body}")
            }
            'g' | 'G' => {
                let n = val.to_num();
                let p = prec.unwrap_or(6).max(1);
                let abs = n.abs();
                let sign = if n < 0.0 {
                    "-"
                } else if plus_sign {
                    "+"
                } else if space_sign {
                    " "
                } else {
                    ""
                };
                let body = if abs == 0.0 {
                    "0".to_string()
                } else {
                    let exp = abs.log10().floor() as i32;
                    if exp < -4 || exp >= p as i32 {
                        let s = if spec == 'g' {
                            format!("{:.*e}", p - 1, abs)
                        } else {
                            format!("{:.*E}", p - 1, abs)
                        };
                        trim_g_exp(&s, alt_form)
                    } else {
                        let dec_places = (p as i32 - 1 - exp).max(0) as usize;
                        let s = format!("{:.*}", dec_places, abs);
                        if alt_form {
                            s
                        } else if s.contains('.') {
                            s.trim_end_matches('0').trim_end_matches('.').to_string()
                        } else {
                            s
                        }
                    }
                };
                format!("{sign}{body}")
            }
            'a' | 'A' => {
                let n = val.to_num();
                format_hex_float(n, prec, spec == 'A', plus_sign, space_sign, alt_form)
            }
            'c' => match val {
                Value::Num(n) => {
                    let code = n as u32;
                    if (0x80..=0xff).contains(&code) {
                        char::from_u32(0xEF00 + code).unwrap_or('\0').to_string()
                    } else {
                        char::from_u32(code).unwrap_or('\0').to_string()
                    }
                }
                Value::Str(ref s) | Value::NumStr(ref s, _) => {
                    if let Some(ch) = s.chars().next() {
                        ch.to_string()
                    } else {
                        "\0".to_string()
                    }
                }
                Value::Uninit => "\0".to_string(),
            },
            other => format!("%{other}"),
        };

        if let Some(w) = width {
            let char_len = raw.chars().count();
            if char_len < w {
                let pad = w - char_len;
                if left_align {
                    out.push_str(&raw);
                    for _ in 0..pad {
                        out.push(' ');
                    }
                } else if zero_pad
                    && !matches!(spec, 's' | 'c')
                    && !(matches!(spec, 'd' | 'i' | 'u' | 'o' | 'x' | 'X') && prec.is_some())
                {
                    if raw.starts_with('-') || raw.starts_with('+') || raw.starts_with(' ') {
                        let (sign, rest) = raw.split_at(1);
                        out.push_str(sign);
                        for _ in 0..pad {
                            out.push('0');
                        }
                        out.push_str(rest);
                    } else {
                        for _ in 0..pad {
                            out.push('0');
                        }
                        out.push_str(&raw);
                    }
                } else {
                    for _ in 0..pad {
                        out.push(' ');
                    }
                    out.push_str(&raw);
                }
            } else {
                out.push_str(&raw);
            }
        } else {
            out.push_str(&raw);
        }
    }

    Ok(out)
}

fn trim_g_exp(s: &str, alt: bool) -> String {
    if alt {
        return s.to_string();
    }
    if let Some(idx) = s.find(['e', 'E']) {
        let (mant, exp) = s.split_at(idx);
        let mant = if mant.contains('.') {
            mant.trim_end_matches('0').trim_end_matches('.')
        } else {
            mant
        };
        format!("{mant}{exp}")
    } else {
        s.to_string()
    }
}

enum OutTarget {
    File(File),
    Pipe(ChildStdin, Child),
}

impl OutTarget {
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        match self {
            OutTarget::File(f) => f.write_all(bytes),
            OutTarget::Pipe(stdin, _) => stdin.write_all(bytes),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            OutTarget::File(f) => f.flush(),
            OutTarget::Pipe(stdin, _) => stdin.flush(),
        }
    }

    fn close(self) {
        match self {
            OutTarget::File(mut f) => {
                let _ = f.flush();
            }
            OutTarget::Pipe(mut stdin, mut child) => {
                let _ = stdin.flush();
                drop(stdin);
                let _ = child.wait();
            }
        }
    }
}

struct RecordReader {
    reader: Box<dyn BufRead>,
    buf: String,
    cursor: usize,
    eof: bool,
    loaded_all: bool,
}

impl RecordReader {
    fn new(reader: Box<dyn BufRead>) -> Self {
        Self {
            reader,
            buf: String::new(),
            cursor: 0,
            eof: false,
            loaded_all: false,
        }
    }

    fn load_all(&mut self) -> io::Result<()> {
        if self.loaded_all {
            return Ok(());
        }
        let mut raw = Vec::new();
        self.reader.read_to_end(&mut raw)?;
        if !raw.is_empty() {
            self.buf.push_str(&bytes_to_awk_str(&raw));
        }
        self.eof = true;
        self.loaded_all = true;
        Ok(())
    }

    fn next_record(&mut self, rs: &str) -> io::Result<Option<String>> {
        if rs == "\n" {
            if self.cursor < self.buf.len() {
                if let Some(pos) = self.buf[self.cursor..].find('\n') {
                    let rec = self.buf[self.cursor..self.cursor + pos].to_string();
                    self.cursor += pos + 1;
                    return Ok(Some(rec));
                }
                if self.eof {
                    let rec = self.buf[self.cursor..].to_string();
                    self.cursor = self.buf.len();
                    return Ok(Some(rec));
                }
                let mut raw = Vec::new();
                let n = self.reader.read_until(b'\n', &mut raw)?;
                if n == 0 {
                    self.eof = true;
                    let rec = self.buf[self.cursor..].to_string();
                    self.cursor = self.buf.len();
                    return Ok(Some(rec));
                }
                if raw.ends_with(b"\n") {
                    raw.pop();
                }
                let mut rec = self.buf[self.cursor..].to_string();
                self.cursor = self.buf.len();
                rec.push_str(&bytes_to_awk_str(&raw));
                return Ok(Some(rec));
            }
            if self.eof {
                return Ok(None);
            }
            let mut raw = Vec::new();
            let n = self.reader.read_until(b'\n', &mut raw)?;
            if n == 0 {
                self.eof = true;
                return Ok(None);
            }
            if raw.ends_with(b"\n") {
                raw.pop();
            }
            return Ok(Some(bytes_to_awk_str(&raw)));
        }

        if rs.is_empty() {
            // Paragraph mode
            let mut para = String::new();
            let mut raw = Vec::new();
            loop {
                raw.clear();
                let n = self.reader.read_until(b'\n', &mut raw)?;
                if n == 0 {
                    self.eof = true;
                    return Ok(if para.is_empty() { None } else { Some(para) });
                }
                if raw.ends_with(b"\n") {
                    raw.pop();
                    if raw.ends_with(b"\r") {
                        raw.pop();
                    }
                }
                let line = bytes_to_awk_str(&raw);
                if line.is_empty() {
                    if !para.is_empty() {
                        return Ok(Some(para));
                    }
                    continue;
                }
                if !para.is_empty() {
                    para.push('\n');
                }
                para.push_str(&line);
            }
        }

        // Single-char or multi-char/regex RS
        self.load_all()?;
        if self.cursor >= self.buf.len() {
            return Ok(None);
        }

        let char_count = rs.chars().count();
        if char_count == 1 {
            let ch = rs.chars().next().unwrap();
            if let Some(rel) = self.buf[self.cursor..].find(ch) {
                let rec = self.buf[self.cursor..self.cursor + rel].to_string();
                self.cursor += rel + ch.len_utf8();
                Ok(Some(rec))
            } else {
                let rec = self.buf[self.cursor..].to_string();
                self.cursor = self.buf.len();
                Ok(Some(rec))
            }
        } else {
            let re = Regex::new(rs)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
            let mut search_pos = self.cursor;
            let found = loop {
                match re.find_at(&self.buf, search_pos) {
                    Some(m) if m.start() == m.end() => {
                        if search_pos >= self.buf.len() {
                            break None;
                        }
                        let step = self.buf[search_pos..]
                            .chars()
                            .next()
                            .map(|c| c.len_utf8())
                            .unwrap_or(1);
                        search_pos += step;
                    }
                    other => break other,
                }
            };
            if let Some(m) = found {
                let rec = self.buf[self.cursor..m.start()].to_string();
                self.cursor = m.end();
                Ok(Some(rec))
            } else {
                let rec = self.buf[self.cursor..].to_string();
                self.cursor = self.buf.len();
                Ok(Some(rec))
            }
        }
    }
}

enum InTarget {
    File(RecordReader),
    Pipe(RecordReader, Child),
}

impl InTarget {
    fn next_record(&mut self, rs: &str) -> io::Result<Option<String>> {
        match self {
            InTarget::File(r) => r.next_record(rs),
            InTarget::Pipe(r, _) => r.next_record(rs),
        }
    }

    fn close(self) {
        if let InTarget::Pipe(r, mut child) = self {
            drop(r);
            let _ = child.wait();
        }
    }
}

pub enum Flow {
    None,
    Break,
    Continue,
    Next,
    Nextfile,
    Return(Value),
    Exit(i32),
}

pub struct AwkVm {
    pub vars: HashMap<String, Value>,
    pub arrays: HashMap<String, HashMap<String, Value>>,
    pub funcs: HashMap<String, FuncDef>,
    pub record: String,
    pub fields: Vec<String>,
    pub range_active: Vec<bool>,
    pub exit_code: Option<i32>,
    outputs: HashMap<String, OutTarget>,
    inputs: HashMap<String, InTarget>,
    regex_cache: HashMap<String, Regex>,
    rng_state: u64,
    // Active input reader for bare `getline`
    cur_reader: Option<RecordReader>,
    pending_args: Vec<String>,
    pending_idx: usize,
    opened_any_input: bool,
}

impl AwkVm {
    pub fn new(program: &Program, argv: &[String]) -> Self {
        let mut vars = HashMap::new();
        vars.insert("FS".to_string(), Value::Str(" ".to_string()));
        vars.insert("RS".to_string(), Value::Str("\n".to_string()));
        vars.insert("OFS".to_string(), Value::Str(" ".to_string()));
        vars.insert("ORS".to_string(), Value::Str("\n".to_string()));
        vars.insert("OFMT".to_string(), Value::Str("%.6g".to_string()));
        vars.insert("CONVFMT".to_string(), Value::Str("%.6g".to_string()));
        vars.insert("SUBSEP".to_string(), Value::Str("\x1c".to_string()));
        vars.insert("NR".to_string(), Value::Num(0.0));
        vars.insert("FNR".to_string(), Value::Num(0.0));
        vars.insert("NF".to_string(), Value::Num(0.0));
        vars.insert("FILENAME".to_string(), Value::Str(String::new()));
        vars.insert("RSTART".to_string(), Value::Num(0.0));
        vars.insert("RLENGTH".to_string(), Value::Num(-1.0));
        vars.insert("ARGC".to_string(), Value::Num(argv.len() as f64));

        let mut arrays: HashMap<String, HashMap<String, Value>> = HashMap::new();
        let mut argv_map = HashMap::new();
        for (i, a) in argv.iter().enumerate() {
            argv_map.insert(i.to_string(), Value::Str(a.clone()));
        }
        arrays.insert("ARGV".to_string(), argv_map);

        let mut env_map = HashMap::new();
        for (k, v) in std::env::vars() {
            env_map.insert(k, Value::Str(v));
        }
        arrays.insert("ENVIRON".to_string(), env_map);

        let mut funcs = HashMap::new();
        for f in &program.funcs {
            funcs.insert(f.name.clone(), f.clone());
        }

        Self {
            vars,
            arrays,
            funcs,
            record: String::new(),
            fields: Vec::new(),
            range_active: vec![false; program.rules.len()],
            exit_code: None,
            outputs: HashMap::new(),
            inputs: HashMap::new(),
            regex_cache: HashMap::new(),
            rng_state: 1,
            cur_reader: None,
            pending_args: Vec::new(),
            pending_idx: 0,
            opened_any_input: false,
        }
    }

    pub fn close_all(&mut self) {
        for (_, t) in self.outputs.drain() {
            t.close();
        }
        for (_, t) in self.inputs.drain() {
            t.close();
        }
    }

    fn get_str_var(&self, name: &str) -> String {
        let convfmt = self
            .vars
            .get("CONVFMT")
            .map(|v| v.to_str("%.6g"))
            .unwrap_or_else(|| "%.6g".to_string());
        self.vars
            .get(name)
            .map(|v| v.to_str(&convfmt))
            .unwrap_or_default()
    }

    fn convfmt(&self) -> String {
        self.vars
            .get("CONVFMT")
            .map(|v| match v {
                Value::Str(s) | Value::NumStr(s, _) => s.clone(),
                _ => "%.6g".to_string(),
            })
            .unwrap_or_else(|| "%.6g".to_string())
    }

    fn ofmt(&self) -> String {
        self.vars
            .get("OFMT")
            .map(|v| match v {
                Value::Str(s) | Value::NumStr(s, _) => s.clone(),
                _ => "%.6g".to_string(),
            })
            .unwrap_or_else(|| "%.6g".to_string())
    }

    fn get_regex(&mut self, pat: &str) -> Result<Regex, String> {
        if let Some(re) = self.regex_cache.get(pat) {
            return Ok(re.clone());
        }
        let re = Regex::new(pat).map_err(|e| format!("invalid regex `{pat}': {e}"))?;
        self.regex_cache.insert(pat.to_string(), re.clone());
        Ok(re)
    }

    pub fn set_record(&mut self, rec: String) {
        let fs = self.get_str_var("FS");
        self.record = rec;
        self.fields = self.split_by_fs(&self.record.clone(), &fs);
        self.vars
            .insert("NF".to_string(), Value::Num(self.fields.len() as f64));
    }

    fn split_by_fs(&mut self, s: &str, fs: &str) -> Vec<String> {
        if s.is_empty() {
            return Vec::new();
        }
        if fs == " " {
            return s.split_whitespace().map(|p| p.to_string()).collect();
        }
        if fs.is_empty() {
            return s.chars().map(|c| c.to_string()).collect();
        }
        if fs.chars().count() == 1 {
            let delim = fs.chars().next().unwrap();
            return s.split(delim).map(|p| p.to_string()).collect();
        }
        match self.get_regex(fs) {
            Ok(re) => re.split(s).map(|p| p.to_string()).collect(),
            Err(_) => vec![s.to_string()],
        }
    }

    fn rebuild_record(&mut self) {
        let ofs = self.get_str_var("OFS");
        self.record = self.fields.join(&ofs);
        self.vars
            .insert("NF".to_string(), Value::Num(self.fields.len() as f64));
    }

    fn open_next_input(&mut self) -> Result<bool, String> {
        while self.pending_idx < self.pending_args.len() {
            let arg = self.pending_args[self.pending_idx].clone();
            self.pending_idx += 1;
            if let Some((k, v)) = parse_var_assign(&arg) {
                self.vars.insert(k, Value::from_input_str(v));
                continue;
            }
            self.opened_any_input = true;
            self.vars
                .insert("FILENAME".to_string(), Value::Str(arg.clone()));
            self.vars.insert("FNR".to_string(), Value::Num(0.0));
            let reader: Box<dyn BufRead> = if arg == "-" {
                Box::new(BufReader::new(io::stdin()))
            } else {
                let f = File::open(&arg).map_err(|e| format!("cannot open `{arg}': {e}"))?;
                Box::new(BufReader::new(f))
            };
            self.cur_reader = Some(RecordReader::new(reader));
            return Ok(true);
        }
        if !self.opened_any_input {
            self.opened_any_input = true;
            self.vars
                .insert("FILENAME".to_string(), Value::Str(String::new()));
            self.vars.insert("FNR".to_string(), Value::Num(0.0));
            self.cur_reader = Some(RecordReader::new(Box::new(BufReader::new(io::stdin()))));
            return Ok(true);
        }
        Ok(false)
    }

    fn read_next_main_record(&mut self) -> Result<Option<String>, String> {
        loop {
            if self.cur_reader.is_none() && !self.open_next_input()? {
                return Ok(None);
            }
            let rs = self.get_str_var("RS");
            let next_rec = {
                let r = self.cur_reader.as_mut().unwrap();
                r.next_record(&rs).map_err(|e| e.to_string())?
            };
            if let Some(rec) = next_rec {
                let nr = self.vars.get("NR").map(|v| v.to_num()).unwrap_or(0.0) + 1.0;
                let fnr = self.vars.get("FNR").map(|v| v.to_num()).unwrap_or(0.0) + 1.0;
                self.vars.insert("NR".to_string(), Value::Num(nr));
                self.vars.insert("FNR".to_string(), Value::Num(fnr));
                return Ok(Some(rec));
            }
            self.cur_reader = None;
        }
    }

    pub fn run_program<W: Write>(
        &mut self,
        program: &Program,
        input_args: &[String],
        out: &mut W,
    ) -> Result<i32, String> {
        self.pending_args = input_args.to_vec();
        self.pending_idx = 0;
        self.opened_any_input = false;

        // 1. BEGIN rules
        for rule in &program.rules {
            if matches!(rule.pattern, Pattern::Begin) {
                match self.exec_stmts(&rule.action, out)? {
                    Flow::Exit(code) => {
                        self.exit_code = Some(code);
                        break;
                    }
                    _ => {}
                }
            }
        }

        // 2. Main record processing loop (unless exited in BEGIN)
        let has_main_rules = program
            .rules
            .iter()
            .any(|r| !matches!(r.pattern, Pattern::Begin | Pattern::End));
        let has_end_rules = program
            .rules
            .iter()
            .any(|r| matches!(r.pattern, Pattern::End));

        if self.exit_code.is_none() && (has_main_rules || has_end_rules) {
            loop {
                if self.exit_code.is_some() {
                    break;
                }
                let Some(rec) = self.read_next_main_record()? else {
                    break;
                };
                self.set_record(rec);

                for (idx, rule) in program.rules.iter().enumerate() {
                    let matched = match &rule.pattern {
                        Pattern::Begin | Pattern::End => false,
                        Pattern::Always => true,
                        Pattern::Expr(e) => self.eval_pattern_expr(e, out)?,
                        Pattern::Range(start, end) => {
                            if !self.range_active[idx] {
                                if self.eval_pattern_expr(start, out)? {
                                    self.range_active[idx] = true;
                                    if self.eval_pattern_expr(end, out)? {
                                        self.range_active[idx] = false;
                                    }
                                    true
                                } else {
                                    false
                                }
                            } else {
                                if self.eval_pattern_expr(end, out)? {
                                    self.range_active[idx] = false;
                                }
                                true
                            }
                        }
                    };
                    if matched {
                        match self.exec_stmts(&rule.action, out)? {
                            Flow::None => {}
                            Flow::Next => break,
                            Flow::Nextfile => {
                                self.cur_reader = None;
                                break;
                            }
                            Flow::Exit(code) => {
                                self.exit_code = Some(code);
                                self.cur_reader = None;
                                break;
                            }
                            Flow::Break | Flow::Continue | Flow::Return(_) => {}
                        }
                    }
                }
            }
        }

        // 3. END rules
        for rule in &program.rules {
            if matches!(rule.pattern, Pattern::End) {
                if let Flow::Exit(code) = self.exec_stmts(&rule.action, out)? {
                    self.exit_code = Some(code);
                    break;
                }
            }
        }

        self.close_all();
        Ok(self.exit_code.unwrap_or(0))
    }

    fn eval_pattern_expr<W: Write>(&mut self, e: &Expr, out: &mut W) -> Result<bool, String> {
        if let Expr::Regex(pat) = e {
            let re = self.get_regex(pat)?;
            return Ok(re.is_match(&self.record));
        }
        Ok(self.eval_expr(e, out)?.is_truthy())
    }

    fn exec_stmts<W: Write>(&mut self, stmts: &[Stmt], out: &mut W) -> Result<Flow, String> {
        for s in stmts {
            let flow = self.exec_stmt(s, out)?;
            if !matches!(flow, Flow::None) {
                return Ok(flow);
            }
        }
        Ok(Flow::None)
    }

    fn exec_stmt<W: Write>(&mut self, stmt: &Stmt, out: &mut W) -> Result<Flow, String> {
        match stmt {
            Stmt::Empty => Ok(Flow::None),
            Stmt::Block(stmts) => self.exec_stmts(stmts, out),
            Stmt::Expr(e) => {
                let _ = self.eval_expr(e, out)?;
                Ok(Flow::None)
            }
            Stmt::If {
                cond,
                then_b,
                else_b,
            } => {
                if self.eval_expr(cond, out)?.is_truthy() {
                    self.exec_stmt(then_b, out)
                } else if let Some(eb) = else_b {
                    self.exec_stmt(eb, out)
                } else {
                    Ok(Flow::None)
                }
            }
            Stmt::While { cond, body } => {
                while self.eval_expr(cond, out)?.is_truthy() {
                    match self.exec_stmt(body, out)? {
                        Flow::None | Flow::Continue => {}
                        Flow::Break => break,
                        f => return Ok(f),
                    }
                }
                Ok(Flow::None)
            }
            Stmt::DoWhile { body, cond } => {
                loop {
                    match self.exec_stmt(body, out)? {
                        Flow::None | Flow::Continue => {}
                        Flow::Break => break,
                        f => return Ok(f),
                    }
                    if !self.eval_expr(cond, out)?.is_truthy() {
                        break;
                    }
                }
                Ok(Flow::None)
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                if let Some(i) = init {
                    let f = self.exec_stmt(i, out)?;
                    if !matches!(f, Flow::None) {
                        return Ok(f);
                    }
                }
                loop {
                    if let Some(c) = cond {
                        if !self.eval_expr(c, out)?.is_truthy() {
                            break;
                        }
                    }
                    match self.exec_stmt(body, out)? {
                        Flow::None | Flow::Continue => {}
                        Flow::Break => break,
                        f => return Ok(f),
                    }
                    if let Some(st) = step {
                        let f = self.exec_stmt(st, out)?;
                        if !matches!(f, Flow::None) {
                            return Ok(f);
                        }
                    }
                }
                Ok(Flow::None)
            }
            Stmt::ForIn { var, array, body } => {
                let keys: Vec<String> = self
                    .arrays
                    .get(array)
                    .map(|m| m.keys().cloned().collect())
                    .unwrap_or_default();
                for k in keys {
                    self.vars.insert(var.clone(), Value::Str(k));
                    match self.exec_stmt(body, out)? {
                        Flow::None | Flow::Continue => {}
                        Flow::Break => break,
                        f => return Ok(f),
                    }
                }
                Ok(Flow::None)
            }
            Stmt::Break => Ok(Flow::Break),
            Stmt::Continue => Ok(Flow::Continue),
            Stmt::Next => Ok(Flow::Next),
            Stmt::Nextfile => Ok(Flow::Nextfile),
            Stmt::Exit(opt_e) => {
                let code = match opt_e {
                    Some(e) => self.eval_expr(e, out)?.to_num() as i32,
                    None => 0,
                };
                Ok(Flow::Exit(code))
            }
            Stmt::Return(opt_e) => {
                let v = match opt_e {
                    Some(e) => self.eval_expr(e, out)?,
                    None => Value::Uninit,
                };
                Ok(Flow::Return(v))
            }
            Stmt::Delete { array, indices } => {
                if let Some(idx_exprs) = indices {
                    let key = self.eval_array_key(idx_exprs, out)?;
                    if let Some(map) = self.arrays.get_mut(array) {
                        map.remove(&key);
                    }
                } else {
                    self.arrays.remove(array);
                }
                Ok(Flow::None)
            }
            Stmt::Print { args, redir } => {
                let ofmt = self.ofmt();
                let ofs = self.get_str_var("OFS");
                let ors = self.get_str_var("ORS");
                let text = if args.is_empty() {
                    format!("{}{ors}", self.record)
                } else {
                    let mut parts = Vec::with_capacity(args.len());
                    for a in args {
                        parts.push(self.eval_expr(a, out)?.to_str(&ofmt));
                    }
                    format!("{}{ors}", parts.join(&ofs))
                };
                let raw = awk_str_to_bytes(&text);
                self.write_output(&raw, redir, out)?;
                Ok(Flow::None)
            }
            Stmt::Printf { args, redir } => {
                let convfmt = self.convfmt();
                let fmt = self.eval_expr(&args[0], out)?.to_str(&convfmt);
                let mut vals = Vec::with_capacity(args.len().saturating_sub(1));
                for a in &args[1..] {
                    vals.push(self.eval_expr(a, out)?);
                }
                let text = format_printf(&fmt, &vals, &convfmt)?;
                let raw = awk_str_to_bytes(&text);
                self.write_output(&raw, redir, out)?;
                Ok(Flow::None)
            }
        }
    }

    fn write_output<W: Write>(
        &mut self,
        bytes: &[u8],
        redir: &Option<Redirect>,
        out: &mut W,
    ) -> Result<(), String> {
        let Some(r) = redir else {
            return out.write_all(bytes).map_err(|e| e.to_string());
        };
        let convfmt = self.convfmt();
        let (key, target_expr, mode) = match r {
            Redirect::Write(e) => ("w:", e, 0),
            Redirect::Append(e) => ("a:", e, 1),
            Redirect::Pipe(e) => ("p:", e, 2),
        };
        let name = self.eval_expr(target_expr, out)?.to_str(&convfmt);
        let full_key = format!("{key}{name}");
        if !self.outputs.contains_key(&full_key) {
            let target = match mode {
                0 => {
                    let f = File::create(&name)
                        .map_err(|e| format!("cannot create `{name}': {e}"))?;
                    OutTarget::File(f)
                }
                1 => {
                    let f = OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(&name)
                        .map_err(|e| format!("cannot append `{name}': {e}"))?;
                    OutTarget::File(f)
                }
                _ => {
                    let mut child = Command::new("sh")
                        .arg("-c")
                        .arg(&name)
                        .stdin(Stdio::piped())
                        .spawn()
                        .map_err(|e| format!("cannot spawn `{name}': {e}"))?;
                    let stdin = child.stdin.take().unwrap();
                    OutTarget::Pipe(stdin, child)
                }
            };
            self.outputs.insert(full_key.clone(), target);
        }
        self.outputs
            .get_mut(&full_key)
            .unwrap()
            .write_all(bytes)
            .map_err(|e| e.to_string())
    }

    fn eval_array_key<W: Write>(&mut self, exprs: &[Expr], out: &mut W) -> Result<String, String> {
        let convfmt = self.convfmt();
        let mut out_key = String::new();
        for (idx, e) in exprs.iter().enumerate() {
            if idx > 0 {
                out_key.push_str(&self.get_str_var("SUBSEP"));
            }
            out_key.push_str(&self.eval_expr(e, out)?.to_str(&convfmt));
        }
        Ok(out_key)
    }

    fn get_lval<W: Write>(&mut self, lv: &LVal, out: &mut W) -> Result<Value, String> {
        match lv {
            LVal::Var(name) => Ok(self.vars.get(name).cloned().unwrap_or(Value::Uninit)),
            LVal::ArrayElem(name, indices) => {
                let key = self.eval_array_key(indices, out)?;
                Ok(self
                    .arrays
                    .get(name)
                    .and_then(|m| m.get(&key))
                    .cloned()
                    .unwrap_or(Value::Uninit))
            }
            LVal::Field(idx_e) => {
                let idx = self.eval_expr(idx_e, out)?.to_num() as isize;
                if idx < 0 {
                    return Err(format!("negative field index {idx}"));
                }
                if idx == 0 {
                    Ok(Value::from_input_str(self.record.clone()))
                } else {
                    let s = self
                        .fields
                        .get((idx - 1) as usize)
                        .cloned()
                        .unwrap_or_default();
                    Ok(Value::from_input_str(s))
                }
            }
        }
    }

    fn set_lval<W: Write>(&mut self, lv: &LVal, val: Value, out: &mut W) -> Result<Value, String> {
        match lv {
            LVal::Var(name) => {
                if name == "NF" {
                    let v = val.to_num();
                    if v < 0.0 {
                        return Err(
                            "cannot set NF to a negative value\n source line number 1".to_string(),
                        );
                    }
                    let new_nf = v as usize;
                    self.fields.resize(new_nf, String::new());
                    self.rebuild_record();
                    return Ok(Value::Num(new_nf as f64));
                }
                self.vars.insert(name.clone(), val.clone());
                Ok(val)
            }
            LVal::ArrayElem(name, indices) => {
                let key = self.eval_array_key(indices, out)?;
                self.arrays
                    .entry(name.clone())
                    .or_default()
                    .insert(key, val.clone());
                Ok(val)
            }
            LVal::Field(idx_e) => {
                let idx = self.eval_expr(idx_e, out)?.to_num() as isize;
                if idx < 0 {
                    return Err(format!("negative field index {idx}"));
                }
                let convfmt = self.convfmt();
                let s = val.to_str(&convfmt);
                if idx == 0 {
                    self.set_record(s);
                } else {
                    let u = (idx - 1) as usize;
                    if u >= self.fields.len() {
                        self.fields.resize(u + 1, String::new());
                    }
                    self.fields[u] = s;
                    self.rebuild_record();
                }
                Ok(val)
            }
        }
    }

    fn compare_vals(&self, a: &Value, b: &Value) -> Ordering {
        if a.is_numeric_for_cmp() && b.is_numeric_for_cmp() {
            a.to_num()
                .partial_cmp(&b.to_num())
                .unwrap_or(Ordering::Equal)
        } else {
            let cf = self.convfmt();
            a.to_str(&cf).cmp(&b.to_str(&cf))
        }
    }

    fn eval_expr<W: Write>(&mut self, expr: &Expr, out: &mut W) -> Result<Value, String> {
        match expr {
            Expr::Num(n) => Ok(Value::Num(*n)),
            Expr::Str(s) => Ok(Value::Str(s.clone())),
            Expr::Regex(pat) => {
                let re = self.get_regex(pat)?;
                Ok(Value::Num(if re.is_match(&self.record) { 1.0 } else { 0.0 }))
            }
            Expr::LVal(lv) => self.get_lval(lv, out),
            Expr::Neg(e) => Ok(Value::Num(-self.eval_expr(e, out)?.to_num())),
            Expr::Pos(e) => Ok(Value::Num(self.eval_expr(e, out)?.to_num())),
            Expr::Not(e) => Ok(Value::Num(if self.eval_expr(e, out)?.is_truthy() {
                0.0
            } else {
                1.0
            })),
            Expr::PreInc(lv) => {
                let v = self.get_lval(lv, out)?.to_num() + 1.0;
                self.set_lval(lv, Value::Num(v), out)
            }
            Expr::PreDec(lv) => {
                let v = self.get_lval(lv, out)?.to_num() - 1.0;
                self.set_lval(lv, Value::Num(v), out)
            }
            Expr::PostInc(lv) => {
                let old = self.get_lval(lv, out)?.to_num();
                self.set_lval(lv, Value::Num(old + 1.0), out)?;
                Ok(Value::Num(old))
            }
            Expr::PostDec(lv) => {
                let old = self.get_lval(lv, out)?.to_num();
                self.set_lval(lv, Value::Num(old - 1.0), out)?;
                Ok(Value::Num(old))
            }
            Expr::Assign(lv, op, rhs_e) => {
                let rhs = self.eval_expr(rhs_e, out)?;
                let new_val = match op {
                    AssignOp::Set => rhs,
                    AssignOp::Add => Value::Num(self.get_lval(lv, out)?.to_num() + rhs.to_num()),
                    AssignOp::Sub => Value::Num(self.get_lval(lv, out)?.to_num() - rhs.to_num()),
                    AssignOp::Mul => Value::Num(self.get_lval(lv, out)?.to_num() * rhs.to_num()),
                    AssignOp::Div => {
                        let d = rhs.to_num();
                        if d == 0.0 {
                            return Err("division by zero".to_string());
                        }
                        Value::Num(self.get_lval(lv, out)?.to_num() / d)
                    }
                    AssignOp::Mod => {
                        let d = rhs.to_num();
                        if d == 0.0 {
                            return Err("modulo by zero".to_string());
                        }
                        Value::Num(self.get_lval(lv, out)?.to_num() % d)
                    }
                    AssignOp::Pow => {
                        Value::Num(self.get_lval(lv, out)?.to_num().powf(rhs.to_num()))
                    }
                };
                self.set_lval(lv, new_val, out)
            }
            Expr::Ternary(c, t, f) => {
                if self.eval_expr(c, out)?.is_truthy() {
                    self.eval_expr(t, out)
                } else {
                    self.eval_expr(f, out)
                }
            }
            Expr::In(keys, arr) => {
                let key = self.eval_array_key(keys, out)?;
                let found = self
                    .arrays
                    .get(arr)
                    .map(|m| m.contains_key(&key))
                    .unwrap_or(false);
                Ok(Value::Num(if found { 1.0 } else { 0.0 }))
            }
            Expr::Bin(op, l, r) => match op {
                BinOp::And => {
                    if !self.eval_expr(l, out)?.is_truthy() {
                        return Ok(Value::Num(0.0));
                    }
                    Ok(Value::Num(if self.eval_expr(r, out)?.is_truthy() {
                        1.0
                    } else {
                        0.0
                    }))
                }
                BinOp::Or => {
                    if self.eval_expr(l, out)?.is_truthy() {
                        return Ok(Value::Num(1.0));
                    }
                    Ok(Value::Num(if self.eval_expr(r, out)?.is_truthy() {
                        1.0
                    } else {
                        0.0
                    }))
                }
                BinOp::Match | BinOp::NotMatch => {
                    let cf = self.convfmt();
                    let text = self.eval_expr(l, out)?.to_str(&cf);
                    let pat = match r.as_ref() {
                        Expr::Regex(p) => p.clone(),
                        other => self.eval_expr(other, out)?.to_str(&cf),
                    };
                    let re = self.get_regex(&pat)?;
                    let matched = re.is_match(&text);
                    let res = if matches!(op, BinOp::Match) {
                        matched
                    } else {
                        !matched
                    };
                    Ok(Value::Num(if res { 1.0 } else { 0.0 }))
                }
                BinOp::Concat => {
                    let cf = self.convfmt();
                    let a = self.eval_expr(l, out)?.to_str(&cf);
                    let b = self.eval_expr(r, out)?.to_str(&cf);
                    Ok(Value::Str(format!("{a}{b}")))
                }
                _ => {
                    let a = self.eval_expr(l, out)?;
                    let b = self.eval_expr(r, out)?;
                    match op {
                        BinOp::Add => Ok(Value::Num(a.to_num() + b.to_num())),
                        BinOp::Sub => Ok(Value::Num(a.to_num() - b.to_num())),
                        BinOp::Mul => Ok(Value::Num(a.to_num() * b.to_num())),
                        BinOp::Div => {
                            let d = b.to_num();
                            if d == 0.0 {
                                return Err("division by zero".to_string());
                            }
                            Ok(Value::Num(a.to_num() / d))
                        }
                        BinOp::Mod => {
                            let d = b.to_num();
                            if d == 0.0 {
                                return Err("modulo by zero".to_string());
                            }
                            Ok(Value::Num(a.to_num() % d))
                        }
                        BinOp::Pow => Ok(Value::Num(a.to_num().powf(b.to_num()))),
                        BinOp::Eq => Ok(Value::Num(if self.compare_vals(&a, &b) == Ordering::Equal {
                            1.0
                        } else {
                            0.0
                        })),
                        BinOp::Ne => Ok(Value::Num(if self.compare_vals(&a, &b) != Ordering::Equal {
                            1.0
                        } else {
                            0.0
                        })),
                        BinOp::Lt => Ok(Value::Num(if self.compare_vals(&a, &b) == Ordering::Less {
                            1.0
                        } else {
                            0.0
                        })),
                        BinOp::Le => {
                            Ok(Value::Num(if self.compare_vals(&a, &b) != Ordering::Greater {
                                1.0
                            } else {
                                0.0
                            }))
                        }
                        BinOp::Gt => {
                            Ok(Value::Num(if self.compare_vals(&a, &b) == Ordering::Greater {
                                1.0
                            } else {
                                0.0
                            }))
                        }
                        BinOp::Ge => Ok(Value::Num(if self.compare_vals(&a, &b) != Ordering::Less {
                            1.0
                        } else {
                            0.0
                        })),
                        _ => unreachable!(),
                    }
                }
            },
            Expr::Getline { target, source } => self.eval_getline(target, source, out),
            Expr::Call(name, args) => self.eval_call(name, args, out),
        }
    }

    fn eval_getline<W: Write>(
        &mut self,
        target: &Option<LVal>,
        source: &GetlineSource,
        out: &mut W,
    ) -> Result<Value, String> {
        let cf = self.convfmt();
        let rs = self.get_str_var("RS");
        let line_res: Option<String> = match source {
            GetlineSource::Stdin => match self.read_next_main_record() {
                Ok(opt) => opt,
                Err(_) => return Ok(Value::Num(-1.0)),
            },
            GetlineSource::File(e) => {
                let path = self.eval_expr(e, out)?.to_str(&cf);
                let key = format!("r:{path}");
                if !self.inputs.contains_key(&key) {
                    match File::open(&path) {
                        Ok(f) => {
                            self.inputs.insert(
                                key.clone(),
                                InTarget::File(RecordReader::new(Box::new(BufReader::new(f)))),
                            );
                        }
                        Err(_) => return Ok(Value::Num(-1.0)),
                    }
                }
                match self.inputs.get_mut(&key).unwrap().next_record(&rs) {
                    Ok(opt) => opt,
                    Err(_) => return Ok(Value::Num(-1.0)),
                }
            }
            GetlineSource::Pipe(e) => {
                let cmd = self.eval_expr(e, out)?.to_str(&cf);
                let key = format!("pi:{cmd}");
                if !self.inputs.contains_key(&key) {
                    let child = Command::new("sh")
                        .arg("-c")
                        .arg(&cmd)
                        .stdout(Stdio::piped())
                        .spawn();
                    match child {
                        Ok(mut c) => {
                            let stdout = c.stdout.take().unwrap();
                            self.inputs.insert(
                                key.clone(),
                                InTarget::Pipe(
                                    RecordReader::new(Box::new(BufReader::new(stdout))),
                                    c,
                                ),
                            );
                        }
                        Err(_) => return Ok(Value::Num(-1.0)),
                    }
                }
                match self.inputs.get_mut(&key).unwrap().next_record(&rs) {
                    Ok(opt) => opt,
                    Err(_) => return Ok(Value::Num(-1.0)),
                }
            }
        };

        if let Some(rec) = line_res {
            if let Some(lv) = target {
                self.set_lval(lv, Value::from_input_str(rec), out)?;
            } else {
                self.set_record(rec);
            }
            Ok(Value::Num(1.0))
        } else {
            Ok(Value::Num(0.0))
        }
    }

    fn eval_call<W: Write>(
        &mut self,
        name: &str,
        args: &[Expr],
        out: &mut W,
    ) -> Result<Value, String> {
        let cf = self.convfmt();

        // Special-form builtins (take array names or LValues)
        match name {
            "length" => {
                if args.is_empty() {
                    return Ok(Value::Num(self.record.chars().count() as f64));
                }
                if let Expr::LVal(LVal::Var(vname)) = &args[0] {
                    if let Some(arr) = self.arrays.get(vname) {
                        return Ok(Value::Num(arr.len() as f64));
                    }
                }
                let s = self.eval_expr(&args[0], out)?.to_str(&cf);
                return Ok(Value::Num(s.chars().count() as f64));
            }
            "split" => {
                if args.len() < 2 || args.len() > 3 {
                    return Err("split expects 2 or 3 arguments".to_string());
                }
                let s = self.eval_expr(&args[0], out)?.to_str(&cf);
                let arr_name = match &args[1] {
                    Expr::LVal(LVal::Var(n)) => n.clone(),
                    _ => return Err("split second argument must be an array name".to_string()),
                };
                let fs = if args.len() == 3 {
                    match &args[2] {
                        Expr::Regex(p) => p.clone(),
                        other => self.eval_expr(other, out)?.to_str(&cf),
                    }
                } else {
                    self.get_str_var("FS")
                };
                let parts = self.split_by_fs(&s, &fs);
                let count = parts.len();
                let mut map = HashMap::new();
                for (i, p) in parts.into_iter().enumerate() {
                    map.insert((i + 1).to_string(), Value::from_input_str(p));
                }
                self.arrays.insert(arr_name, map);
                return Ok(Value::Num(count as f64));
            }
            "sub" | "gsub" => {
                if args.len() < 2 || args.len() > 3 {
                    return Err(format!("{name} expects 2 or 3 arguments"));
                }
                let pat = match &args[0] {
                    Expr::Regex(p) => p.clone(),
                    other => self.eval_expr(other, out)?.to_str(&cf),
                };
                let repl = self.eval_expr(&args[1], out)?.to_str(&cf);
                let target_lv = if args.len() == 3 {
                    match &args[2] {
                        Expr::LVal(lv) => lv.clone(),
                        _ => return Err(format!("{name} third argument must be assignable")),
                    }
                } else {
                    LVal::Field(Box::new(Expr::Num(0.0)))
                };
                let src_str = self.get_lval(&target_lv, out)?.to_str(&cf);
                let re = self.get_regex(&pat)?;
                let (new_str, count) = awk_subst(&re, &src_str, &repl, name == "gsub");
                self.set_lval(&target_lv, Value::Str(new_str), out)?;
                return Ok(Value::Num(count as f64));
            }
            "match" => {
                if args.len() != 2 {
                    return Err("match expects 2 arguments".to_string());
                }
                let s = self.eval_expr(&args[0], out)?.to_str(&cf);
                let pat = match &args[1] {
                    Expr::Regex(p) => p.clone(),
                    other => self.eval_expr(other, out)?.to_str(&cf),
                };
                let re = self.get_regex(&pat)?;
                if let Some(m) = re.find(&s) {
                    let start = s[..m.start()].chars().count() + 1;
                    let len = m.as_str().chars().count();
                    self.vars.insert("RSTART".to_string(), Value::Num(start as f64));
                    self.vars.insert("RLENGTH".to_string(), Value::Num(len as f64));
                    return Ok(Value::Num(start as f64));
                } else {
                    self.vars.insert("RSTART".to_string(), Value::Num(0.0));
                    self.vars.insert("RLENGTH".to_string(), Value::Num(-1.0));
                    return Ok(Value::Num(0.0));
                }
            }
            _ => {}
        }

        // User-defined function
        if let Some(fdef) = self.funcs.get(name).cloned() {
            let mut arg_vals = Vec::with_capacity(args.len());
            for a in args {
                arg_vals.push(self.eval_expr(a, out)?);
            }
            return self.call_user_func(&fdef, arg_vals, out);
        }

        // Evaluate arguments for standard builtins
        let mut vals = Vec::with_capacity(args.len());
        for a in args {
            vals.push(self.eval_expr(a, out)?);
        }

        match name {
            "substr" => {
                if vals.len() < 2 || vals.len() > 3 {
                    return Err("substr expects 2 or 3 arguments".to_string());
                }
                let s = vals[0].to_str(&cf);
                let start = (vals[1].to_num() as isize).max(1) as usize - 1;
                let chars: Vec<char> = s.chars().collect();
                if start >= chars.len() {
                    return Ok(Value::Str(String::new()));
                }
                let slice = if vals.len() == 3 {
                    let len = (vals[2].to_num() as isize).max(0) as usize;
                    &chars[start..(start + len).min(chars.len())]
                } else {
                    &chars[start..]
                };
                Ok(Value::Str(slice.iter().collect()))
            }
            "index" => {
                if vals.len() != 2 {
                    return Err("index expects 2 arguments".to_string());
                }
                let s = vals[0].to_str(&cf);
                let t = vals[1].to_str(&cf);
                if let Some(byte_pos) = s.find(&t) {
                    let char_pos = s[..byte_pos].chars().count() + 1;
                    Ok(Value::Num(char_pos as f64))
                } else {
                    Ok(Value::Num(0.0))
                }
            }
            "sprintf" => {
                if vals.is_empty() {
                    return Err("sprintf expects at least 1 argument".to_string());
                }
                let fmt = vals[0].to_str(&cf);
                Ok(Value::Str(format_printf(&fmt, &vals[1..], &cf)?))
            }
            "tolower" => {
                let s = vals.first().map(|v| v.to_str(&cf)).unwrap_or_default();
                Ok(Value::Str(s.to_lowercase()))
            }
            "toupper" => {
                let s = vals.first().map(|v| v.to_str(&cf)).unwrap_or_default();
                Ok(Value::Str(s.to_uppercase()))
            }
            "int" => Ok(Value::Num(
                vals.first().map(|v| v.to_num().trunc()).unwrap_or(0.0),
            )),
            "sqrt" => Ok(Value::Num(
                vals.first().map(|v| v.to_num().sqrt()).unwrap_or(0.0),
            )),
            "sin" => Ok(Value::Num(
                vals.first().map(|v| v.to_num().sin()).unwrap_or(0.0),
            )),
            "cos" => Ok(Value::Num(
                vals.first().map(|v| v.to_num().cos()).unwrap_or(0.0),
            )),
            "atan2" => {
                let y = vals.first().map(|v| v.to_num()).unwrap_or(0.0);
                let x = vals.get(1).map(|v| v.to_num()).unwrap_or(0.0);
                Ok(Value::Num(y.atan2(x)))
            }
            "exp" => Ok(Value::Num(
                vals.first().map(|v| v.to_num().exp()).unwrap_or(1.0),
            )),
            "log" => Ok(Value::Num(
                vals.first().map(|v| v.to_num().ln()).unwrap_or(0.0),
            )),
            "rand" => {
                // Simple LCG (POSIX rand() in [0, 1))
                self.rng_state = self
                    .rng_state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let v = ((self.rng_state >> 11) as f64) / ((1u64 << 53) as f64);
                Ok(Value::Num(v))
            }
            "srand" => {
                let old = self.rng_state as f64;
                self.rng_state = if let Some(v) = vals.first() {
                    v.to_num() as u64
                } else {
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(1)
                };
                Ok(Value::Num(old))
            }
            "system" => {
                let cmd = vals.first().map(|v| v.to_str(&cf)).unwrap_or_default();
                let status = Command::new("sh")
                    .arg("-c")
                    .arg(&cmd)
                    .status()
                    .map(|s| s.code().unwrap_or(1))
                    .unwrap_or(127);
                Ok(Value::Num(status as f64))
            }
            "close" => {
                let target = vals.first().map(|v| v.to_str(&cf)).unwrap_or_default();
                let mut closed = false;
                for prefix in ["w:", "a:", "p:"] {
                    if let Some(t) = self.outputs.remove(&format!("{prefix}{target}")) {
                        t.close();
                        closed = true;
                    }
                }
                for prefix in ["r:", "pi:"] {
                    if let Some(t) = self.inputs.remove(&format!("{prefix}{target}")) {
                        t.close();
                        closed = true;
                    }
                }
                Ok(Value::Num(if closed { 0.0 } else { -1.0 }))
            }
            "fflush" => {
                if vals.is_empty() {
                    let _ = out.flush();
                    for t in self.outputs.values_mut() {
                        let _ = t.flush();
                    }
                } else {
                    let target = vals[0].to_str(&cf);
                    for prefix in ["w:", "a:", "p:"] {
                        if let Some(t) = self.outputs.get_mut(&format!("{prefix}{target}")) {
                            let _ = t.flush();
                        }
                    }
                }
                Ok(Value::Num(0.0))
            }
            _ => Err(format!("undefined function `{name}'")),
        }
    }

    fn call_user_func<W: Write>(
        &mut self,
        fdef: &FuncDef,
        arg_vals: Vec<Value>,
        out: &mut W,
    ) -> Result<Value, String> {
        let mut saved: Vec<(String, Option<Value>)> = Vec::with_capacity(fdef.params.len());
        for (i, pname) in fdef.params.iter().enumerate() {
            let val = arg_vals.get(i).cloned().unwrap_or(Value::Uninit);
            let prev = self.vars.insert(pname.clone(), val);
            saved.push((pname.clone(), prev));
        }

        let mut ret = Value::Uninit;
        match self.exec_stmts(&fdef.body, out)? {
            Flow::Return(v) => ret = v,
            Flow::Exit(code) => {
                self.exit_code = Some(code);
            }
            _ => {}
        }

        for (pname, prev) in saved.into_iter().rev() {
            if let Some(v) = prev {
                self.vars.insert(pname, v);
            } else {
                self.vars.remove(&pname);
            }
        }
        Ok(ret)
    }
}

fn awk_subst(re: &Regex, src: &str, repl: &str, global: bool) -> (String, usize) {
    let mut out = String::with_capacity(src.len());
    let mut last = 0;
    let mut count = 0;

    for m in re.find_iter(src) {
        out.push_str(&src[last..m.start()]);
        expand_awk_repl(repl, m.as_str(), &mut out);
        last = m.end();
        count += 1;
        if !global {
            break;
        }
    }
    out.push_str(&src[last..]);
    (out, count)
}

fn expand_awk_repl(repl: &str, matched: &str, out: &mut String) {
    let chars: Vec<char> = repl.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() {
            if chars[i + 1] == '&' || chars[i + 1] == '\\' {
                out.push(chars[i + 1]);
                i += 2;
                continue;
            }
        }
        if chars[i] == '&' {
            out.push_str(matched);
        } else {
            out.push(chars[i]);
        }
        i += 1;
    }
}

pub fn parse_var_assign(s: &str) -> Option<(String, String)> {
    let eq = s.find('=')?;
    if eq == 0 {
        return None;
    }
    let name = &s[..eq];
    let mut chars = name.chars();
    let first = chars.next()?;
    if !(first.is_ascii_alphabetic() || first == '_') {
        return None;
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    Some((name.to_string(), unescape_awk_str(&s[eq + 1..])))
}
