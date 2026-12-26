//! Lexer and AST definitions for `rosh` (ROBUST Shell).

use std::collections::VecDeque;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tok {
    Word(String),
    IoNumber(i32),
    Pipe,       // |
    OrIf,       // ||
    AndIf,      // &&
    Amp,        // &
    Semi,       // ;
    DSemi,      // ;;
    SemiAmp,    // ;&
    LParen,     // (
    RParen,     // )
    Less,       // <
    Great,      // >
    DGreat,     // >>
    Clobber,    // >|
    LessGreat,  // <>
    LessAnd,    // <&
    GreatAnd,   // >&
    DLess,      // <<
    DLessDash,  // <<-
    TLess,      // <<<
    Heredoc(String, bool), // (body, expand)
    Newline,
    Eof,
}

#[derive(Debug, Clone)]
pub enum RedirKind {
    In(String),              // < word
    Out(String),             // > word
    Append(String),          // >> word
    Clobber(String),         // >| word
    InOut(String),           // <> word
    DupIn(String),           // <& word
    DupOut(String),          // >& word
    Heredoc(String, bool),   // (body, expand)
    HereString(String),      // <<< word
}

#[derive(Debug, Clone)]
pub struct Redir {
    pub fd: Option<i32>,
    pub kind: RedirKind,
}

#[derive(Debug, Clone)]
pub struct List {
    pub items: Vec<ListItem>,
}

#[derive(Debug, Clone)]
pub struct ListItem {
    pub and_or: AndOr,
    pub background: bool,
}

#[derive(Debug, Clone)]
pub struct AndOr {
    pub first: Pipeline,
    pub rest: Vec<(bool, Pipeline)>, // (is_and, pipeline)
}

#[derive(Debug, Clone)]
pub struct Pipeline {
    pub negated: bool,
    pub commands: Vec<Command>,
}

#[derive(Debug, Clone)]
pub enum Command {
    Simple {
        assigns: Vec<(String, String)>,
        words: Vec<String>,
        redirs: Vec<Redir>,
    },
    Subshell(List, Vec<Redir>),
    BraceGroup(List, Vec<Redir>),
    If {
        branches: Vec<(List, List)>, // (cond, body)
        else_body: Option<List>,
        redirs: Vec<Redir>,
    },
    For {
        var: String,
        words: Option<Vec<String>>, // None => "$@"
        body: List,
        redirs: Vec<Redir>,
    },
    While {
        cond: List,
        body: List,
        until: bool,
        redirs: Vec<Redir>,
    },
    Case {
        word: String,
        arms: Vec<(Vec<String>, List, bool)>, // (patterns, body, fallthrough)
        redirs: Vec<Redir>,
    },
    FuncDef {
        name: String,
        body: Box<Command>,
    },
}

struct PendingHeredoc {
    delim: String,
    strip_tabs: bool,
    expand: bool,
    tok_index: usize,
}

