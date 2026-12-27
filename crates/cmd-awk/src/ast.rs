#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    Num(f64),
    Str(String),
    Regex(String),
    Ident(String),
    // Keywords
    Begin,
    End,
    If,
    Else,
    While,
    Do,
    For,
    In,
    Break,
    Continue,
    Next,
    Nextfile,
    Exit,
    Return,
    Delete,
    Function,
    Print,
    Printf,
    Getline,
    // Operators & punctuation
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Caret,
    PlusPlus,
    MinusMinus,
    Eq,
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,
    PercentEq,
    CaretEq,
    EqEq,
    NotEq,
    Lt,
    Le,
    Gt,
    Ge,
    Append, // >>
    AndAnd,
    OrOr,
    Bang,
    Tilde,
    NotTilde,
    Question,
    Colon,
    Dollar,
    Pipe,
    LParen,
    CallLParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Comma,
    Semi,
    Newline,
    Eof,
}

pub fn bytes_to_awk_str(bytes: &[u8]) -> String {
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_string();
    }
    let mut out = String::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match std::str::from_utf8(&bytes[i..]) {
            Ok(valid) => {
                out.push_str(valid);
                break;
            }
            Err(e) => {
                let valid_len = e.valid_up_to();
                if valid_len > 0 {
                    out.push_str(unsafe {
                        std::str::from_utf8_unchecked(&bytes[i..i + valid_len])
                    });
                    i += valid_len;
                }
                let err_len = e.error_len().unwrap_or(bytes.len() - i);
                for &b in &bytes[i..i + err_len] {
                    if b >= 0x80 {
                        out.push(char::from_u32(0xEF00 + b as u32).unwrap());
                    } else {
                        out.push(b as char);
                    }
                }
                i += err_len;
            }
        }
    }
    out
}

pub fn awk_str_to_bytes(s: &str) -> Vec<u8> {
    if !s.chars().any(|c| ('\u{ef80}'..='\u{efff}').contains(&c)) {
        return s.as_bytes().to_vec();
    }
    let mut buf = Vec::with_capacity(s.len());
    let mut cbuf = [0u8; 4];
    for c in s.chars() {
        let code = c as u32;
        if (0xEF80..=0xEFFF).contains(&code) {
            buf.push((code - 0xEF00) as u8);
        } else {
            buf.extend_from_slice(c.encode_utf8(&mut cbuf).as_bytes());
        }
    }
    buf
}

pub fn unescape_awk_str(s: &str) -> String {
    let mut out: Vec<u8> = Vec::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    let mut cbuf = [0u8; 4];
    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() {
            i += 1;
            match chars[i] {
                '\n' => {
                    // Escaped newline inside string literal is a line continuation
                    i += 1;
                }
                'n' => {
                    out.push(b'\n');
                    i += 1;
                }
                't' => {
                    out.push(b'\t');
                    i += 1;
                }
                'r' => {
                    out.push(b'\r');
                    i += 1;
                }
                'b' => {
                    out.push(0x08);
                    i += 1;
                }
                'f' => {
                    out.push(0x0c);
                    i += 1;
                }
                'a' => {
                    out.push(0x07);
                    i += 1;
                }
                'v' => {
                    out.push(0x0b);
                    i += 1;
                }
                '\\' => {
                    out.push(b'\\');
                    i += 1;
                }
                '"' => {
                    out.push(b'"');
                    i += 1;
                }
                '/' => {
                    out.push(b'/');
                    i += 1;
                }
                'x' => {
                    i += 1;
                    let mut hex = String::new();
                    while i < chars.len() && hex.len() < 2 && chars[i].is_ascii_hexdigit() {
                        hex.push(chars[i]);
                        i += 1;
                    }
                    if let Ok(v) = u8::from_str_radix(&hex, 16) {
                        out.push(v);
                    }
                }
                c if ('0'..='7').contains(&c) => {
                    let mut oct = String::new();
                    while i < chars.len() && oct.len() < 3 && ('0'..='7').contains(&chars[i]) {
                        oct.push(chars[i]);
                        i += 1;
                    }
                    if let Ok(v) = u16::from_str_radix(&oct, 8) {
                        out.push((v & 0xff) as u8);
                    }
                }
                other => {
                    out.extend_from_slice(other.encode_utf8(&mut cbuf).as_bytes());
                    i += 1;
                }
            }
        } else {
            out.extend_from_slice(chars[i].encode_utf8(&mut cbuf).as_bytes());
            i += 1;
        }
    }
    bytes_to_awk_str(&out)
}

fn can_end_expr(tok: Option<&Tok>) -> bool {
    matches!(
        tok,
        Some(
            Tok::Num(_)
                | Tok::Str(_)
                | Tok::Ident(_)
                | Tok::RParen
                | Tok::RBracket
                | Tok::PlusPlus
                | Tok::MinusMinus
        )
    )
}

