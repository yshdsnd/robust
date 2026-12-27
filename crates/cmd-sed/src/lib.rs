use std::collections::HashMap;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::ExitCode;

use regex::{Captures, Regex, RegexBuilder};
use robust_core::enter_sandbox;

#[derive(Debug, Clone)]
enum Address {
    Line(usize),
    LastLine,
    Step(usize, usize), // first~step
    Regex(Regex),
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
        re: Option<Regex>,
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
}

fn usage() -> ExitCode {
    eprintln!("usage: sed [-Ealnru] command [file ...]");
    eprintln!("       sed [-Ealnr] [-e command] [-f command_file] [-I[extension]] [-i[extension]] [file ...]");
    ExitCode::FAILURE
}

fn compile_regex(pat: &str, ere: bool, ignore_case: bool) -> Result<Regex, String> {
    let p = if ere {
        pat.to_string()
    } else {
        robust_core::bre_to_ere(pat)
    };
    RegexBuilder::new(&p)
        .case_insensitive(ignore_case)
        .build()
        .map_err(|e| format!("RE error: {e}"))
}

fn read_delimited(chars: &[char], pos: &mut usize, delim: char) -> Result<String, String> {
    let mut out = String::new();
    while *pos < chars.len() {
        let c = chars[*pos];
        *pos += 1;
        if c == '\\' && *pos < chars.len() {
            let next = chars[*pos];
            *pos += 1;
            if next == delim {
                out.push(delim);
            } else if next == 'n' {
                out.push('\n');
            } else if next == 't' {
                out.push('\t');
            } else {
                out.push('\\');
                out.push(next);
            }
            continue;
        }
        if c == delim {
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
        '/' => {
            *pos += 1;
            let pat = read_delimited(chars, pos, '/')?;
            let re = compile_regex(&pat, ere, false)?;
            Ok(Some(Address::Regex(re)))
        }
        '\\' if *pos + 1 < chars.len() => {
            *pos += 1;
            let delim = chars[*pos];
            *pos += 1;
            let pat = read_delimited(chars, pos, delim)?;
            let re = compile_regex(&pat, ere, false)?;
            Ok(Some(Address::Regex(re)))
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
            negate = !negate;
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
                let pat = read_delimited(chars, pos, delim)?;
                let repl = read_delimited(chars, pos, delim)?;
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
                let src: Vec<char> = read_delimited(chars, pos, delim)?.chars().collect();
                let dst: Vec<char> = read_delimited(chars, pos, delim)?.chars().collect();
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

fn expand_replacement(repl: &str, caps: &Captures) -> String {
    let chars: Vec<char> = repl.chars().collect();
    let mut out = String::with_capacity(repl.len() + 8);
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '&' => {
                if let Some(m) = caps.get(0) {
                    out.push_str(m.as_str());
                }
            }
            '\\' if i + 1 < chars.len() => {
                i += 1;
                match chars[i] {
                    '0'..='9' => {
                        let idx = (chars[i] as u8 - b'0') as usize;
                        if let Some(m) = caps.get(idx) {
                            out.push_str(m.as_str());
                        }
                    }
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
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
    re: &Regex,
    repl: &str,
    global: bool,
    nth: Option<usize>,
) -> (String, bool) {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    let mut count = 0usize;
    let mut replaced = false;
    let target_nth = nth.unwrap_or(1);

    for caps in re.captures_iter(text) {
        let m = caps.get(0).unwrap();
        count += 1;
        let do_rep = if global {
            count >= target_nth
        } else {
            count == target_nth
        };
        if do_rep {
            out.push_str(&text[last..m.start()]);
            out.push_str(&expand_replacement(repl, &caps));
            last = m.end();
            replaced = true;
            if !global {
                break;
            }
        }
    }
    if replaced {
        out.push_str(&text[last..]);
        (out, true)
    } else {
        (text.to_string(), false)
    }
}

fn addr_matches(addr: &Address, line_no: usize, is_last: bool, pattern: &str) -> bool {
    match addr {
        Address::Line(n) => line_no == *n,
        Address::LastLine => is_last,
        Address::Step(first, step) => {
            if *step == 0 {
                line_no == *first
            } else {
                line_no >= *first && (line_no - *first) % *step == 0
            }
        }
        Address::Regex(re) => re.is_match(pattern),
    }
}

fn cmd_matches(cmd: &mut Command, line_no: usize, is_last: bool, pattern: &str) -> bool {
    let m = match &cmd.addr {
        AddrSpec::None => true,
        AddrSpec::Single(a) => addr_matches(a, line_no, is_last, pattern),
        AddrSpec::Range(a1, a2) => {
            if cmd.in_range {
                if addr_matches(a2, line_no, is_last, pattern) {
                    cmd.in_range = false;
                }
                true
            } else if addr_matches(a1, line_no, is_last, pattern) {
                if !matches!(a2, Address::Line(n) if *n <= line_no) {
                    cmd.in_range = true;
                }
                true
            } else {
                false
            }
        }
    };
    if cmd.negate { !m } else { m }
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
    hold: String,
    line_no: usize,
    is_last: bool,
    sub_done: bool,
    suppress_default: bool,
    last_re: Option<Regex>,
    append_queue: Vec<String>,
    write_files: HashMap<String, File>,
    out: &'a mut W,
    lines: &'a [String],
    line_idx: usize,
}

fn exec_list<W: Write>(cmds: &mut [Command], st: &mut State<'_, W>) -> io::Result<Flow> {
    let mut pc = 0usize;
    while pc < cmds.len() {
        if !cmd_matches(&mut cmds[pc], st.line_no, st.is_last, &st.pattern) {
            pc += 1;
            continue;
        }
        match &mut cmds[pc].action {
            Action::Block(inner) => match exec_list(inner, st)? {
                Flow::Continue => {}
                Flow::Branch(Some(lbl)) => {
                    if let Some(target) = cmds.iter().position(|c| matches!(&c.action, Action::Label(l) if l == &lbl)) {
                        pc = target + 1;
                        continue;
                    }
                    return Ok(Flow::Branch(Some(lbl)));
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
            Action::Quit(code) => return Ok(Flow::Quit(*code, !st.suppress_default)),
            Action::QuitNoPrint(code) => return Ok(Flow::Quit(*code, false)),
            Action::Append(txt) => st.append_queue.push(txt.clone()),
            Action::Insert(txt) => writeln!(st.out, "{txt}")?,
            Action::Change(txt) => {
                if !cmds[pc].in_range {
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
                if st.line_idx + 1 >= st.lines.len() {
                    return Ok(Flow::Quit(0, false));
                }
                st.line_idx += 1;
                st.line_no += 1;
                st.is_last = st.line_idx + 1 == st.lines.len();
                st.pattern = st.lines[st.line_idx].clone();
                st.sub_done = false;
            }
            Action::NextAppend => {
                if st.line_idx + 1 >= st.lines.len() {
                    return Ok(Flow::Quit(0, !st.suppress_default));
                }
                st.line_idx += 1;
                st.line_no += 1;
                st.is_last = st.line_idx + 1 == st.lines.len();
                st.pattern.push('\n');
                st.pattern.push_str(&st.lines[st.line_idx]);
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
                    if let Some(target) = cmds
                        .iter()
                        .position(|c| matches!(&c.action, Action::Label(l) if l == &lbl_name))
                    {
                        pc = target + 1;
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
                        if let Some(target) = cmds
                            .iter()
                            .position(|c| matches!(&c.action, Action::Label(l) if l == &lbl_name))
                        {
                            pc = target + 1;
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
                        if let Some(target) = cmds
                            .iter()
                            .position(|c| matches!(&c.action, Action::Label(l) if l == &lbl_name))
                        {
                            pc = target + 1;
                            continue;
                        }
                        return Ok(Flow::Branch(Some(lbl_name)));
                    }
                    return Ok(Flow::Branch(None));
                }
            }
            Action::ReadFile(path) => {
                if let Ok(content) = fs::read_to_string(path) {
                    let trimmed = content.strip_suffix('\n').unwrap_or(&content);
                    st.append_queue.push(trimmed.to_string());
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

fn run_script<W: Write>(
    lines: &[String],
    cmds: &mut [Command],
    suppress_default: bool,
    out: &mut W,
) -> io::Result<u8> {
    let mut st = State {
        pattern: String::new(),
        hold: String::new(),
        line_no: 0,
        is_last: false,
        sub_done: false,
        suppress_default,
        last_re: None,
        append_queue: Vec::new(),
        write_files: HashMap::new(),
        out,
        lines,
        line_idx: 0,
    };

    while st.line_idx < st.lines.len() {
        st.line_no += 1;
        st.is_last = st.line_idx + 1 == st.lines.len();
        st.pattern = st.lines[st.line_idx].clone();
        st.sub_done = false;

        loop {
            match exec_list(cmds, &mut st)? {
                Flow::Continue | Flow::Branch(_) => {
                    if !st.suppress_default {
                        writeln!(st.out, "{}", st.pattern)?;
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
                        writeln!(st.out, "{}", st.pattern)?;
                    }
                    for a in st.append_queue.drain(..) {
                        writeln!(st.out, "{a}")?;
                    }
                    return Ok(code);
                }
            }
        }
        st.line_idx += 1;
    }
    Ok(0)
}

fn read_all_lines<R: BufRead>(mut r: R) -> io::Result<Vec<String>> {
    let mut lines = Vec::new();
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let n = r.read_until(b'\n', &mut buf)?;
        if n == 0 {
            break;
        }
        if buf.ends_with(b"\n") {
            buf.pop();
        }
        lines.push(String::from_utf8_lossy(&buf).into_owned());
    }
    Ok(lines)
}

pub fn run(args: &[OsString]) -> ExitCode {
    let mut ere = false;
    let mut suppress_default = false;
    let mut inplace_ext: Option<String> = None;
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
                        b'a' | b'l' | b'u' => {}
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
                                b'f' => match fs::read_to_string(&val) {
                                    Ok(s) => scripts.push(s),
                                    Err(e) => {
                                        eprintln!("sed: {val}: {e}");
                                        return ExitCode::FAILURE;
                                    }
                                },
                                b'i' | b'I' => inplace_ext = Some(val),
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
        for file_os in &positional {
            let path = Path::new(file_os);
            let lines = match File::open(path).and_then(|f| read_all_lines(BufReader::new(f))) {
                Ok(l) => l,
                Err(e) => {
                    eprintln!("sed: {}: {e}", path.display());
                    return ExitCode::FAILURE;
                }
            };
            let mut out_buf = Vec::new();
            let mut cmds = base_cmds.clone();
            if let Err(e) = run_script(&lines, &mut cmds, suppress_default, &mut out_buf) {
                eprintln!("sed: {}: {e}", path.display());
                return ExitCode::FAILURE;
            }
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

    let mut all_lines = Vec::new();
    if positional.is_empty() {
        let _ = enter_sandbox();
        match read_all_lines(BufReader::new(io::stdin().lock())) {
            Ok(l) => all_lines = l,
            Err(e) => {
                eprintln!("sed: stdin: {e}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        for file_os in &positional {
            if file_os == "-" {
                match read_all_lines(BufReader::new(io::stdin().lock())) {
                    Ok(mut l) => all_lines.append(&mut l),
                    Err(e) => {
                        eprintln!("sed: stdin: {e}");
                        return ExitCode::FAILURE;
                    }
                }
            } else {
                let path = Path::new(file_os);
                match File::open(path).and_then(|f| read_all_lines(BufReader::new(f))) {
                    Ok(mut l) => all_lines.append(&mut l),
                    Err(e) => {
                        eprintln!("sed: {}: {e}", path.display());
                        return ExitCode::FAILURE;
                    }
                }
            }
        }
    }

    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());
    let mut cmds = base_cmds;
    match run_script(&all_lines, &mut cmds, suppress_default, &mut out) {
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
        run_script(&lines, &mut cmds, false, &mut out).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "123:foo 456:bar\n");
    }
}