/// Remove shell quotes from a heredoc delimiter and report whether any quote was present.
fn strip_heredoc_delim(raw: &str) -> (String, bool) {
    let mut out = String::new();
    let mut quoted = false;
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '\\' if i + 1 < chars.len() => {
                quoted = true;
                out.push(chars[i + 1]);
                i += 2;
            }
            '\'' => {
                quoted = true;
                i += 1;
                while i < chars.len() && chars[i] != '\'' {
                    out.push(chars[i]);
                    i += 1;
                }
                if i < chars.len() {
                    i += 1;
                }
            }
            '"' => {
                quoted = true;
                i += 1;
                while i < chars.len() && chars[i] != '"' {
                    if chars[i] == '\\' && i + 1 < chars.len() {
                        out.push(chars[i + 1]);
                        i += 2;
                    } else {
                        out.push(chars[i]);
                        i += 1;
                    }
                }
                if i < chars.len() {
                    i += 1;
                }
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    (out, quoted)
}

pub fn lex(src: &str) -> Result<Vec<Tok>, String> {
    let chars: Vec<char> = src.chars().collect();
    let n = chars.len();
    let mut i = 0;
    let mut toks: Vec<Tok> = Vec::new();
    let mut pending_heredocs: VecDeque<PendingHeredoc> = VecDeque::new();
    let mut expect_heredoc_delim: Option<bool> = None; // Some(strip_tabs)

    while i < n {
        let c = chars[i];

        // Skip horizontal whitespace
        if c == ' ' || c == '\t' || c == '\r' {
            i += 1;
            continue;
        }

        // Line continuation
        if c == '\\' && i + 1 < n && chars[i + 1] == '\n' {
            i += 2;
            continue;
        }

        // Comment
        if c == '#' {
            while i < n && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }

        // Newline (+ consume pending heredoc bodies)
        if c == '\n' {
            toks.push(Tok::Newline);
            i += 1;
            while let Some(hd) = pending_heredocs.pop_front() {
                let mut body = String::new();
                while i < n {
                    let line_start = i;
                    while i < n && chars[i] != '\n' {
                        i += 1;
                    }
                    let line: String = chars[line_start..i].iter().collect();
                    if i < n && chars[i] == '\n' {
                        i += 1;
                    }
                    let check = if hd.strip_tabs {
                        line.trim_start_matches('\t')
                    } else {
                        line.as_str()
                    };
                    if check == hd.delim {
                        break;
                    }
                    body.push_str(check);
                    body.push('\n');
                }
                toks[hd.tok_index] = Tok::Heredoc(body, hd.expand);
            }
            continue;
        }

        // Operators
        let next = chars.get(i + 1).copied();
        let next2 = chars.get(i + 2).copied();
        if let Some((tok, adv)) = match (c, next, next2) {
            ('<', Some('<'), Some('<')) => Some((Tok::TLess, 3)),
            ('<', Some('<'), Some('-')) => Some((Tok::DLessDash, 3)),
            ('<', Some('<'), _) => Some((Tok::DLess, 2)),
            ('>', Some('>'), _) => Some((Tok::DGreat, 2)),
            ('>', Some('|'), _) => Some((Tok::Clobber, 2)),
            ('<', Some('>'), _) => Some((Tok::LessGreat, 2)),
            ('<', Some('&'), _) => Some((Tok::LessAnd, 2)),
            ('>', Some('&'), _) => Some((Tok::GreatAnd, 2)),
            ('|', Some('|'), _) => Some((Tok::OrIf, 2)),
            ('&', Some('&'), _) => Some((Tok::AndIf, 2)),
            (';', Some(';'), _) => Some((Tok::DSemi, 2)),
            (';', Some('&'), _) => Some((Tok::SemiAmp, 2)),
            ('|', _, _) => Some((Tok::Pipe, 1)),
            ('&', _, _) => Some((Tok::Amp, 1)),
            (';', _, _) => Some((Tok::Semi, 1)),
            ('(', _, _) => Some((Tok::LParen, 1)),
            (')', _, _) => Some((Tok::RParen, 1)),
            ('<', _, _) => Some((Tok::Less, 1)),
            ('>', _, _) => Some((Tok::Great, 1)),
            _ => None,
        } {
            if matches!(tok, Tok::DLess | Tok::DLessDash) {
                expect_heredoc_delim = Some(matches!(tok, Tok::DLessDash));
            }
            toks.push(tok);
            i += adv;
            continue;
        }

        // Word token (preserves quotes, $(...), $((...)), ${...}, `...`)
        let word = lex_word(&chars, &mut i)?;

        if let Some(strip_tabs) = expect_heredoc_delim.take() {
            let (delim, quoted) = strip_heredoc_delim(&word);
            let tok_index = toks.len();
            toks.push(Tok::Heredoc(String::new(), !quoted));
            pending_heredocs.push_back(PendingHeredoc {
                delim,
                strip_tabs,
                expand: !quoted,
                tok_index,
            });
            continue;
        }

        // Check for IO_NUMBER immediately before `<` or `>`
        if word.chars().all(|ch| ch.is_ascii_digit())
            && matches!(chars.get(i), Some('<' | '>'))
        {
            if let Ok(fd) = word.parse::<i32>() {
                toks.push(Tok::IoNumber(fd));
                continue;
            }
        }

        toks.push(Tok::Word(word));
    }

    toks.push(Tok::Eof);
    Ok(toks)
}

fn lex_word(chars: &[char], i: &mut usize) -> Result<String, String> {
    let n = chars.len();
    let mut out = String::new();

    while *i < n {
        let c = chars[*i];
        if matches!(c, ' ' | '\t' | '\r' | '\n' | '|' | '&' | ';' | '(' | ')' | '<' | '>') {
            break;
        }
        match c {
            '\\' => {
                if *i + 1 < n && chars[*i + 1] == '\n' {
                    *i += 2;
                    continue;
                }
                out.push('\\');
                *i += 1;
                if *i < n {
                    out.push(chars[*i]);
                    *i += 1;
                }
            }
            '\'' => {
                out.push('\'');
                *i += 1;
                while *i < n && chars[*i] != '\'' {
                    out.push(chars[*i]);
                    *i += 1;
                }
                if *i >= n {
                    return Err("unterminated single quote".to_string());
                }
                out.push('\'');
                *i += 1;
            }
            '"' => {
                out.push('"');
                *i += 1;
                while *i < n && chars[*i] != '"' {
                    let ch = chars[*i];
                    if ch == '\\' && *i + 1 < n {
                        if chars[*i + 1] == '\n' {
                            *i += 2;
                            continue;
                        }
                        out.push('\\');
                        out.push(chars[*i + 1]);
                        *i += 2;
                    } else if ch == '$' {
                        lex_dollar(chars, i, &mut out)?;
                    } else if ch == '`' {
                        lex_backtick(chars, i, &mut out)?;
                    } else {
                        out.push(ch);
                        *i += 1;
                    }
                }
                if *i >= n {
                    return Err("unterminated double quote".to_string());
                }
                out.push('"');
                *i += 1;
            }
            '$' => {
                lex_dollar(chars, i, &mut out)?;
            }
            '`' => {
                lex_backtick(chars, i, &mut out)?;
            }
            _ => {
                out.push(c);
                *i += 1;
            }
        }
    }

    Ok(out)
}

fn lex_dollar(chars: &[char], i: &mut usize, out: &mut String) -> Result<(), String> {
    let n = chars.len();
    out.push('$');
    *i += 1;
    if *i >= n {
        return Ok(());
    }
    match chars[*i] {
        '\'' => {
            // ANSI-C quoting: $'...'
            out.push('\'');
            *i += 1;
            while *i < n && chars[*i] != '\'' {
                if chars[*i] == '\\' && *i + 1 < n {
                    out.push('\\');
                    out.push(chars[*i + 1]);
                    *i += 2;
                } else {
                    out.push(chars[*i]);
                    *i += 1;
                }
            }
            if *i >= n {
                return Err("unterminated $'...' string".to_string());
            }
            out.push('\'');
            *i += 1;
            return Ok(());
        }
        '(' => {
            if *i + 1 < n && chars[*i + 1] == '(' {
                // Arithmetic $(( ... ))
                out.push_str("((");
                *i += 2;
                let mut depth = 0usize;
                while *i < n {
                    if chars[*i] == ')' && *i + 1 < n && chars[*i + 1] == ')' && depth == 0 {
                        out.push_str("))");
                        *i += 2;
                        return Ok(());
                    }
                    if chars[*i] == '(' {
                        depth += 1;
                    } else if chars[*i] == ')' && depth > 0 {
                        depth -= 1;
                    }
                    out.push(chars[*i]);
                    *i += 1;
                }
                return Err("unterminated arithmetic expansion $((...))".to_string());
            }
            // Command substitution $( ... )
            out.push('(');
            *i += 1;
            let body = scan_cmd_subst_body(chars, i)?;
            out.push_str(&body);
            out.push(')');
        }
        '{' => {
            out.push('{');
            *i += 1;
            let mut depth = 1usize;
            while *i < n && depth > 0 {
                let ch = chars[*i];
                if ch == '\\' && *i + 1 < n {
                    out.push('\\');
                    out.push(chars[*i + 1]);
                    *i += 2;
                } else if ch == '\'' {
                    out.push('\'');
                    *i += 1;
                    while *i < n && chars[*i] != '\'' {
                        out.push(chars[*i]);
                        *i += 1;
                    }
                    if *i < n {
                        out.push('\'');
                        *i += 1;
                    }
                } else if ch == '"' {
                    out.push('"');
                    *i += 1;
                    while *i < n && chars[*i] != '"' {
                        if chars[*i] == '\\' && *i + 1 < n {
                            out.push('\\');
                            out.push(chars[*i + 1]);
                            *i += 2;
                        } else {
                            out.push(chars[*i]);
                            *i += 1;
                        }
                    }
                    if *i < n {
                        out.push('"');
                        *i += 1;
                    }
                } else {
                    if ch == '{' {
                        depth += 1;
                    } else if ch == '}' {
                        depth -= 1;
                    }
                    out.push(ch);
                    *i += 1;
                }
            }
            if depth != 0 {
                return Err("unterminated parameter expansion ${...}".to_string());
            }
        }
        _ => {}
    }
    Ok(())
}

fn lex_backtick(chars: &[char], i: &mut usize, out: &mut String) -> Result<(), String> {
    let n = chars.len();
    out.push('`');
    *i += 1;
    while *i < n && chars[*i] != '`' {
        if chars[*i] == '\\' && *i + 1 < n {
            out.push('\\');
            out.push(chars[*i + 1]);
            *i += 2;
        } else {
            out.push(chars[*i]);
            *i += 1;
        }
    }
    if *i >= n {
        return Err("unterminated backtick command substitution".to_string());
    }
    out.push('`');
    *i += 1;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaseScanState {
    ExpectIn,
    InPattern,
    InBody,
}

/// Scan the body of `$( ... )` starting immediately after `$(`, consuming the matching `)`.
/// Correctly handles quotes, comments, nested `$(...)`, and `case ... in pat) ... ;; esac`
/// so that pattern-closing `)` inside `case` does not terminate the command substitution.
pub fn scan_cmd_subst_body(chars: &[char], i: &mut usize) -> Result<String, String> {
    let n = chars.len();
    let start = *i;
    let mut depth = 1usize;
    let mut case_stack: Vec<CaseScanState> = Vec::new();
    let mut at_word_boundary = true;

    while *i < n && depth > 0 {
        let ch = chars[*i];
        match ch {
            '\\' if *i + 1 < n => {
                *i += 2;
                at_word_boundary = false;
            }
            '\'' => {
                *i += 1;
                while *i < n && chars[*i] != '\'' {
                    *i += 1;
                }
                if *i < n {
                    *i += 1;
                }
                at_word_boundary = false;
            }
            '"' => {
                *i += 1;
                while *i < n && chars[*i] != '"' {
                    if chars[*i] == '\\' && *i + 1 < n {
                        *i += 2;
                    } else {
                        *i += 1;
                    }
                }
                if *i < n {
                    *i += 1;
                }
                at_word_boundary = false;
            }
            '#' if at_word_boundary => {
                while *i < n && chars[*i] != '\n' {
                    *i += 1;
                }
                at_word_boundary = true;
            }
            ';' if *i + 1 < n && matches!(chars[*i + 1], ';' | '&') => {
                if let Some(st) = case_stack.last_mut() {
                    if *st == CaseScanState::InBody {
                        *st = CaseScanState::InPattern;
                    }
                }
                *i += 2;
                at_word_boundary = true;
            }
            '(' => {
                // Optional leading `(` in case pattern does not increase paren depth
                if case_stack.last() == Some(&CaseScanState::InPattern) {
                    *i += 1;
                } else {
                    depth += 1;
                    *i += 1;
                }
                at_word_boundary = true;
            }
            ')' => {
                if case_stack.last() == Some(&CaseScanState::InPattern) {
                    *case_stack.last_mut().unwrap() = CaseScanState::InBody;
                    *i += 1;
                    at_word_boundary = true;
                } else {
                    depth -= 1;
                    if depth == 0 {
                        let body: String = chars[start..*i].iter().collect();
                        *i += 1; // consume closing `)`
                        return Ok(body);
                    }
                    *i += 1;
                    at_word_boundary = true;
                }
            }
            c if c.is_ascii_alphabetic() && at_word_boundary => {
                let wstart = *i;
                while *i < n && (chars[*i].is_ascii_alphanumeric() || chars[*i] == '_') {
                    *i += 1;
                }
                let next_delim = *i >= n
                    || matches!(
                        chars[*i],
                        ' ' | '\t' | '\r' | '\n' | ';' | '|' | '&' | '(' | ')' | '<' | '>'
                    );
                if next_delim {
                    let word: String = chars[wstart..*i].iter().collect();
                    match word.as_str() {
                        "case" => case_stack.push(CaseScanState::ExpectIn),
                        "in" => {
                            if case_stack.last() == Some(&CaseScanState::ExpectIn) {
                                *case_stack.last_mut().unwrap() = CaseScanState::InPattern;
                            }
                        }
                        "esac" => {
                            let _ = case_stack.pop();
                        }
                        _ => {}
                    }
                }
                at_word_boundary = false;
            }
            ' ' | '\t' | '\r' | '\n' | ';' | '|' | '&' | '{' | '}' => {
                *i += 1;
                at_word_boundary = true;
            }
            _ => {
                *i += 1;
                at_word_boundary = false;
            }
        }
    }

    Err("unterminated command substitution $(...)".to_string())
}
