use std::collections::HashMap;
use std::ffi::{CString, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, IsTerminal, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;

use regex::{Regex, RegexBuilder};
use robust_core::enter_sandbox;

struct PosixRegex {
    preg: libc::regex_t,
}

unsafe impl Send for PosixRegex {}
unsafe impl Sync for PosixRegex {}

impl Drop for PosixRegex {
    fn drop(&mut self) {
        unsafe { libc::regfree(&mut self.preg) };
    }
}

impl std::fmt::Debug for PosixRegex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PosixRegex")
    }
}

#[derive(Debug, Clone)]
enum SedRegex {
    Rust(Regex),
    Posix(Arc<PosixRegex>),
}

impl SedRegex {
    fn is_match(&self, text: &str) -> bool {
        match self {
            SedRegex::Rust(re) => re.is_match(text),
            SedRegex::Posix(_pre) => self.find_captures(text, 0).is_some(),
        }
    }

    fn find_captures(&self, text: &str, start_byte: usize) -> Option<Vec<Option<(usize, usize)>>> {
        match self {
            SedRegex::Rust(re) => {
                let caps = re.captures(&text[start_byte..])?;
                let mut res = Vec::with_capacity(caps.len());
                for i in 0..caps.len() {
                    res.push(caps.get(i).map(|m| (start_byte + m.start(), start_byte + m.end())));
                }
                Some(res)
            }
            SedRegex::Posix(pre) => {
                let slice = &text[start_byte..];
                let cstr = CString::new(slice).ok()?;
                let mut pmatch = [libc::regmatch_t { rm_so: -1, rm_eo: -1 }; 10];
                let eflags = if start_byte > 0 { libc::REG_NOTBOL } else { 0 };
                let rc = unsafe {
                    libc::regexec(
                        &pre.preg,
                        cstr.as_ptr(),
                        pmatch.len(),
                        pmatch.as_mut_ptr(),
                        eflags,
                    )
                };
                if rc != 0 {
                    return None;
                }
                let mut res = Vec::with_capacity(pmatch.len());
                for m in &pmatch {
                    if m.rm_so >= 0 && m.rm_eo >= 0 {
                        res.push(Some((start_byte + m.rm_so as usize, start_byte + m.rm_eo as usize)));
                    } else {
                        res.push(None);
                    }
                }
                Some(res)
            }
        }
    }
}

fn has_backref(pat: &str) -> bool {
    let bytes = pat.as_bytes();
    let mut i = 0;
    while i + 1 < bytes.len() {
        if bytes[i] == b'\\' {
            if (b'1'..=b'9').contains(&bytes[i + 1]) {
                return true;
            }
            i += 2;
            continue;
        }
        i += 1;
    }
    false
}

#[derive(Debug, Clone)]
enum Address {
    Line(usize),
    LastLine,
    Step(usize, usize), // first~step
    RelOffset(usize),   // +N (only valid as end of range)
    Regex(SedRegex),
    EmptyRegex,
}

#[derive(Debug, Clone)]
enum AddrSpec {
    None,
    Single(Address),
    Range(Address, Address),
}

#[derive(Debug, Clone)]
enum Action {
    Substitute {
        re: Option<SedRegex>,
        repl: String,
        global: bool,
        nth: Option<usize>,
        print: bool,
        write_file: Option<String>,
    },
    Delete,
    DeleteFirstLine,
    Print,
    PrintFirstLine,
    List,
    Quit(u8),
    QuitNoPrint(u8),
    Append(String),
    Insert(String),
    Change(String),
    Transliterate(Vec<char>, Vec<char>),
    LineNumber,
    Next,
    NextAppend,
    HoldCopy,
    HoldAppend,
    GetCopy,
    GetAppend,
    Exchange,
    Label(String),
    Branch(Option<String>),
    BranchIfSub(Option<String>),
    BranchIfNoSub(Option<String>),
    ReadFile(String),
    WriteFile(String),
    Block(Vec<Command>),
}

#[derive(Debug, Clone)]
struct Command {
    addr: AddrSpec,
    negate: bool,
    action: Action,
    in_range: bool,
    range_start: usize,
}

fn usage() -> ExitCode {
    eprintln!("usage: sed [-Ealnru] command [file ...]");
    eprintln!("       sed [-Ealnr] [-e command] [-f command_file] [-I[extension]] [-i[extension]] [file ...]");
    ExitCode::FAILURE
}

fn compile_regex(pat: &str, ere: bool, ignore_case: bool) -> Result<SedRegex, String> {
    if has_backref(pat) {
        let cpat = CString::new(pat).map_err(|_| "RE error: NUL in pattern".to_string())?;
        let mut cflags = 0;
        if ere {
            cflags |= libc::REG_EXTENDED;
        }
        if ignore_case {
            cflags |= libc::REG_ICASE;
        }
        let mut preg: libc::regex_t = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::regcomp(&mut preg, cpat.as_ptr(), cflags) };
        if rc != 0 {
            return Err("RE error: invalid pattern".to_string());
        }
        return Ok(SedRegex::Posix(Arc::new(PosixRegex { preg })));
    }
    let p = if ere {
        pat.to_string()
    } else {
        robust_core::bre_to_ere(pat)
    };
    RegexBuilder::new(&p)
        .case_insensitive(ignore_case)
        .build()
        .map(SedRegex::Rust)
        .map_err(|e| format!("RE error: {e}"))
}

fn parse_hex_escape(chars: &[char], pos: &mut usize) -> Option<char> {
    if *pos < chars.len() {
        let h1 = chars[*pos].to_digit(16)?;
        *pos += 1;
        if *pos < chars.len() {
            if let Some(h2) = chars[*pos].to_digit(16) {
                *pos += 1;
                return Some(((h1 << 4) | h2) as u8 as char);
            }
        }
        return Some(h1 as u8 as char);
    }
    None
}