pub fn lex(src: &str) -> Result<Vec<Tok>, String> {
    let chars: Vec<char> = src.chars().collect();
    let mut i = 0;
    let mut toks: Vec<Tok> = Vec::new();

    while i < chars.len() {
        let c = chars[i];
        if c == ' ' || c == '\t' || c == '\r' {
            i += 1;
            continue;
        }
        if c == '\\' && i + 1 < chars.len() && chars[i + 1] == '\n' {
            i += 2;
            continue;
        }
        if c == '#' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '\n' {
            toks.push(Tok::Newline);
            i += 1;
            continue;
        }

        // String literal
        if c == '"' {
            i += 1;
            let mut raw = String::new();
            while i < chars.len() && chars[i] != '"' {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    raw.push('\\');
                    raw.push(chars[i + 1]);
                    i += 2;
                } else {
                    raw.push(chars[i]);
                    i += 1;
                }
            }
            if i >= chars.len() {
                return Err("unterminated string".to_string());
            }
            i += 1;
            toks.push(Tok::Str(unescape_awk_str(&raw)));
            continue;
        }

        // Slash: division/div-assign or regex literal
        if c == '/' {
            if can_end_expr(toks.last()) {
                if chars.get(i + 1) == Some(&'=') {
                    toks.push(Tok::SlashEq);
                    i += 2;
                } else {
                    toks.push(Tok::Slash);
                    i += 1;
                }
                continue;
            } else {
                i += 1;
                let mut pat = String::new();
                let mut in_class = false;
                while i < chars.len() {
                    let ch = chars[i];
                    if ch == '\\' && i + 1 < chars.len() {
                        if chars[i + 1] == '/' {
                            pat.push('/');
                        } else {
                            pat.push('\\');
                            pat.push(chars[i + 1]);
                        }
                        i += 2;
                        continue;
                    }
                    if ch == '[' && !in_class {
                        in_class = true;
                        pat.push(ch);
                        i += 1;
                        continue;
                    }
                    if ch == ']' && in_class {
                        in_class = false;
                        pat.push(ch);
                        i += 1;
                        continue;
                    }
                    if ch == '/' && !in_class {
                        break;
                    }
                    pat.push(ch);
                    i += 1;
                }
                if i >= chars.len() {
                    return Err("unterminated regular expression".to_string());
                }
                i += 1;
                toks.push(Tok::Regex(pat));
                continue;
            }
        }

        // Number literal
        if c.is_ascii_digit()
            || (c == '.' && i + 1 < chars.len() && chars[i + 1].is_ascii_digit())
        {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            if i < chars.len() && chars[i] == '.' {
                i += 1;
                while i < chars.len() && chars[i].is_ascii_digit() {
                    i += 1;
                }
            }
            if i < chars.len() && (chars[i] == 'e' || chars[i] == 'E') {
                let save = i;
                i += 1;
                if i < chars.len() && (chars[i] == '+' || chars[i] == '-') {
                    i += 1;
                }
                if i < chars.len() && chars[i].is_ascii_digit() {
                    while i < chars.len() && chars[i].is_ascii_digit() {
                        i += 1;
                    }
                } else {
                    i = save;
                }
            }
            let num_str: String = chars[start..i].iter().collect();
            let v = num_str
                .parse::<f64>()
                .map_err(|e| format!("invalid number `{num_str}': {e}"))?;
            toks.push(Tok::Num(v));
            continue;
        }

        // Identifier / Keyword
        if c.is_ascii_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            let tok = match word.as_str() {
                "BEGIN" => Tok::Begin,
                "END" => Tok::End,
                "if" => Tok::If,
                "else" => Tok::Else,
                "while" => Tok::While,
                "do" => Tok::Do,
                "for" => Tok::For,
                "in" => Tok::In,
                "break" => Tok::Break,
                "continue" => Tok::Continue,
                "next" => Tok::Next,
                "nextfile" => Tok::Nextfile,
                "exit" => Tok::Exit,
                "return" => Tok::Return,
                "delete" => Tok::Delete,
                "function" | "func" => Tok::Function,
                "print" => Tok::Print,
                "printf" => Tok::Printf,
                "getline" => Tok::Getline,
                _ => Tok::Ident(word),
            };
            toks.push(tok);
            continue;
        }

        // Two-char operators
        let next = chars.get(i + 1).copied();
        let two = match (c, next) {
            ('+', Some('+')) => Some(Tok::PlusPlus),
            ('-', Some('-')) => Some(Tok::MinusMinus),
            ('+', Some('=')) => Some(Tok::PlusEq),
            ('-', Some('=')) => Some(Tok::MinusEq),
            ('*', Some('=')) => Some(Tok::StarEq),
            ('%', Some('=')) => Some(Tok::PercentEq),
            ('^', Some('=')) => Some(Tok::CaretEq),
            ('=', Some('=')) => Some(Tok::EqEq),
            ('!', Some('=')) => Some(Tok::NotEq),
            ('!', Some('~')) => Some(Tok::NotTilde),
            ('<', Some('=')) => Some(Tok::Le),
            ('>', Some('=')) => Some(Tok::Ge),
            ('>', Some('>')) => Some(Tok::Append),
            ('&', Some('&')) => Some(Tok::AndAnd),
            ('|', Some('|')) => Some(Tok::OrOr),
            _ => None,
        };
        if let Some(t) = two {
            toks.push(t);
            i += 2;
            continue;
        }

        // Single-char operators
        let one = match c {
            '+' => Tok::Plus,
            '-' => Tok::Minus,
            '*' => Tok::Star,
            '%' => Tok::Percent,
            '^' => Tok::Caret,
            '=' => Tok::Eq,
            '<' => Tok::Lt,
            '>' => Tok::Gt,
            '!' => Tok::Bang,
            '~' => Tok::Tilde,
            '?' => Tok::Question,
            ':' => Tok::Colon,
            '$' => Tok::Dollar,
            '|' => Tok::Pipe,
            '(' => {
                let adj_ident = matches!(toks.last(), Some(Tok::Ident(_)))
                    && i > 0
                    && (chars[i - 1].is_ascii_alphanumeric() || chars[i - 1] == '_');
                if adj_ident {
                    Tok::CallLParen
                } else {
                    Tok::LParen
                }
            }
            ')' => Tok::RParen,
            '{' => Tok::LBrace,
            '}' => Tok::RBrace,
            '[' => Tok::LBracket,
            ']' => Tok::RBracket,
            ',' => Tok::Comma,
            ';' => Tok::Semi,
            other => return Err(format!("unexpected character `{other}'")),
        };
        toks.push(one);
        i += 1;
    }

    toks.push(Tok::Eof);
    Ok(toks)
}

