use std::cmp::Ordering;
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::io::{self, BufRead, Read, Write};
use std::process::ExitCode;

use cmd_dc::bigdec::BigDec;

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(String),
    Str(String),
    Ident(String),
    // Keywords
    If,
    Else,
    While,
    For,
    Break,
    Continue,
    Return,
    Define,
    Auto,
    Quit,
    Print,
    Scale,
    Ibase,
    Obase,
    Last,
    Sqrt,
    Length,
    Read,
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
    AndAnd,
    OrOr,
    Bang,
    LParen,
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

fn lex(src: &str) -> Result<Vec<Tok>, String> {
    let chars: Vec<char> = src.chars().collect();
    let mut i = 0;
    let mut toks = Vec::new();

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
        if c == '\n' {
            toks.push(Tok::Newline);
            i += 1;
            continue;
        }
        if c == '#' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && i + 1 < chars.len() && chars[i + 1] == '*' {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            if i + 1 >= chars.len() {
                return Err("unterminated comment".to_string());
            }
            i += 2;
            continue;
        }
        if c == '"' {
            i += 1;
            let mut s = String::new();
            while i < chars.len() && chars[i] != '"' {
                s.push(chars[i]);
                i += 1;
            }
            if i >= chars.len() {
                return Err("unterminated string".to_string());
            }
            i += 1;
            toks.push(Tok::Str(s));
            continue;
        }

        // Number: digits 0-9, A-F, or '.' followed by digit/hex
        if c.is_ascii_digit()
            || matches!(c, 'A'..='F')
            || (c == '.'
                && i + 1 < chars.len()
                && (chars[i + 1].is_ascii_digit() || matches!(chars[i + 1], 'A'..='F')))
        {
            let start = i;
            let mut seen_dot = false;
            while i < chars.len() {
                let ch = chars[i];
                if ch.is_ascii_digit() || matches!(ch, 'A'..='F') {
                    i += 1;
                } else if ch == '.' && !seen_dot {
                    seen_dot = true;
                    i += 1;
                } else if ch == '\\' && i + 1 < chars.len() && chars[i + 1] == '\n' {
                    i += 2;
                } else {
                    break;
                }
            }
            let num: String = chars[start..i]
                .iter()
                .filter(|&&ch| ch != '\\' && ch != '\n')
                .collect();
            toks.push(Tok::Num(num));
            continue;
        }

        // Bare '.' is alias for `last`
        if c == '.' {
            i += 1;
            toks.push(Tok::Last);
            continue;
        }

        // Identifier / keyword (lowercase letters, digits, '_')
        if c.is_ascii_lowercase() || c == '_' {
            let start = i;
            while i < chars.len()
                && (chars[i].is_ascii_lowercase()
                    || chars[i].is_ascii_digit()
                    || chars[i] == '_')
            {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            let tok = match word.as_str() {
                "if" => Tok::If,
                "else" => Tok::Else,
                "while" => Tok::While,
                "for" => Tok::For,
                "break" => Tok::Break,
                "continue" => Tok::Continue,
                "return" => Tok::Return,
                "define" => Tok::Define,
                "auto" => Tok::Auto,
                "quit" | "halt" => Tok::Quit,
                "print" => Tok::Print,
                "scale" => Tok::Scale,
                "ibase" => Tok::Ibase,
                "obase" => Tok::Obase,
                "last" => Tok::Last,
                "sqrt" => Tok::Sqrt,
                "length" => Tok::Length,
                "read" => Tok::Read,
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
            ('/', Some('=')) => Some(Tok::SlashEq),
            ('%', Some('=')) => Some(Tok::PercentEq),
            ('^', Some('=')) => Some(Tok::CaretEq),
            ('=', Some('=')) => Some(Tok::EqEq),
            ('!', Some('=')) => Some(Tok::NotEq),
            ('<', Some('=')) => Some(Tok::Le),
            ('>', Some('=')) => Some(Tok::Ge),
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
            '/' => Tok::Slash,
            '%' => Tok::Percent,
            '^' => Tok::Caret,
            '=' => Tok::Eq,
            '<' => Tok::Lt,
            '>' => Tok::Gt,
            '!' => Tok::Bang,
            '(' => Tok::LParen,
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
enum LVal {
    Var(String),
    ArrayElem(String, Box<Expr>),
    Scale,
    Ibase,
    Obase,
    Last,
}

#[derive(Debug, Clone, Copy)]
enum AssignOp {
    Set,
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Pow,
}

#[derive(Debug, Clone, Copy)]
enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Pow,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

#[derive(Debug, Clone)]
enum Expr {
    Num(String),
    LVal(LVal),
    Neg(Box<Expr>),
    Not(Box<Expr>),
    PreInc(LVal),
    PreDec(LVal),
    PostInc(LVal),
    PostDec(LVal),
    Bin(BinOp, Box<Expr>, Box<Expr>),
    Assign(LVal, AssignOp, Box<Expr>),
    Paren(Box<Expr>),
    Sqrt(Box<Expr>),
    Length(Box<Expr>),
    ScaleOf(Box<Expr>),
    Read,
    Call(String, Vec<Expr>),
}

#[derive(Debug, Clone)]
enum PrintItem {
    Str(String),
    Expr(Expr),
}

#[derive(Debug, Clone)]
enum Stmt {
    Block(Vec<Stmt>),
    Expr(Expr),
    PrintStr(String),
    Print(Vec<PrintItem>),
    If {
        cond: Expr,
        then_b: Box<Stmt>,
        else_b: Option<Box<Stmt>>,
    },
    While {
        cond: Expr,
        body: Box<Stmt>,
    },
    For {
        init: Option<Expr>,
        cond: Option<Expr>,
        step: Option<Expr>,
        body: Box<Stmt>,
    },
    Break,
    Continue,
    Return(Option<Expr>),
    Quit,
}

#[derive(Debug, Clone)]
struct FuncDef {
    name: String,
    params: Vec<(String, bool)>, // (name, is_array)
    autos: Vec<(String, bool)>,
    body: Vec<Stmt>,
}

enum TopItem {
    Func(FuncDef),
    Stmt(Stmt),
}

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
}

impl Parser {
    fn new(toks: Vec<Tok>) -> Self {
        Self { toks, pos: 0 }
    }

    fn peek(&self) -> &Tok {
        self.toks.get(self.pos).unwrap_or(&Tok::Eof)
    }

    fn bump(&mut self) -> Tok {
        let t = self.peek().clone();
        if self.pos < self.toks.len() {
            self.pos += 1;
        }
        t
    }

    fn skip_newlines(&mut self) {
        while *self.peek() == Tok::Newline {
            self.bump();
        }
    }

    fn skip_seps(&mut self) {
        while matches!(self.peek(), Tok::Semi | Tok::Newline) {
            self.bump();
        }
    }

    fn expect(&mut self, expected: &Tok) -> Result<(), String> {
        if self.peek() == expected {
            self.bump();
            Ok(())
        } else {
            Err(format!("expected {expected:?}, found {:?}", self.peek()))
        }
    }

    fn parse_program(&mut self) -> Result<Vec<TopItem>, String> {
        let mut items = Vec::new();
        self.skip_seps();
        while *self.peek() != Tok::Eof {
            if *self.peek() == Tok::Define {
                items.push(TopItem::Func(self.parse_func_def()?));
            } else {
                items.push(TopItem::Stmt(self.parse_stmt()?));
            }
            self.skip_seps();
        }
        Ok(items)
    }

    fn parse_var_decl_list(&mut self, stop: &Tok) -> Result<Vec<(String, bool)>, String> {
        let mut list = Vec::new();
        if self.peek() == stop {
            return Ok(list);
        }
        loop {
            let name = match self.bump() {
                Tok::Ident(s) => s,
                other => return Err(format!("expected identifier, found {other:?}")),
            };
            let is_array = if *self.peek() == Tok::LBracket {
                self.bump();
                self.expect(&Tok::RBracket)?;
                true
            } else {
                false
            };
            list.push((name, is_array));
            if *self.peek() == Tok::Comma {
                self.bump();
            } else {
                break;
            }
        }
        Ok(list)
    }

    fn parse_func_def(&mut self) -> Result<FuncDef, String> {
        self.expect(&Tok::Define)?;
        let name = match self.bump() {
            Tok::Ident(s) => s,
            other => return Err(format!("expected function name, found {other:?}")),
        };
        self.expect(&Tok::LParen)?;
        let params = self.parse_var_decl_list(&Tok::RParen)?;
        self.expect(&Tok::RParen)?;
        self.skip_newlines();
        self.expect(&Tok::LBrace)?;
        self.skip_seps();
        let mut autos = Vec::new();
        while *self.peek() == Tok::Auto {
            self.bump();
            let more = self.parse_var_decl_list(&Tok::Semi)?;
            autos.extend(more);
            self.skip_seps();
        }
        let mut body = Vec::new();
        while *self.peek() != Tok::RBrace && *self.peek() != Tok::Eof {
            body.push(self.parse_stmt()?);
            self.skip_seps();
        }
        self.expect(&Tok::RBrace)?;
        Ok(FuncDef {
            name,
            params,
            autos,
            body,
        })
    }

    fn parse_stmt(&mut self) -> Result<Stmt, String> {
        match self.peek().clone() {
            Tok::LBrace => {
                self.bump();
                self.skip_seps();
                let mut stmts = Vec::new();
                while *self.peek() != Tok::RBrace && *self.peek() != Tok::Eof {
                    stmts.push(self.parse_stmt()?);
                    self.skip_seps();
                }
                self.expect(&Tok::RBrace)?;
                Ok(Stmt::Block(stmts))
            }
            Tok::Str(s) => {
                self.bump();
                Ok(Stmt::PrintStr(s))
            }
            Tok::Print => {
                self.bump();
                let mut items = Vec::new();
                loop {
                    if let Tok::Str(s) = self.peek().clone() {
                        self.bump();
                        items.push(PrintItem::Str(s));
                    } else {
                        items.push(PrintItem::Expr(self.parse_expr()?));
                    }
                    if *self.peek() == Tok::Comma {
                        self.bump();
                    } else {
                        break;
                    }
                }
                Ok(Stmt::Print(items))
            }
            Tok::If => {
                self.bump();
                self.expect(&Tok::LParen)?;
                let cond = self.parse_expr()?;
                self.expect(&Tok::RParen)?;
                self.skip_newlines();
                let then_b = Box::new(self.parse_stmt()?);
                // Check for optional else (possibly after semicolon/newline)
                let saved = self.pos;
                self.skip_seps();
                let else_b = if *self.peek() == Tok::Else {
                    self.bump();
                    self.skip_newlines();
                    Some(Box::new(self.parse_stmt()?))
                } else {
                    self.pos = saved;
                    None
                };
                Ok(Stmt::If {
                    cond,
                    then_b,
                    else_b,
                })
            }
            Tok::While => {
                self.bump();
                self.expect(&Tok::LParen)?;
                let cond = self.parse_expr()?;
                self.expect(&Tok::RParen)?;
                self.skip_newlines();
                let body = Box::new(self.parse_stmt()?);
                Ok(Stmt::While { cond, body })
            }
            Tok::For => {
                self.bump();
                self.expect(&Tok::LParen)?;
                let init = if *self.peek() == Tok::Semi {
                    None
                } else {
                    Some(self.parse_expr()?)
                };
                self.expect(&Tok::Semi)?;
                let cond = if *self.peek() == Tok::Semi {
                    None
                } else {
                    Some(self.parse_expr()?)
                };
                self.expect(&Tok::Semi)?;
                let step = if *self.peek() == Tok::RParen {
                    None
                } else {
                    Some(self.parse_expr()?)
                };
                self.expect(&Tok::RParen)?;
                self.skip_newlines();
                let body = Box::new(self.parse_stmt()?);
                Ok(Stmt::For {
                    init,
                    cond,
                    step,
                    body,
                })
            }
            Tok::Break => {
                self.bump();
                Ok(Stmt::Break)
            }
            Tok::Continue => {
                self.bump();
                Ok(Stmt::Continue)
            }
            Tok::Quit => {
                self.bump();
                Ok(Stmt::Quit)
            }
            Tok::Return => {
                self.bump();
                if matches!(
                    self.peek(),
                    Tok::Semi | Tok::Newline | Tok::RBrace | Tok::Eof
                ) {
                    Ok(Stmt::Return(None))
                } else if *self.peek() == Tok::LParen {
                    self.bump();
                    if *self.peek() == Tok::RParen {
                        self.bump();
                        Ok(Stmt::Return(None))
                    } else {
                        let e = self.parse_expr()?;
                        self.expect(&Tok::RParen)?;
                        Ok(Stmt::Return(Some(e)))
                    }
                } else {
                    let e = self.parse_expr()?;
                    Ok(Stmt::Return(Some(e)))
                }
            }
            _ => {
                let e = self.parse_expr()?;
                Ok(Stmt::Expr(e))
            }
        }
    }

    fn parse_expr(&mut self) -> Result<Expr, String> {
        self.parse_or()
    }

    fn parse_or(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_and()?;
        while *self.peek() == Tok::OrOr {
            self.bump();
            let rhs = self.parse_and()?;
            lhs = Expr::Bin(BinOp::Or, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_and(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_not()?;
        while *self.peek() == Tok::AndAnd {
            self.bump();
            let rhs = self.parse_not()?;
            lhs = Expr::Bin(BinOp::And, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_not(&mut self) -> Result<Expr, String> {
        if *self.peek() == Tok::Bang {
            self.bump();
            let e = self.parse_not()?;
            return Ok(Expr::Not(Box::new(e)));
        }
        self.parse_rel()
    }

    fn parse_rel(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_assign()?;
        loop {
            let op = match self.peek() {
                Tok::EqEq => BinOp::Eq,
                Tok::NotEq => BinOp::Ne,
                Tok::Lt => BinOp::Lt,
                Tok::Le => BinOp::Le,
                Tok::Gt => BinOp::Gt,
                Tok::Ge => BinOp::Ge,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_assign()?;
            lhs = Expr::Bin(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_assign(&mut self) -> Result<Expr, String> {
        let lhs = self.parse_add()?;
        let op = match self.peek() {
            Tok::Eq => Some(AssignOp::Set),
            Tok::PlusEq => Some(AssignOp::Add),
            Tok::MinusEq => Some(AssignOp::Sub),
            Tok::StarEq => Some(AssignOp::Mul),
            Tok::SlashEq => Some(AssignOp::Div),
            Tok::PercentEq => Some(AssignOp::Rem),
            Tok::CaretEq => Some(AssignOp::Pow),
            _ => None,
        };
        if let Some(op) = op {
            let lval = match lhs {
                Expr::LVal(lv) => lv,
                _ => return Err("invalid assignment target".to_string()),
            };
            self.bump();
            let rhs = self.parse_assign()?;
            return Ok(Expr::Assign(lval, op, Box::new(rhs)));
        }
        Ok(lhs)
    }

    fn parse_add(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_mul()?;
        loop {
            let op = match self.peek() {
                Tok::Plus => BinOp::Add,
                Tok::Minus => BinOp::Sub,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_mul()?;
            lhs = Expr::Bin(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_mul(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_pow()?;
        loop {
            let op = match self.peek() {
                Tok::Star => BinOp::Mul,
                Tok::Slash => BinOp::Div,
                Tok::Percent => BinOp::Rem,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_pow()?;
            lhs = Expr::Bin(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_pow(&mut self) -> Result<Expr, String> {
        let lhs = self.parse_unary()?;
        if *self.peek() == Tok::Caret {
            self.bump();
            let rhs = self.parse_pow()?;
            return Ok(Expr::Bin(BinOp::Pow, Box::new(lhs), Box::new(rhs)));
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<Expr, String> {
        match self.peek() {
            Tok::Minus => {
                self.bump();
                Ok(Expr::Neg(Box::new(self.parse_unary()?)))
            }
            Tok::Plus => {
                self.bump();
                self.parse_unary()
            }
            Tok::PlusPlus => {
                self.bump();
                match self.parse_postfix()? {
                    Expr::LVal(lv) => Ok(Expr::PreInc(lv)),
                    _ => Err("invalid target for ++".to_string()),
                }
            }
            Tok::MinusMinus => {
                self.bump();
                match self.parse_postfix()? {
                    Expr::LVal(lv) => Ok(Expr::PreDec(lv)),
                    _ => Err("invalid target for --".to_string()),
                }
            }
            _ => self.parse_postfix(),
        }
    }

    fn parse_postfix(&mut self) -> Result<Expr, String> {
        let expr = self.parse_primary()?;
        if *self.peek() == Tok::PlusPlus {
            self.bump();
            return match expr {
                Expr::LVal(lv) => Ok(Expr::PostInc(lv)),
                _ => Err("invalid target for ++".to_string()),
            };
        }
        if *self.peek() == Tok::MinusMinus {
            self.bump();
            return match expr {
                Expr::LVal(lv) => Ok(Expr::PostDec(lv)),
                _ => Err("invalid target for --".to_string()),
            };
        }
        Ok(expr)
    }

    fn parse_primary(&mut self) -> Result<Expr, String> {
        match self.bump() {
            Tok::Num(s) => Ok(Expr::Num(s)),
            Tok::Scale => {
                if *self.peek() == Tok::LParen {
                    self.bump();
                    let e = self.parse_expr()?;
                    self.expect(&Tok::RParen)?;
                    Ok(Expr::ScaleOf(Box::new(e)))
                } else {
                    Ok(Expr::LVal(LVal::Scale))
                }
            }
            Tok::Ibase => Ok(Expr::LVal(LVal::Ibase)),
            Tok::Obase => Ok(Expr::LVal(LVal::Obase)),
            Tok::Last => Ok(Expr::LVal(LVal::Last)),
            Tok::Sqrt => {
                self.expect(&Tok::LParen)?;
                let e = self.parse_expr()?;
                self.expect(&Tok::RParen)?;
                Ok(Expr::Sqrt(Box::new(e)))
            }
            Tok::Length => {
                self.expect(&Tok::LParen)?;
                let e = self.parse_expr()?;
                self.expect(&Tok::RParen)?;
                Ok(Expr::Length(Box::new(e)))
            }
            Tok::Read => {
                self.expect(&Tok::LParen)?;
                self.expect(&Tok::RParen)?;
                Ok(Expr::Read)
            }
            Tok::LParen => {
                let e = self.parse_expr()?;
                self.expect(&Tok::RParen)?;
                Ok(Expr::Paren(Box::new(e)))
            }
            Tok::Ident(name) => {
                if *self.peek() == Tok::LParen {
                    self.bump();
                    let mut args = Vec::new();
                    if *self.peek() != Tok::RParen {
                        loop {
                            args.push(self.parse_expr()?);
                            if *self.peek() == Tok::Comma {
                                self.bump();
                            } else {
                                break;
                            }
                        }
                    }
                    self.expect(&Tok::RParen)?;
                    Ok(Expr::Call(name, args))
                } else if *self.peek() == Tok::LBracket {
                    self.bump();
                    let idx = self.parse_expr()?;
                    self.expect(&Tok::RBracket)?;
                    Ok(Expr::LVal(LVal::ArrayElem(name, Box::new(idx))))
                } else {
                    Ok(Expr::LVal(LVal::Var(name)))
                }
            }
            other => Err(format!("unexpected token {other:?}")),
        }
    }
}

enum Flow {
    None,
    Break,
    Continue,
    Return(BigDec),
    Quit,
}

struct BcState {
    vars: HashMap<String, BigDec>,
    arrays: HashMap<String, HashMap<i64, BigDec>>,
    funcs: HashMap<String, FuncDef>,
    scale: usize,
    ibase: u32,
    obase: u32,
    last: BigDec,
    mathlib: bool,
}

impl BcState {
    fn new(mathlib: bool) -> Self {
        Self {
            vars: HashMap::new(),
            arrays: HashMap::new(),
            funcs: HashMap::new(),
            scale: if mathlib { 20 } else { 0 },
            ibase: 10,
            obase: 10,
            last: BigDec::zero(),
            mathlib,
        }
    }

    fn get_lval(&mut self, lv: &LVal) -> Result<BigDec, String> {
        match lv {
            LVal::Var(name) => Ok(self.vars.get(name).cloned().unwrap_or_else(BigDec::zero)),
            LVal::ArrayElem(name, idx_e) => {
                let idx = self.eval_expr(idx_e)?.to_i64_trunc().unwrap_or(0);
                Ok(self
                    .arrays
                    .get(name)
                    .and_then(|m| m.get(&idx))
                    .cloned()
                    .unwrap_or_else(BigDec::zero))
            }
            LVal::Scale => Ok(BigDec::from_i64(self.scale as i64)),
            LVal::Ibase => Ok(BigDec::from_i64(self.ibase as i64)),
            LVal::Obase => Ok(BigDec::from_i64(self.obase as i64)),
            LVal::Last => Ok(self.last.clone()),
        }
    }

    fn set_lval(&mut self, lv: &LVal, val: BigDec) -> Result<BigDec, String> {
        match lv {
            LVal::Var(name) => {
                self.vars.insert(name.clone(), val.clone());
                Ok(val)
            }
            LVal::ArrayElem(name, idx_e) => {
                let idx = self.eval_expr(idx_e)?.to_i64_trunc().unwrap_or(0);
                self.arrays
                    .entry(name.clone())
                    .or_default()
                    .insert(idx, val.clone());
                Ok(val)
            }
            LVal::Scale => {
                let v = val.to_i64_trunc().unwrap_or(-1);
                if v < 0 {
                    return Err("scale must be nonnegative".to_string());
                }
                self.scale = v as usize;
                Ok(val)
            }
            LVal::Ibase => {
                let v = val.to_i64_trunc().unwrap_or(0);
                if !(2..=16).contains(&v) {
                    return Err("ibase must be between 2 and 16".to_string());
                }
                self.ibase = v as u32;
                Ok(val)
            }
            LVal::Obase => {
                let v = val.to_i64_trunc().unwrap_or(0);
                if v < 2 {
                    return Err("obase must be at least 2".to_string());
                }
                self.obase = v as u32;
                Ok(val)
            }
            LVal::Last => {
                self.last = val.clone();
                Ok(val)
            }
        }
    }

    fn eval_expr(&mut self, expr: &Expr) -> Result<BigDec, String> {
        match expr {
            Expr::Num(s) => BigDec::parse_in_base(s, self.ibase),
            Expr::LVal(lv) => self.get_lval(lv),
            Expr::Paren(e) => self.eval_expr(e),
            Expr::Neg(e) => Ok(self.eval_expr(e)?.negate()),
            Expr::Not(e) => {
                let v = self.eval_expr(e)?;
                Ok(BigDec::from_i64(if v.is_zero() { 1 } else { 0 }))
            }
            Expr::PreInc(lv) => {
                let cur = self.get_lval(lv)?;
                let next = cur.add(&BigDec::from_i64(1));
                self.set_lval(lv, next)
            }
            Expr::PreDec(lv) => {
                let cur = self.get_lval(lv)?;
                let next = cur.sub(&BigDec::from_i64(1));
                self.set_lval(lv, next)
            }
            Expr::PostInc(lv) => {
                let cur = self.get_lval(lv)?;
                let next = cur.add(&BigDec::from_i64(1));
                self.set_lval(lv, next)?;
                Ok(cur)
            }
            Expr::PostDec(lv) => {
                let cur = self.get_lval(lv)?;
                let next = cur.sub(&BigDec::from_i64(1));
                self.set_lval(lv, next)?;
                Ok(cur)
            }
            Expr::Assign(lv, op, rhs_e) => {
                let rhs = self.eval_expr(rhs_e)?;
                let new_val = match op {
                    AssignOp::Set => rhs,
                    AssignOp::Add => self.get_lval(lv)?.add(&rhs),
                    AssignOp::Sub => self.get_lval(lv)?.sub(&rhs),
                    AssignOp::Mul => self.get_lval(lv)?.mul(&rhs, self.scale),
                    AssignOp::Div => self.get_lval(lv)?.div(&rhs, self.scale)?,
                    AssignOp::Rem => self.get_lval(lv)?.rem(&rhs, self.scale)?,
                    AssignOp::Pow => self.get_lval(lv)?.pow(&rhs, self.scale)?,
                };
                self.set_lval(lv, new_val)
            }
            Expr::Bin(op, l, r) => {
                match op {
                    BinOp::And => {
                        let a = self.eval_expr(l)?;
                        if a.is_zero() {
                            return Ok(BigDec::zero());
                        }
                        let b = self.eval_expr(r)?;
                        return Ok(BigDec::from_i64(if b.is_zero() { 0 } else { 1 }));
                    }
                    BinOp::Or => {
                        let a = self.eval_expr(l)?;
                        if !a.is_zero() {
                            return Ok(BigDec::from_i64(1));
                        }
                        let b = self.eval_expr(r)?;
                        return Ok(BigDec::from_i64(if b.is_zero() { 0 } else { 1 }));
                    }
                    _ => {}
                }
                let a = self.eval_expr(l)?;
                let b = self.eval_expr(r)?;
                match op {
                    BinOp::Add => Ok(a.add(&b)),
                    BinOp::Sub => Ok(a.sub(&b)),
                    BinOp::Mul => Ok(a.mul(&b, self.scale)),
                    BinOp::Div => a.div(&b, self.scale),
                    BinOp::Rem => a.rem(&b, self.scale),
                    BinOp::Pow => a.pow(&b, self.scale),
                    BinOp::Eq => Ok(BigDec::from_i64(if a.cmp_val(&b) == Ordering::Equal {
                        1
                    } else {
                        0
                    })),
                    BinOp::Ne => Ok(BigDec::from_i64(if a.cmp_val(&b) != Ordering::Equal {
                        1
                    } else {
                        0
                    })),
                    BinOp::Lt => Ok(BigDec::from_i64(if a.cmp_val(&b) == Ordering::Less {
                        1
                    } else {
                        0
                    })),
                    BinOp::Le => Ok(BigDec::from_i64(if a.cmp_val(&b) != Ordering::Greater {
                        1
                    } else {
                        0
                    })),
                    BinOp::Gt => Ok(BigDec::from_i64(if a.cmp_val(&b) == Ordering::Greater {
                        1
                    } else {
                        0
                    })),
                    BinOp::Ge => Ok(BigDec::from_i64(if a.cmp_val(&b) != Ordering::Less {
                        1
                    } else {
                        0
                    })),
                    BinOp::And | BinOp::Or => unreachable!(),
                }
            }
            Expr::Sqrt(e) => {
                let v = self.eval_expr(e)?;
                v.sqrt(self.scale)
            }
            Expr::Length(e) => {
                let v = self.eval_expr(e)?;
                Ok(BigDec::from_i64(v.digit_length() as i64))
            }
            Expr::ScaleOf(e) => {
                let v = self.eval_expr(e)?;
                Ok(BigDec::from_i64(v.scale as i64))
            }
            Expr::Read => {
                let mut line = String::new();
                let _ = io::stdin().lock().read_line(&mut line);
                BigDec::parse_in_base(line.trim(), self.ibase)
            }
            Expr::Call(name, arg_exprs) => {
                let mut arg_vals = Vec::with_capacity(arg_exprs.len());
                for ae in arg_exprs {
                    arg_vals.push(self.eval_expr(ae)?);
                }
                if let Some(fdef) = self.funcs.get(name).cloned() {
                    return self.call_user_func(&fdef, arg_vals);
                }
                if self.mathlib {
                    match (name.as_str(), arg_vals.as_slice()) {
                        ("e", [x]) => return math_exp(x, self.scale),
                        ("l", [x]) => return math_ln(x, self.scale),
                        ("a", [x]) => return math_atan(x, self.scale),
                        ("s", [x]) => return math_sin(x, self.scale),
                        ("c", [x]) => return math_cos(x, self.scale),
                        _ => {}
                    }
                }
                Err(format!("function `{name}' not defined"))
            }
        }
    }

    fn call_user_func(&mut self, fdef: &FuncDef, arg_vals: Vec<BigDec>) -> Result<BigDec, String> {
        if arg_vals.len() != fdef.params.len() {
            return Err(format!(
                "function `{}` expects {} arguments, got {}",
                fdef.name,
                fdef.params.len(),
                arg_vals.len()
            ));
        }

        // Save shadowed variables and arrays
        let mut saved_vars: Vec<(String, Option<BigDec>)> = Vec::new();
        let mut saved_arrs: Vec<(String, Option<HashMap<i64, BigDec>>)> = Vec::new();

        for ((pname, is_arr), val) in fdef.params.iter().zip(arg_vals) {
            if *is_arr {
                saved_arrs.push((pname.clone(), self.arrays.remove(pname)));
            } else {
                saved_vars.push((pname.clone(), self.vars.insert(pname.clone(), val)));
            }
        }
        for (aname, is_arr) in &fdef.autos {
            if *is_arr {
                saved_arrs.push((aname.clone(), self.arrays.remove(aname)));
            } else {
                saved_vars.push((aname.clone(), self.vars.insert(aname.clone(), BigDec::zero())));
            }
        }

        let mut sink = io::stdout();
        let mut ret = BigDec::zero();
        for stmt in &fdef.body {
            match self.exec_stmt(stmt, &mut sink, false)? {
                Flow::Return(v) => {
                    ret = v;
                    break;
                }
                Flow::Quit => {
                    break;
                }
                _ => {}
            }
        }

        // Restore locals in reverse order
        for (k, prev) in saved_vars.into_iter().rev() {
            if let Some(v) = prev {
                self.vars.insert(k, v);
            } else {
                self.vars.remove(&k);
            }
        }
        for (k, prev) in saved_arrs.into_iter().rev() {
            if let Some(v) = prev {
                self.arrays.insert(k, v);
            } else {
                self.arrays.remove(&k);
            }
        }

        Ok(ret)
    }

    fn exec_stmt<W: Write>(
        &mut self,
        stmt: &Stmt,
        out: &mut W,
        print_expr: bool,
    ) -> Result<Flow, String> {
        match stmt {
            Stmt::Block(stmts) => {
                for s in stmts {
                    let f = self.exec_stmt(s, out, print_expr)?;
                    if !matches!(f, Flow::None) {
                        return Ok(f);
                    }
                }
                Ok(Flow::None)
            }
            Stmt::Expr(e) => {
                let is_bare_assign = matches!(e, Expr::Assign(_, _, _));
                let val = self.eval_expr(e)?;
                self.last = val.clone();
                if print_expr && !is_bare_assign {
                    let s = val.format_in_base(self.obase);
                    writeln!(out, "{s}").map_err(|err| err.to_string())?;
                }
                Ok(Flow::None)
            }
            Stmt::PrintStr(s) => {
                write!(out, "{s}").map_err(|err| err.to_string())?;
                Ok(Flow::None)
            }
            Stmt::Print(items) => {
                for item in items {
                    match item {
                        PrintItem::Str(s) => {
                            let unescaped = unescape_print_str(s);
                            write!(out, "{unescaped}").map_err(|err| err.to_string())?;
                        }
                        PrintItem::Expr(e) => {
                            let v = self.eval_expr(e)?;
                            self.last = v.clone();
                            write!(out, "{}", v.format_in_base(self.obase))
                                .map_err(|err| err.to_string())?;
                        }
                    }
                }
                Ok(Flow::None)
            }
            Stmt::If {
                cond,
                then_b,
                else_b,
            } => {
                let c = self.eval_expr(cond)?;
                if !c.is_zero() {
                    self.exec_stmt(then_b, out, print_expr)
                } else if let Some(eb) = else_b {
                    self.exec_stmt(eb, out, print_expr)
                } else {
                    Ok(Flow::None)
                }
            }
            Stmt::While { cond, body } => {
                loop {
                    let c = self.eval_expr(cond)?;
                    if c.is_zero() {
                        break;
                    }
                    match self.exec_stmt(body, out, print_expr)? {
                        Flow::None | Flow::Continue => {}
                        Flow::Break => break,
                        f @ (Flow::Return(_) | Flow::Quit) => return Ok(f),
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
                if let Some(ie) = init {
                    let _ = self.eval_expr(ie)?;
                }
                loop {
                    if let Some(ce) = cond {
                        if self.eval_expr(ce)?.is_zero() {
                            break;
                        }
                    }
                    match self.exec_stmt(body, out, print_expr)? {
                        Flow::None | Flow::Continue => {}
                        Flow::Break => break,
                        f @ (Flow::Return(_) | Flow::Quit) => return Ok(f),
                    }
                    if let Some(se) = step {
                        let _ = self.eval_expr(se)?;
                    }
                }
                Ok(Flow::None)
            }
            Stmt::Break => Ok(Flow::Break),
            Stmt::Continue => Ok(Flow::Continue),
            Stmt::Quit => Ok(Flow::Quit),
            Stmt::Return(opt_e) => {
                let v = match opt_e {
                    Some(e) => self.eval_expr(e)?,
                    None => BigDec::zero(),
                };
                Ok(Flow::Return(v))
            }
        }
    }

    fn exec_source<W: Write>(&mut self, src: &str, out: &mut W) -> Result<bool, String> {
        let toks = lex(src)?;
        let mut parser = Parser::new(toks);
        let items = parser.parse_program()?;
        for item in items {
            match item {
                TopItem::Func(f) => {
                    self.funcs.insert(f.name.clone(), f);
                }
                TopItem::Stmt(s) => {
                    if matches!(self.exec_stmt(&s, out, true)?, Flow::Quit) {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }
}

fn unescape_print_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('\\') => out.push('\\'),
                Some('"') => out.push('"'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

// High-precision arbitrary-precision math library functions (-l)

fn math_exp(x: &BigDec, scale: usize) -> Result<BigDec, String> {
    let work = scale + 8;
    let half = BigDec::parse_in_base("0.5", 10)?;
    let two = BigDec::from_i64(2);
    let mut y = x.clone();
    let mut k = 0u32;
    while y.abs().cmp_val(&half) == Ordering::Greater {
        y = y.div(&two, work)?;
        k += 1;
        if k > 200 {
            return Err("exp overflow".to_string());
        }
    }
    let mut sum = BigDec::from_i64(1).rescale(work);
    let mut term = BigDec::from_i64(1).rescale(work);
    let mut n = 1i64;
    while !term.is_zero() {
        term = term.mul(&y, work).div(&BigDec::from_i64(n), work)?;
        sum = sum.add(&term);
        n += 1;
        if n > 2000 {
            break;
        }
    }
    for _ in 0..k {
        sum = sum.mul(&sum, work);
    }
    Ok(sum.rescale(scale))
}

fn math_ln(x: &BigDec, scale: usize) -> Result<BigDec, String> {
    if x.cmp_val(&BigDec::zero()) != Ordering::Greater {
        return Err("ln of non-positive number".to_string());
    }
    let work = scale + 8;
    let one = BigDec::from_i64(1);
    let two = BigDec::from_i64(2);
    let lo = BigDec::parse_in_base("0.5", 10)?;
    let hi = BigDec::parse_in_base("1.5", 10)?;

    let mut y = x.clone();
    let mut k = 0i64;
    while y.cmp_val(&hi) == Ordering::Greater {
        y = y.div(&two, work)?;
        k += 1;
    }
    while y.cmp_val(&lo) == Ordering::Less {
        y = y.mul(&two, work);
        k -= 1;
    }

    let ln_near_one = |val: &BigDec| -> Result<BigDec, String> {
        let u = val.sub(&one).div(&val.add(&one), work)?;
        let u2 = u.mul(&u, work);
        let mut sum = BigDec::zero();
        let mut pow_u = u;
        let mut denom = 1i64;
        while !pow_u.is_zero() {
            let term = pow_u.div(&BigDec::from_i64(denom), work)?;
            if term.is_zero() {
                break;
            }
            sum = sum.add(&term);
            pow_u = pow_u.mul(&u2, work);
            denom += 2;
            if denom > 4000 {
                break;
            }
        }
        Ok(sum.mul(&two, work))
    };

    let mut res = ln_near_one(&y)?;
    if k != 0 {
        let ln2 = ln_near_one(&two)?;
        res = res.add(&ln2.mul(&BigDec::from_i64(k), work));
    }
    Ok(res.rescale(scale))
}

fn math_atan(x: &BigDec, scale: usize) -> Result<BigDec, String> {
    let work = scale + 8;
    let one = BigDec::from_i64(1);
    let two = BigDec::from_i64(2);
    let thresh = BigDec::parse_in_base("0.1", 10)?;

    let mut y = x.clone();
    let mut k = 0u32;
    while y.abs().cmp_val(&thresh) == Ordering::Greater {
        let denom = one.add(&one.add(&y.mul(&y, work)).sqrt(work)?);
        y = y.div(&denom, work)?;
        k += 1;
        if k > 64 {
            break;
        }
    }

    let y2 = y.mul(&y, work);
    let mut sum = BigDec::zero();
    let mut pow_y = y;
    let mut denom = 1i64;
    let mut neg = false;
    while !pow_y.is_zero() {
        let term = pow_y.div(&BigDec::from_i64(denom), work)?;
        if term.is_zero() {
            break;
        }
        if neg {
            sum = sum.sub(&term);
        } else {
            sum = sum.add(&term);
        }
        neg = !neg;
        pow_y = pow_y.mul(&y2, work);
        denom += 2;
        if denom > 4000 {
            break;
        }
    }
    for _ in 0..k {
        sum = sum.mul(&two, work);
    }
    Ok(sum.rescale(scale))
}

fn math_reduce_trig(x: &BigDec, work: usize) -> Result<BigDec, String> {
    let pi = math_atan(&BigDec::from_i64(1), work)?.mul(&BigDec::from_i64(4), work);
    let two_pi = pi.mul(&BigDec::from_i64(2), work);
    let q = x.div(&two_pi, 0)?;
    Ok(x.sub(&q.mul(&two_pi, work)))
}

fn math_sin(x: &BigDec, scale: usize) -> Result<BigDec, String> {
    let work = scale + 8;
    let y = math_reduce_trig(x, work)?;
    let y2 = y.mul(&y, work);
    let mut sum = y.clone();
    let mut term = y;
    let mut n = 1i64;
    while !term.is_zero() {
        let denom = BigDec::from_i64((2 * n) * (2 * n + 1));
        term = term.mul(&y2, work).div(&denom, work)?.negate();
        if term.is_zero() {
            break;
        }
        sum = sum.add(&term);
        n += 1;
        if n > 2000 {
            break;
        }
    }
    Ok(sum.rescale(scale))
}

fn math_cos(x: &BigDec, scale: usize) -> Result<BigDec, String> {
    let work = scale + 8;
    let y = math_reduce_trig(x, work)?;
    let y2 = y.mul(&y, work);
    let mut sum = BigDec::from_i64(1).rescale(work);
    let mut term = BigDec::from_i64(1).rescale(work);
    let mut n = 1i64;
    while !term.is_zero() {
        let denom = BigDec::from_i64((2 * n - 1) * (2 * n));
        term = term.mul(&y2, work).div(&denom, work)?.negate();
        if term.is_zero() {
            break;
        }
        sum = sum.add(&term);
        n += 1;
        if n > 2000 {
            break;
        }
    }
    Ok(sum.rescale(scale))
}

fn print_usage() {
    eprintln!("usage: bc [-hlqsw] [-e expression] [file ...]");
}

pub fn run(args: &[OsString]) -> ExitCode {
    enum Input {
        Expr(String),
        File(String),
    }

    let mut mathlib = false;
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
            match s.as_ref() {
                "--help" | "-h" => {
                    print_usage();
                    return ExitCode::SUCCESS;
                }
                "--mathlib" => {
                    mathlib = true;
                    i += 1;
                    continue;
                }
                "--quiet" | "--standard" | "--warn" | "--interactive" => {
                    i += 1;
                    continue;
                }
                _ => {}
            }
            let bytes = s.as_bytes();
            let mut j = 1;
            while j < bytes.len() {
                match bytes[j] {
                    b'l' => mathlib = true,
                    b'q' | b's' | b'w' | b'i' => {}
                    b'e' => {
                        let expr = if j + 1 < bytes.len() {
                            s[j + 1..].to_string()
                        } else {
                            i += 1;
                            if i >= args.len() {
                                eprintln!("bc: option requires an argument -- e");
                                return ExitCode::FAILURE;
                            }
                            args[i].to_string_lossy().into_owned()
                        };
                        inputs.push(Input::Expr(expr));
                        break;
                    }
                    other => {
                        eprintln!("bc: illegal option -- {}", other as char);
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
    let mut state = BcState::new(mathlib);
    let mut had_err = false;

    if inputs.is_empty() {
        let _ = robust_core::enter_sandbox();
        let mut src = String::new();
        if let Err(e) = io::stdin().read_to_string(&mut src) {
            eprintln!("bc: stdin: {e}");
            return ExitCode::FAILURE;
        }
        if let Err(e) = state.exec_source(&src, &mut out) {
            eprintln!("bc: {e}");
            had_err = true;
        }
    } else {
        for inp in inputs {
            let src = match inp {
                Input::Expr(e) => e,
                Input::File(path) => match fs::read_to_string(&path) {
                    Ok(c) => c,
                    Err(e) => {
                        eprintln!("bc: {path}: {e}");
                        had_err = true;
                        continue;
                    }
                },
            };
            match state.exec_source(&src, &mut out) {
                Ok(true) => break,
                Ok(false) => {}
                Err(e) => {
                    eprintln!("bc: {e}");
                    had_err = true;
                }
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

    fn eval_bc(src: &str, mathlib: bool) -> String {
        let mut state = BcState::new(mathlib);
        let mut buf = Vec::new();
        state.exec_source(src, &mut buf).unwrap();
        String::from_utf8(buf).unwrap()
    }

    #[test]
    fn arithmetic_and_bases() {
        assert_eq!(eval_bc("2 + 3 * 4\n", false), "14\n");
        assert_eq!(eval_bc("scale=20; sqrt(2)\n", false), "1.41421356237309504880\n");
        assert_eq!(eval_bc("obase=16; 255\n", false), "FF\n");
        assert_eq!(eval_bc("ibase=16; FF\n", false), "255\n");
    }

    #[test]
    fn functions_and_loops() {
        let prog = "define f(n) { if (n <= 1) return 1; return n * f(n - 1); }\nf(20)\n";
        assert_eq!(eval_bc(prog, false), "2432902008176640000\n");
        let loop_prog = "s = 0; for (i = 1; i <= 10; i++) s += i; s\n";
        assert_eq!(eval_bc(loop_prog, false), "55\n");
    }

    #[test]
    fn mathlib_pi() {
        let out = eval_bc("a(1)*4\n", true);
        assert!(out.starts_with("3.1415926535897932384"), "got {out}");
    }
}