fn read_delimited(
    chars: &[char],
    pos: &mut usize,
    delim: char,
    is_pattern: bool,
    is_y: bool,
) -> Result<String, String> {
    let mut out = String::new();
    let mut in_bracket = false;
    while *pos < chars.len() {
        let c = chars[*pos];
        *pos += 1;
        if c == '\\' && *pos < chars.len() {
            let next = chars[*pos];
            *pos += 1;
            if next == delim {
                if is_pattern && delim == '[' {
                    out.push('\\');
                }
                out.push(delim);
            } else if next == 'n' {
                out.push('\n');
            } else if next == 't' {
                out.push('\t');
            } else if next == 'r' {
                out.push('\r');
            } else if next == 'x' {
                if let Some(ch) = parse_hex_escape(chars, pos) {
                    out.push(ch);
                } else if is_pattern {
                    return Err("RE error: invalid hex escape".to_string());
                } else {
                    out.push('\\');
                    out.push('x');
                }
            } else if is_y && next == '\\' {
                out.push('\\');
            } else {
                out.push('\\');
                out.push(next);
            }
            continue;
        }
        if is_pattern && delim != '[' {
            if c == '[' && !in_bracket {
                in_bracket = true;
                out.push(c);
                continue;
            } else if c == ']' && in_bracket {
                in_bracket = false;
                out.push(c);
                continue;
            }
        }
        if c == delim && !in_bracket {
            return Ok(out);
        }
        out.push(c);
    }
    Err(format!("unterminated `{delim}'"))
}

fn skip_ws(chars: &[char], pos: &mut usize) {
    while *pos < chars.len() && matches!(chars[*pos], ' ' | '\t') {
        *pos += 1;
    }
}

fn parse_address(chars: &[char], pos: &mut usize, ere: bool) -> Result<Option<Address>, String> {
    skip_ws(chars, pos);
    if *pos >= chars.len() {
        return Ok(None);
    }
    match chars[*pos] {
        '$' => {
            *pos += 1;
            Ok(Some(Address::LastLine))
        }
        '0'..='9' => {
            let start = *pos;
            while *pos < chars.len() && chars[*pos].is_ascii_digit() {
                *pos += 1;
            }
            let num: usize = chars[start..*pos]
                .iter()
                .collect::<String>()
                .parse()
                .map_err(|_| "invalid line number")?;
            if *pos < chars.len() && chars[*pos] == '~' {
                *pos += 1;
                let s_start = *pos;
                while *pos < chars.len() && chars[*pos].is_ascii_digit() {
                    *pos += 1;
                }
                let step: usize = chars[s_start..*pos]
                    .iter()
                    .collect::<String>()
                    .parse()
                    .map_err(|_| "invalid step")?;
                return Ok(Some(Address::Step(num, step)));
            }
            Ok(Some(Address::Line(num)))
        }
        '+' if *pos + 1 < chars.len() && chars[*pos + 1].is_ascii_digit() => {
            *pos += 1;
            let start = *pos;
            while *pos < chars.len() && chars[*pos].is_ascii_digit() {
                *pos += 1;
            }
            let num: usize = chars[start..*pos]
                .iter()
                .collect::<String>()
                .parse()
                .map_err(|_| "invalid offset")?;
            Ok(Some(Address::RelOffset(num)))
        }
        '/' => {
            *pos += 1;
            let pat = read_delimited(chars, pos, '/', true, false)?;
            let mut ic = false;
            if *pos < chars.len() && chars[*pos] == 'I' {
                ic = true;
                *pos += 1;
            }
            if pat.is_empty() {
                Ok(Some(Address::EmptyRegex))
            } else {
                let re = compile_regex(&pat, ere, ic)?;
                Ok(Some(Address::Regex(re)))
            }
        }
        '\\' if *pos + 1 < chars.len() => {
            *pos += 1;
            let delim = chars[*pos];
            *pos += 1;
            let pat = read_delimited(chars, pos, delim, true, false)?;
            let mut ic = false;
            if *pos < chars.len() && chars[*pos] == 'I' {
                ic = true;
                *pos += 1;
            }
            if pat.is_empty() {
                Ok(Some(Address::EmptyRegex))
            } else {
                let re = compile_regex(&pat, ere, ic)?;
                Ok(Some(Address::Regex(re)))
            }
        }
        _ => Ok(None),
    }
}

fn read_text_arg(chars: &[char], pos: &mut usize) -> Result<String, String> {
    skip_ws(chars, pos);
    if *pos >= chars.len() || chars[*pos] != '\\' {
        return Err("command expects \\ followed by text".to_string());
    }
    *pos += 1;
    if *pos >= chars.len() || chars[*pos] != '\n' {
        return Err("command expects \\ followed by newline".to_string());
    }
    *pos += 1;
    let mut out = String::new();
    while *pos < chars.len() {
        let c = chars[*pos];
        *pos += 1;
        if c == '\\' && *pos < chars.len() && chars[*pos] == '\n' {
            *pos += 1;
            out.push('\n');
            continue;
        }
        if c == '\n' {
            break;
        }
        out.push(c);
    }
    Ok(out)
}

fn read_word_arg(chars: &[char], pos: &mut usize) -> String {
    skip_ws(chars, pos);
    let mut out = String::new();
    while *pos < chars.len() && !matches!(chars[*pos], '\n' | ';' | '}') {
        out.push(chars[*pos]);
        *pos += 1;
    }
    out.trim().to_string()
}