#[derive(Debug, Clone)]
pub enum Pattern {
    Always,
    Begin,
    End,
    Expr(Expr),
    Range(Expr, Expr),
}

#[derive(Debug, Clone)]
pub struct Rule {
    pub pattern: Pattern,
    pub action: Vec<Stmt>,
}

#[derive(Debug, Clone)]
pub struct FuncDef {
    pub name: String,
    pub params: Vec<String>,
    pub body: Vec<Stmt>,
}

#[derive(Debug, Clone)]
pub struct Program {
    pub funcs: Vec<FuncDef>,
    pub rules: Vec<Rule>,
}

#[derive(Debug, Clone)]
pub enum Redirect {
    Write(Expr),
    Append(Expr),
    Pipe(Expr),
}

#[derive(Debug, Clone)]
pub enum Stmt {
    Empty,
    Block(Vec<Stmt>),
    Expr(Expr),
    If {
        cond: Expr,
        then_b: Box<Stmt>,
        else_b: Option<Box<Stmt>>,
    },
    While {
        cond: Expr,
        body: Box<Stmt>,
    },
    DoWhile {
        body: Box<Stmt>,
        cond: Expr,
    },
    For {
        init: Option<Box<Stmt>>,
        cond: Option<Expr>,
        step: Option<Box<Stmt>>,
        body: Box<Stmt>,
    },
    ForIn {
        var: String,
        array: String,
        body: Box<Stmt>,
    },
    Break,
    Continue,
    Next,
    Nextfile,
    Exit(Option<Expr>),
    Return(Option<Expr>),
    Delete {
        array: String,
        indices: Option<Vec<Expr>>,
    },
    Print {
        args: Vec<Expr>,
        redir: Option<Redirect>,
    },
    Printf {
        args: Vec<Expr>,
        redir: Option<Redirect>,
    },
}

#[derive(Debug, Clone, Copy)]
pub enum AssignOp {
    Set,
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Pow,
}

#[derive(Debug, Clone, Copy)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Pow,
    Concat,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Match,
    NotMatch,
    And,
    Or,
}

#[derive(Debug, Clone)]
pub enum LVal {
    Var(String),
    ArrayElem(String, Vec<Expr>),
    Field(Box<Expr>),
}

#[derive(Debug, Clone)]
pub enum GetlineSource {
    Stdin,
    File(Box<Expr>),
    Pipe(Box<Expr>),
}

#[derive(Debug, Clone)]
pub enum Expr {
    Num(f64),
    Str(String),
    Regex(String),
    LVal(LVal),
    Neg(Box<Expr>),
    Pos(Box<Expr>),
    Not(Box<Expr>),
    PreInc(LVal),
    PreDec(LVal),
    PostInc(LVal),
    PostDec(LVal),
    Assign(LVal, AssignOp, Box<Expr>),
    Bin(BinOp, Box<Expr>, Box<Expr>),
    Ternary(Box<Expr>, Box<Expr>, Box<Expr>),
    In(Vec<Expr>, String),
    Call(String, Vec<Expr>),
    Getline {
        target: Option<LVal>,
        source: GetlineSource,
    },
}