fn parse_commands(chars: &[char], pos: &mut usize, ere: bool, in_block: bool) -> Result<Vec<Command>, String> {
    let mut cmds = Vec::new();
    loop {
        while *pos < chars.len() && matches!(chars[*pos], ' ' | '\t' | '\n' | ';') {
            *pos += 1;
        }
        if *pos >= chars.len() {
            if in_block {
                return Err("unmatched `{'".to_string());
            }
            break;
        }
        if chars[*pos] == '#' {
            while *pos < chars.len() && chars[*pos] != '\n' {
                *pos += 1;
            }
            continue;
        }
        if chars[*pos] == '}' {
            if in_block {
                *pos += 1;
                break;
            }
            return Err("unexpected `}'".to_string());
        }

        let addr1 = parse_address(chars, pos, ere)?;
        let addr = if let Some(a1) = addr1 {
            skip_ws(chars, pos);
            if *pos < chars.len() && chars[*pos] == ',' {
                *pos += 1;
                let a2 = parse_address(chars, pos, ere)?
                    .ok_or_else(|| "expected second address after `,'".to_string())?;
                AddrSpec::Range(a1, a2)
            } else {
                AddrSpec::Single(a1)
            }
        } else {
            AddrSpec::None
        };

        skip_ws(chars, pos);
        let mut negate = false;
        while *pos < chars.len() && chars[*pos] == '!' {
            negate = true;
            *pos += 1;
            skip_ws(chars, pos);
        }

        if *pos >= chars.len() {
            return Err("expected command".to_string());
        }

        let cmd_ch = chars[*pos];
        *pos += 1;

        let action = match cmd_ch {
            '{' => {
                let inner = parse_commands(chars, pos, ere, true)?;
                Action::Block(inner)
            }
            's' => {
                if *pos >= chars.len() {
                    return Err("substitute expects delimiter".to_string());
                }
                let delim = chars[*pos];
                *pos += 1;
                let pat = read_delimited(chars, pos, delim, true, false)?;
                let repl = read_delimited(chars, pos, delim, false, false)?;
                let mut global = false;
                let mut nth: Option<usize> = None;
                let mut print = false;
                let mut ignore_case = false;
                let mut write_file: Option<String> = None;

                while *pos < chars.len() && !matches!(chars[*pos], '\n' | ';' | '}') {
                    match chars[*pos] {
                        'g' => {
                            if nth.is_some() {
                                return Err("more than one number or 'g' in substitute flags".to_string());
                            }
                            global = true;
                            *pos += 1;
                        }
                        'p' => {
                            print = true;
                            *pos += 1;
                        }
                        'i' | 'I' => {
                            ignore_case = true;
                            *pos += 1;
                        }
                        '0'..='9' => {
                            if nth.is_some() || global {
                                return Err("more than one number or 'g' in substitute flags".to_string());
                            }
                            let s = *pos;
                            while *pos < chars.len() && chars[*pos].is_ascii_digit() {
                                *pos += 1;
                            }
                            let parsed = chars[s..*pos].iter().collect::<String>().parse::<usize>().ok();
                            if matches!(parsed, None | Some(0)) {
                                return Err("invalid number in substitute flags".to_string());
                            }
                            nth = parsed;
                        }
                        'w' => {
                            *pos += 1;
                            let fname = read_word_arg(chars, pos);
                            if fname.is_empty() {
                                return Err("w flag requires a filename".to_string());
                            }
                            write_file = Some(fname);
                            break;
                        }
                        ' ' | '\t' => *pos += 1,
                        other => return Err(format!("invalid flag `{other}' in substitute")),
                    }
                }
                let re = if pat.is_empty() {
                    None
                } else {
                    Some(compile_regex(&pat, ere, ignore_case)?)
                };
                Action::Substitute {
                    re,
                    repl,
                    global,
                    nth,
                    print,
                    write_file,
                }
            }
            'y' => {
                if *pos >= chars.len() {
                    return Err("y expects delimiter".to_string());
                }
                let delim = chars[*pos];
                *pos += 1;
                let src: Vec<char> = read_delimited(chars, pos, delim, false, true)?.chars().collect();
                let dst: Vec<char> = read_delimited(chars, pos, delim, false, true)?.chars().collect();
                if src.len() != dst.len() {
                    return Err("transform strings are not the same length".to_string());
                }
                skip_ws(chars, pos);
                if *pos < chars.len() && !matches!(chars[*pos], '\n' | ';' | '}' | '#') {
                    return Err("extra characters at the end of y command".to_string());
                }
                Action::Transliterate(src, dst)
            }
            'd' => Action::Delete,
            'D' => Action::DeleteFirstLine,
            'p' => Action::Print,
            'P' => Action::PrintFirstLine,
            'l' => Action::List,
            'q' => {
                let w = read_word_arg(chars, pos);
                let code = w.parse::<u8>().unwrap_or(0);
                Action::Quit(code)
            }
            'Q' => {
                let w = read_word_arg(chars, pos);
                let code = w.parse::<u8>().unwrap_or(0);
                Action::QuitNoPrint(code)
            }
            'a' => Action::Append(read_text_arg(chars, pos)?),
            'i' => Action::Insert(read_text_arg(chars, pos)?),
            'c' => Action::Change(read_text_arg(chars, pos)?),
            '=' => Action::LineNumber,
            'n' => Action::Next,
            'N' => Action::NextAppend,
            'h' => Action::HoldCopy,
            'H' => Action::HoldAppend,
            'g' => Action::GetCopy,
            'G' => Action::GetAppend,
            'x' => Action::Exchange,
            ':' => Action::Label(read_word_arg(chars, pos)),
            'b' => {
                let w = read_word_arg(chars, pos);
                Action::Branch(if w.is_empty() { None } else { Some(w) })
            }
            't' => {
                let w = read_word_arg(chars, pos);
                Action::BranchIfSub(if w.is_empty() { None } else { Some(w) })
            }
            'T' => {
                let w = read_word_arg(chars, pos);
                Action::BranchIfNoSub(if w.is_empty() { None } else { Some(w) })
            }
            'r' => Action::ReadFile(read_word_arg(chars, pos)),
            'w' => Action::WriteFile(read_word_arg(chars, pos)),
            other => return Err(format!("invalid command code `{other}'")),
        };

        cmds.push(Command {
            addr,
            negate,
            action,
            in_range: false,
            range_start: 0,
        });
    }
    if !in_block {
        let mut defined = std::collections::HashSet::new();
        collect_labels(&cmds, &mut defined);
        validate_branches(&cmds, &defined)?;
    }
    Ok(cmds)
}

fn collect_labels(cmds: &[Command], defined: &mut std::collections::HashSet<String>) {
    for c in cmds {
        match &c.action {
            Action::Label(l) => {
                defined.insert(l.clone());
            }
            Action::Block(sub) => collect_labels(sub, defined),
            _ => {}
        }
    }
}

fn validate_branches(
    cmds: &[Command],
    defined: &std::collections::HashSet<String>,
) -> Result<(), String> {
    for c in cmds {
        match &c.action {
            Action::Branch(Some(l))
            | Action::BranchIfSub(Some(l))
            | Action::BranchIfNoSub(Some(l)) => {
                if !defined.contains(l) {
                    return Err(format!("undefined label `{l}'"));
                }
            }
            Action::Block(sub) => validate_branches(sub, defined)?,
            _ => {}
        }
    }
    Ok(())
}

fn expand_replacement(repl: &str, text: &str, caps: &[Option<(usize, usize)>]) -> String {
    let chars: Vec<char> = repl.chars().collect();
    let mut out = String::with_capacity(repl.len() + 8);
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '&' => {
                if let Some(Some((s, e))) = caps.first() {
                    out.push_str(&text[*s..*e]);
                }
            }
            '\\' if i + 1 < chars.len() => {
                i += 1;
                match chars[i] {
                    '0'..='9' => {
                        let idx = (chars[i] as u8 - b'0') as usize;
                        if let Some(Some((s, e))) = caps.get(idx) {
                            out.push_str(&text[*s..*e]);
                        }
                    }
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => out.push('\r'),
                    '&' => out.push('&'),
                    '\\' => out.push('\\'),
                    other => out.push(other),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    out
}

fn apply_substitute(
    text: &str,
    re: &SedRegex,
    repl: &str,
    global: bool,
    nth: Option<usize>,
) -> (String, bool) {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    let mut search_pos = 0;
    let mut count = 0usize;
    let mut replaced = false;
    let mut last_nonempty_end: Option<usize> = None;
    let target_nth = nth.unwrap_or(1);

    while search_pos <= text.len() {
        let Some(caps) = re.find_captures(text, search_pos) else {
            break;
        };
        let (m_start, m_end) = caps[0].unwrap();
        if m_end == m_start && last_nonempty_end == Some(m_start) {
            last_nonempty_end = None;
            if search_pos >= text.len() {
                break;
            }
            let ch_len = text[search_pos..].chars().next().map_or(1, char::len_utf8);
            search_pos += ch_len;
            continue;
        }
        count += 1;
        let do_rep = if global {
            count >= target_nth
        } else {
            count == target_nth
        };
        if do_rep {
            out.push_str(&text[last..m_start]);
            out.push_str(&expand_replacement(repl, text, &caps));
            last = m_end;
            replaced = true;
            if !global {
                break;
            }
        }
        if m_end == m_start {
            last_nonempty_end = None;
            if m_end >= text.len() {
                break;
            }
            let ch_len = text[m_end..].chars().next().map_or(1, char::len_utf8);
            search_pos = m_end + ch_len;
        } else {
            last_nonempty_end = Some(m_end);
            search_pos = m_end;
        }
    }
    if replaced {
        out.push_str(&text[last..]);
        (out, true)
    } else {
        (text.to_string(), false)
    }
}

trait LineSource {
    fn next_line(&mut self) -> io::Result<Option<(String, bool)>>;
    fn is_last(&mut self) -> io::Result<bool>;
}

struct SliceSource<'a> {
    lines: &'a [String],
    trailing_nl: bool,
    idx: usize,
}

impl<'a> SliceSource<'a> {
    fn new(lines: &'a [String], trailing_nl: bool, start_idx: usize) -> Self {
        Self {
            lines,
            trailing_nl,
            idx: start_idx,
        }
    }
}

impl LineSource for SliceSource<'_> {
    fn next_line(&mut self) -> io::Result<Option<(String, bool)>> {
        if self.idx >= self.lines.len() {
            return Ok(None);
        }
        let line = self.lines[self.idx].clone();
        self.idx += 1;
        let has_nl = if self.idx >= self.lines.len() {
            self.trailing_nl
        } else {
            true
        };
        Ok(Some((line, has_nl)))
    }

    fn is_last(&mut self) -> io::Result<bool> {
        Ok(self.idx >= self.lines.len())
    }
}

struct StreamSource<'a> {
    readers: Vec<Box<dyn BufRead + 'a>>,
    cur_reader: usize,
    peeked: Option<Option<(String, bool)>>,
    buf: Vec<u8>,
}

impl<'a> StreamSource<'a> {
    fn new(readers: Vec<Box<dyn BufRead + 'a>>) -> Self {
        Self {
            readers,
            cur_reader: 0,
            peeked: None,
            buf: Vec::new(),
        }
    }

    fn read_one(&mut self) -> io::Result<Option<(String, bool)>> {
        while self.cur_reader < self.readers.len() {
            self.buf.clear();
            let n = self.readers[self.cur_reader].read_until(b'\n', &mut self.buf)?;
            if n == 0 {
                self.cur_reader += 1;
                continue;
            }
            let has_nl = if self.buf.ends_with(b"\n") {
                self.buf.pop();
                true
            } else {
                false
            };
            let line = match std::str::from_utf8(&self.buf) {
                Ok(s) => s.to_string(),
                Err(_) => self.buf.iter().map(|&b| b as char).collect(),
            };
            return Ok(Some((line, has_nl)));
        }
        Ok(None)
    }
}

impl LineSource for StreamSource<'_> {
    fn next_line(&mut self) -> io::Result<Option<(String, bool)>> {
        if let Some(p) = self.peeked.take() {
            return Ok(p);
        }
        self.read_one()
    }

    fn is_last(&mut self) -> io::Result<bool> {
        if self.peeked.is_none() {
            self.peeked = Some(self.read_one()?);
        }
        Ok(self.peeked.as_ref().unwrap().is_none())
    }
}

fn addr_matches(
    addr: &Address,
    line_no: usize,
    source: &mut dyn LineSource,
    pattern: &str,
    last_re: &mut Option<SedRegex>,
) -> io::Result<bool> {
    Ok(match addr {
        Address::Line(n) => line_no == *n,
        Address::LastLine => source.is_last()?,
        Address::Step(first, step) => {
            if *step == 0 {
                line_no == *first
            } else {
                line_no >= *first && (line_no - *first) % *step == 0
            }
        }
        Address::RelOffset(_) => false,
        Address::Regex(re) => {
            *last_re = Some(re.clone());
            re.is_match(pattern)
        }
        Address::EmptyRegex => last_re.as_ref().is_some_and(|re| re.is_match(pattern)),
    })
}

fn cmd_matches(
    cmd: &mut Command,
    line_no: usize,
    source: &mut dyn LineSource,
    pattern: &str,
    last_re: &mut Option<SedRegex>,
) -> io::Result<bool> {
    let m = match &cmd.addr {
        AddrSpec::None => true,
        AddrSpec::Single(a) => addr_matches(a, line_no, source, pattern, last_re)?,
        AddrSpec::Range(a1, a2) => {
            if cmd.in_range {
                if let Address::RelOffset(off) = a2 {
                    let end_line = cmd.range_start.saturating_add(*off);
                    if line_no > end_line {
                        cmd.in_range = false;
                        false
                    } else {
                        if line_no >= end_line {
                            cmd.in_range = false;
                        }
                        true
                    }
                } else if matches!(a2, Address::Line(n) if line_no > *n) {
                    cmd.in_range = false;
                    false
                } else {
                    if addr_matches(a2, line_no, source, pattern, last_re)?
                        || matches!(a2, Address::Line(n) if line_no >= *n)
                    {
                        cmd.in_range = false;
                    }
                    true
                }
            } else if addr_matches(a1, line_no, source, pattern, last_re)? {
                cmd.range_start = line_no;
                let immediate_end = match a2 {
                    Address::Line(n) => *n <= line_no,
                    Address::RelOffset(off) => *off == 0,
                    _ => false,
                };
                if !immediate_end {
                    cmd.in_range = true;
                }
                true
            } else {
                false
            }
        }
    };
    Ok(if cmd.negate { !m } else { m })
}

enum Flow {
    Continue,
    NextCycle,
    RestartCycle,
    Branch(Option<String>),
    Quit(u8, bool), // (exit_code, print_pattern)
}

struct State<'a, W: Write> {
    pattern: String,
    cur_has_nl: bool,
    hold: String,
    line_no: usize,
    sub_done: bool,
    suppress_default: bool,
    last_re: Option<SedRegex>,
    append_queue: Vec<String>,
    write_files: HashMap<String, File>,
    out: &'a mut W,
    source: &'a mut dyn LineSource,
}

fn has_label(cmds: &[Command], lbl: &str) -> bool {
    cmds.iter().any(|c| match &c.action {
        Action::Label(l) => l == lbl,
        Action::Block(inner) => has_label(inner, lbl),
        _ => false,
    })
}

fn exec_list<W: Write>(cmds: &mut [Command], st: &mut State<'_, W>) -> io::Result<Flow> {
    exec_list_from(cmds, 0, None, st)
}

fn exec_list_from<W: Write>(
    cmds: &mut [Command],
    mut pc: usize,
    mut seek_label: Option<String>,
    st: &mut State<'_, W>,
) -> io::Result<Flow> {
    while pc < cmds.len() {
        if let Some(ref lbl) = seek_label {
            match &mut cmds[pc].action {
                Action::Label(l) if l == lbl => {
                    seek_label = None;
                    pc += 1;
                    continue;
                }
                Action::Block(inner) if has_label(inner, lbl) => {
                    let target = seek_label.take();
                    match exec_list_from(inner, 0, target, st)? {
                        Flow::Continue => {
                            pc += 1;
                            continue;
                        }
                        Flow::Branch(Some(next_lbl)) if has_label(cmds, &next_lbl) => {
                            seek_label = Some(next_lbl);
                            pc = 0;
                            continue;
                        }
                        other => return Ok(other),
                    }
                }
                _ => {
                    pc += 1;
                    continue;
                }
            }
        }
        if !cmd_matches(
            &mut cmds[pc],
            st.line_no,
            st.source,
            &st.pattern,
            &mut st.last_re,
        )? {
            pc += 1;
            continue;
        }
        match &mut cmds[pc].action {
            Action::Block(inner) => match exec_list(inner, st)? {
                Flow::Continue => {}
                Flow::Branch(Some(lbl)) if has_label(cmds, &lbl) => {
                    seek_label = Some(lbl);
                    pc = 0;
                    continue;
                }
                other => return Ok(other),
            },
            Action::Substitute {
                re,
                repl,
                global,
                nth,
                print,
                write_file,
            } => {
                if let Some(r) = re.clone() {
                    st.last_re = Some(r);
                }
                if let Some(ref active_re) = st.last_re {
                    let (new_s, did) = apply_substitute(&st.pattern, active_re, repl, *global, *nth);
                    if did {
                        st.pattern = new_s;
                        st.sub_done = true;
                        if *print {
                            writeln!(st.out, "{}", st.pattern)?;
                        }
                        if let Some(wf) = write_file {
                            let f = st.write_files.entry(wf.clone()).or_insert_with(|| {
                                OpenOptions::new()
                                    .write(true)
                                    .create(true)
                                    .truncate(true)
                                    .open(wf)
                                    .expect("cannot open w file")
                            });
                            writeln!(f, "{}", st.pattern)?;
                        }
                    }
                }
            }
            Action::Delete => return Ok(Flow::NextCycle),
            Action::DeleteFirstLine => {
                if let Some(nl) = st.pattern.find('\n') {
                    st.pattern = st.pattern[nl + 1..].to_string();
                    return Ok(Flow::RestartCycle);
                }
                return Ok(Flow::NextCycle);
            }
            Action::Print => writeln!(st.out, "{}", st.pattern)?,
            Action::PrintFirstLine => {
                let first = st.pattern.split('\n').next().unwrap_or("");
                writeln!(st.out, "{first}")?;
            }
            Action::List => {
                let mut col = 0usize;
                for ch in st.pattern.chars() {
                    let cp = ch as u32;
                    let esc: String = if cp <= 0xff {
                        let b = cp as u8;
                        match b {
                            0x07 => "\\a".to_string(),
                            0x08 => "\\b".to_string(),
                            0x0c => "\\f".to_string(),
                            0x0d => "\\r".to_string(),
                            0x09 => "\\t".to_string(),
                            0x0b => "\\v".to_string(),
                            0x20..=0x7e => (b as char).to_string(),
                            _ => format!("\\{b:03o}"),
                        }
                    } else {
                        let mut ubuf = [0u8; 4];
                        let s = ch.encode_utf8(&mut ubuf);
                        s.as_bytes().iter().map(|b| format!("\\{b:03o}")).collect()
                    };
                    if col + esc.len() >= 60 {
                        writeln!(st.out, "\\")?;
                        col = 0;
                    }
                    write!(st.out, "{esc}")?;
                    col += esc.len();
                }
                writeln!(st.out, "$")?;
            }
            Action::Quit(code) => return Ok(Flow::Quit(*code, !st.suppress_default)),
            Action::QuitNoPrint(code) => return Ok(Flow::Quit(*code, false)),
            Action::Append(txt) => st.append_queue.push(txt.clone()),
            Action::Insert(txt) => writeln!(st.out, "{txt}")?,
            Action::Change(txt) => {
                if !cmds[pc].in_range || st.source.is_last()? {
                    writeln!(st.out, "{txt}")?;
                }
                return Ok(Flow::NextCycle);
            }
            Action::Transliterate(src, dst) => {
                st.pattern = st
                    .pattern
                    .chars()
                    .map(|c| {
                        src.iter()
                            .position(|&s| s == c)
                            .map(|idx| dst[idx])
                            .unwrap_or(c)
                    })
                    .collect();
            }
            Action::LineNumber => writeln!(st.out, "{}", st.line_no)?,
            Action::Next => {
                if !st.suppress_default {
                    writeln!(st.out, "{}", st.pattern)?;
                }
                for a in st.append_queue.drain(..) {
                    writeln!(st.out, "{a}")?;
                }
                let Some((next_line, has_nl)) = st.source.next_line()? else {
                    return Ok(Flow::Quit(0, false));
                };
                st.line_no += 1;
                st.pattern = next_line;
                st.cur_has_nl = has_nl;
                st.sub_done = false;
            }
            Action::NextAppend => {
                for a in st.append_queue.drain(..) {
                    writeln!(st.out, "{a}")?;
                }
                let Some((next_line, has_nl)) = st.source.next_line()? else {
                    return Ok(Flow::Quit(0, false));
                };
                st.line_no += 1;
                st.pattern.push('\n');
                st.pattern.push_str(&next_line);
                st.cur_has_nl = has_nl;
            }
            Action::HoldCopy => st.hold = st.pattern.clone(),
            Action::HoldAppend => {
                st.hold.push('\n');
                st.hold.push_str(&st.pattern);
            }
            Action::GetCopy => st.pattern = st.hold.clone(),
            Action::GetAppend => {
                st.pattern.push('\n');
                st.pattern.push_str(&st.hold);
            }
            Action::Exchange => std::mem::swap(&mut st.pattern, &mut st.hold),
            Action::Label(_) => {}
            Action::Branch(lbl) => {
                if let Some(lbl_name) = lbl.clone() {
                    if has_label(cmds, &lbl_name) {
                        seek_label = Some(lbl_name);
                        pc = 0;
                        continue;
                    }
                    return Ok(Flow::Branch(Some(lbl_name)));
                }
                return Ok(Flow::Branch(None));
            }
            Action::BranchIfSub(lbl) => {
                if st.sub_done {
                    st.sub_done = false;
                    if let Some(lbl_name) = lbl.clone() {
                        if has_label(cmds, &lbl_name) {
                            seek_label = Some(lbl_name);
                            pc = 0;
                            continue;
                        }
                        return Ok(Flow::Branch(Some(lbl_name)));
                    }
                    return Ok(Flow::Branch(None));
                }
            }
            Action::BranchIfNoSub(lbl) => {
                if !st.sub_done {
                    if let Some(lbl_name) = lbl.clone() {
                        if has_label(cmds, &lbl_name) {
                            seek_label = Some(lbl_name);
                            pc = 0;
                            continue;
                        }
                        return Ok(Flow::Branch(Some(lbl_name)));
                    }
                    return Ok(Flow::Branch(None));
                }
            }
            Action::ReadFile(path) => {
                if let Ok(content) = fs::read_to_string(path) {
                    if !content.is_empty() {
                        let trimmed = content.strip_suffix('\n').unwrap_or(&content);
                        st.append_queue.push(trimmed.to_string());
                    }
                }
            }
            Action::WriteFile(path) => {
                let f = st.write_files.entry(path.clone()).or_insert_with(|| {
                    OpenOptions::new()
                        .write(true)
                        .create(true)
                        .truncate(true)
                        .open(path)
                        .expect("cannot open w file")
                });
                writeln!(f, "{}", st.pattern)?;
            }
        }
        pc += 1;
    }
    Ok(Flow::Continue)
}

fn preopen_write_files(cmds: &[Command], map: &mut HashMap<String, File>) -> io::Result<()> {
    for c in cmds {
        match &c.action {
            Action::WriteFile(wf) => {
                if !map.contains_key(wf) {
                    let f = OpenOptions::new()
                        .write(true)
                        .create(true)
                        .truncate(true)
                        .open(wf)?;
                    map.insert(wf.clone(), f);
                }
            }
            Action::Substitute {
                write_file: Some(wf),
                ..
            } => {
                if !map.contains_key(wf) {
                    let f = OpenOptions::new()
                        .write(true)
                        .create(true)
                        .truncate(true)
                        .open(wf)?;
                    map.insert(wf.clone(), f);
                }
            }
            Action::Block(inner) => preopen_write_files(inner, map)?,
            _ => {}
        }
    }
    Ok(())
}

fn run_script_source<W: Write>(
    source: &mut dyn LineSource,
    cmds: &mut [Command],
    suppress_default: bool,
    flush_each_line: bool,
    out: &mut W,
) -> io::Result<u8> {
    let mut write_files = HashMap::new();
    preopen_write_files(cmds, &mut write_files)?;
    let mut st = State {
        pattern: String::new(),
        cur_has_nl: true,
        hold: String::new(),
        line_no: 0,
        sub_done: false,
        suppress_default,
        last_re: None,
        append_queue: Vec::new(),
        write_files,
        out,
        source,
    };

    while let Some((line, has_nl)) = st.source.next_line()? {
        st.line_no += 1;
        st.pattern = line;
        st.cur_has_nl = has_nl;
        st.sub_done = false;

        loop {
            match exec_list(cmds, &mut st)? {
                Flow::Continue | Flow::Branch(_) => {
                    if !st.suppress_default {
                        if !st.cur_has_nl && st.source.is_last()? {
                            write!(st.out, "{}", st.pattern)?;
                        } else {
                            writeln!(st.out, "{}", st.pattern)?;
                        }
                    }
                    for a in st.append_queue.drain(..) {
                        writeln!(st.out, "{a}")?;
                    }
                    break;
                }
                Flow::NextCycle => {
                    for a in st.append_queue.drain(..) {
                        writeln!(st.out, "{a}")?;
                    }
                    break;
                }
                Flow::RestartCycle => continue,
                Flow::Quit(code, print_pat) => {
                    if print_pat {
                        if !st.cur_has_nl && st.source.is_last()? {
                            write!(st.out, "{}", st.pattern)?;
                        } else {
                            writeln!(st.out, "{}", st.pattern)?;
                        }
                    }
                    for a in st.append_queue.drain(..) {
                        writeln!(st.out, "{a}")?;
                    }
                    return Ok(code);
                }
            }
        }
        if flush_each_line {
            st.out.flush()?;
        }
    }
    Ok(0)
}

#[cfg(test)]
fn run_script<W: Write>(
    lines: &[String],
    trailing_nl: bool,
    cmds: &mut [Command],
    suppress_default: bool,
    out: &mut W,
) -> io::Result<u8> {
    let mut src = SliceSource::new(lines, trailing_nl, 0);
    run_script_source(&mut src, cmds, suppress_default, false, out)
}

fn read_all_lines<R: BufRead>(mut r: R) -> io::Result<(Vec<String>, bool)> {
    let mut lines = Vec::new();
    let mut buf = Vec::new();
    let mut trailing_nl = true;
    loop {
        buf.clear();
        let n = r.read_until(b'\n', &mut buf)?;
        if n == 0 {
            break;
        }
        if buf.ends_with(b"\n") {
            buf.pop();
            trailing_nl = true;
        } else {
            trailing_nl = false;
        }
        let line = match String::from_utf8(buf.clone()) {
            Ok(s) => s,
            Err(_) => buf.iter().map(|&b| b as char).collect(),
        };
        lines.push(line);
    }
    Ok((lines, trailing_nl))
}

pub fn run(args: &[OsString]) -> ExitCode {
    let mut ere = false;
    let mut suppress_default = false;
    let mut unbuffered = false;
    let mut inplace_ext: Option<String> = None;
    let mut inplace_global = false;
    let mut scripts: Vec<String> = Vec::new();
    let mut positional: Vec<OsString> = Vec::new();

    let mut i = 0;
    let mut parsing_opts = true;
    while i < args.len() {
        if parsing_opts {
            let b = args[i].as_bytes();
            if b == b"--" {
                parsing_opts = false;
                i += 1;
                continue;
            }
            if b.len() > 1 && b[0] == b'-' {
                let mut j = 1;
                while j < b.len() {
                    match b[j] {
                        b'E' | b'r' => ere = true,
                        b'n' => suppress_default = true,
                        b'a' | b'l' => {}
                        b'u' => unbuffered = true,
                        b'e' | b'f' | b'i' | b'I' => {
                            let opt = b[j];
                            let val = if j + 1 < b.len() {
                                String::from_utf8_lossy(&b[j + 1..]).into_owned()
                            } else if i + 1 < args.len() {
                                i += 1;
                                args[i].to_string_lossy().into_owned()
                            } else {
                                return usage();
                            };
                            match opt {
                                b'e' => scripts.push(val),
                                b'f' => {
                                    if val == "-" {
                                        let mut s = String::new();
                                        if let Err(e) = io::stdin().read_to_string(&mut s) {
                                            eprintln!("sed: stdin: {e}");
                                            return ExitCode::FAILURE;
                                        }
                                        scripts.push(s);
                                    } else {
                                        match fs::read_to_string(&val) {
                                            Ok(s) => scripts.push(s),
                                            Err(e) => {
                                                eprintln!("sed: {val}: {e}");
                                                return ExitCode::FAILURE;
                                            }
                                        }
                                    }
                                }
                                b'i' => {
                                    inplace_ext = Some(val);
                                    inplace_global = false;
                                }
                                b'I' => {
                                    inplace_ext = Some(val);
                                    inplace_global = true;
                                }
                                _ => unreachable!(),
                            }
                            break;
                        }
                        other => {
                            eprintln!("sed: illegal option -- {}", other as char);
                            return usage()
                        }
                    }
                    j += 1;
                }
                i += 1;
                continue;
            }
            parsing_opts = false;
        }
        positional.push(args[i].clone());
        i += 1;
    }

    if scripts.is_empty() {
        if positional.is_empty() {
            return usage();
        }
        scripts.push(positional.remove(0).to_string_lossy().into_owned());
    }

    let combined_script = scripts.join("\n");
    if combined_script.starts_with("#n") {
        suppress_default = true;
    }
    let chars: Vec<char> = combined_script.chars().collect();
    let mut pos = 0;
    let base_cmds = match parse_commands(&chars, &mut pos, ere, false) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("sed: {e}");
            return ExitCode::FAILURE;
        }
    };

    if let Some(ref ext) = inplace_ext {
        if positional.is_empty() {
            eprintln!("sed: -i may not be used with stdin");
            return ExitCode::FAILURE;
        }
        // Validate all targets are regular files (not symlinks)
        for file_os in &positional {
            let path = Path::new(file_os);
            match fs::symlink_metadata(path) {
                Ok(m) if !m.file_type().is_file() => {
                    eprintln!(
                        "sed: {}: in-place editing only works for regular files",
                        path.display()
                    );
                    return ExitCode::FAILURE;
                }
                Err(e) => {
                    eprintln!("sed: {}: {e}", path.display());
                    return ExitCode::FAILURE;
                }
                _ => {}
            }
        }
        if inplace_global {
            // -I: single continuous line-number / hold-space / range stream across files,
            // writing each line's output to the buffer of the file it came from.
            let mut all_lines = Vec::new();
            let mut file_of_line: Vec<usize> = Vec::new();
            for (fidx, file_os) in positional.iter().enumerate() {
                let path = Path::new(file_os);
                let (flines, _) = match File::open(path).and_then(|f| read_all_lines(BufReader::new(f)))
                {
                    Ok(l) => l,
                    Err(e) => {
                        eprintln!("sed: {}: {e}", path.display());
                        return ExitCode::FAILURE;
                    }
                };
                for _ in 0..flines.len() {
                    file_of_line.push(fidx);
                }
                all_lines.extend(flines);
            }
            let mut file_bufs: Vec<Vec<u8>> = vec![Vec::new(); positional.len()];
            let mut cmds = base_cmds.clone();
            let mut write_files = HashMap::new();
            if let Err(e) = preopen_write_files(&cmds, &mut write_files) {
                eprintln!("sed: {e}");
                return ExitCode::FAILURE;
            }
            let mut line_no = 0usize;
            let mut hold = String::new();
            let mut last_re: Option<SedRegex> = None;
            let mut line_idx = 0usize;
            while line_idx < all_lines.len() {
                let fidx = file_of_line[line_idx];
                line_no += 1;
                let mut slice_src = SliceSource::new(&all_lines, true, line_idx + 1);
                let mut st = State {
                    pattern: all_lines[line_idx].clone(),
                    cur_has_nl: true,
                    hold: std::mem::take(&mut hold),
                    line_no,
                    sub_done: false,
                    suppress_default,
                    last_re: last_re.take(),
                    append_queue: Vec::new(),
                    write_files: std::mem::take(&mut write_files),
                    out: &mut file_bufs[fidx],
                    source: &mut slice_src,
                };
                let mut quit_now = false;
                loop {
                    match exec_list(&mut cmds, &mut st) {
                        Ok(Flow::Continue | Flow::Branch(_)) => {
                            if !st.suppress_default {
                                let _ = writeln!(st.out, "{}", st.pattern);
                            }
                            for a in st.append_queue.drain(..) {
                                let _ = writeln!(st.out, "{a}");
                            }
                            break;
                        }
                        Ok(Flow::NextCycle) => {
                            for a in st.append_queue.drain(..) {
                                let _ = writeln!(st.out, "{a}");
                            }
                            break;
                        }
                        Ok(Flow::RestartCycle) => continue,
                        Ok(Flow::Quit(_, print_pat)) => {
                            if print_pat {
                                let _ = writeln!(st.out, "{}", st.pattern);
                            }
                            for a in st.append_queue.drain(..) {
                                let _ = writeln!(st.out, "{a}");
                            }
                            quit_now = true;
                            break;
                        }
                        Err(e) => {
                            eprintln!("sed: {e}");
                            return ExitCode::FAILURE;
                        }
                    }
                }
                hold = st.hold;
                line_no = st.line_no;
                last_re = st.last_re;
                write_files = st.write_files;
                line_idx = slice_src.idx;
                if quit_now {
                    break;
                }
            }
            for (fidx, file_os) in positional.iter().enumerate() {
                let path = Path::new(file_os);
                if !ext.is_empty() {
                    let mut bak = file_os.clone();
                    bak.push(ext);
                    if let Err(e) = fs::copy(path, &bak) {
                        eprintln!("sed: backup {}: {e}", Path::new(&bak).display());
                        return ExitCode::FAILURE;
                    }
                }
                if let Err(e) = fs::write(path, &file_bufs[fidx]) {
                    eprintln!("sed: {}: {e}", path.display());
                    return ExitCode::FAILURE;
                }
            }
            return ExitCode::SUCCESS;
        }
        for file_os in &positional {
            let path = Path::new(file_os);
            let f = match File::open(path) {
                Ok(f) => f,
                Err(e) => {
                    eprintln!("sed: {}: {e}", path.display());
                    return ExitCode::FAILURE;
                }
            };
            let mut src = StreamSource::new(vec![Box::new(BufReader::new(f))]);
            let mut out_buf = Vec::new();
            let mut cmds = base_cmds.clone();
            if let Err(e) = run_script_source(&mut src, &mut cmds, suppress_default, false, &mut out_buf) {
                eprintln!("sed: {}: {e}", path.display());
                return ExitCode::FAILURE;
            }
            drop(src);
            if !ext.is_empty() {
                let mut bak = file_os.clone();
                bak.push(ext);
                if let Err(e) = fs::copy(path, &bak) {
                    eprintln!("sed: backup {}: {e}", Path::new(&bak).display());
                    return ExitCode::FAILURE;
                }
            }
            if let Err(e) = fs::write(path, &out_buf) {
                eprintln!("sed: {}: {e}", path.display());
                return ExitCode::FAILURE;
            }
        }
        return ExitCode::SUCCESS;
    }

    let stdin = io::stdin();
    let mut readers: Vec<Box<dyn BufRead>> = Vec::new();
    if positional.is_empty() {
        let _ = enter_sandbox();
        readers.push(Box::new(BufReader::new(stdin.lock())));
    } else {
        for file_os in &positional {
            if file_os == "-" {
                readers.push(Box::new(BufReader::new(stdin.lock())));
            } else {
                let path = Path::new(file_os);
                match File::open(path) {
                    Ok(f) => readers.push(Box::new(BufReader::new(f))),
                    Err(e) => {
                        eprintln!("sed: {}: {e}", path.display());
                        return ExitCode::FAILURE;
                    }
                }
            }
        }
    }

    let stdout = io::stdout();
    let flush_each_line = unbuffered || stdout.is_terminal();
    let mut out = io::BufWriter::new(stdout.lock());
    let mut cmds = base_cmds;
    let mut source = StreamSource::new(readers);
    match run_script_source(&mut source, &mut cmds, suppress_default, flush_each_line, &mut out) {
        Ok(code) => {
            let _ = out.flush();
            ExitCode::from(code)
        }
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("sed: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn substitute_with_backrefs() {
        let chars: Vec<char> = r"s/\([a-z]*\)-\([0-9]*\)/\2:\1/g".chars().collect();
        let mut pos = 0;
        let mut cmds = parse_commands(&chars, &mut pos, false, false).unwrap();
        let lines = vec!["foo-123 bar-456".to_string()];
        let mut out = Vec::new();
        run_script(&lines, true, &mut cmds, false, &mut out).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "123:foo 456:bar\n");
    }
}
