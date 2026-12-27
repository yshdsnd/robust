use crate::ast::*;

pub struct Parser {
    toks: Vec<Tok>,
    pos: usize,
}

impl Parser {
    pub fn new(toks: Vec<Tok>) -> Self {
        Self { toks, pos: 0 }
    }

    fn peek(&self) -> &Tok {
        self.toks.get(self.pos).unwrap_or(&Tok::Eof)
    }

    fn peek_at(&self, offset: usize) -> &Tok {
        self.toks.get(self.pos + offset).unwrap_or(&Tok::Eof)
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

    pub fn parse_program(&mut self) -> Result<Program, String> {
        let mut funcs = Vec::new();
        let mut rules = Vec::new();
        self.skip_seps();

        while *self.peek() != Tok::Eof {
            if *self.peek() == Tok::Function {
                funcs.push(self.parse_func_def()?);
            } else {
                rules.push(self.parse_rule()?);
            }
            self.skip_seps();
        }

        Ok(Program { funcs, rules })
    }

    fn parse_func_def(&mut self) -> Result<FuncDef, String> {
        self.expect(&Tok::Function)?;
        let name = match self.bump() {
            Tok::Ident(s) => s,
            other => return Err(format!("expected function name, found {other:?}")),
        };
        if matches!(self.peek(), Tok::LParen | Tok::CallLParen) {
            self.bump();
        } else {
            self.expect(&Tok::LParen)?;
        }
        self.skip_newlines();
        let mut params = Vec::new();
        if *self.peek() != Tok::RParen {
            loop {
                self.skip_newlines();
                match self.bump() {
                    Tok::Ident(p) => params.push(p),
                    other => return Err(format!("expected parameter name, found {other:?}")),
                }
                self.skip_newlines();
                if *self.peek() == Tok::Comma {
                    self.bump();
                } else {
                    break;
                }
            }
        }
        self.expect(&Tok::RParen)?;
        self.skip_newlines();
        let body = self.parse_block_stmts()?;
        Ok(FuncDef { name, params, body })
    }

    fn parse_rule(&mut self) -> Result<Rule, String> {
        let pattern = match self.peek() {
            Tok::Begin => {
                self.bump();
                self.skip_newlines();
                Pattern::Begin
            }
            Tok::End => {
                self.bump();
                self.skip_newlines();
                Pattern::End
            }
            Tok::LBrace => Pattern::Always,
            _ => {
                let first = self.parse_expr(false)?;
                if *self.peek() == Tok::Comma {
                    self.bump();
                    self.skip_newlines();
                    let second = self.parse_expr(false)?;
                    Pattern::Range(first, second)
                } else {
                    Pattern::Expr(first)
                }
            }
        };

        let action = if *self.peek() == Tok::LBrace {
            self.parse_block_stmts()?
        } else {
            if matches!(pattern, Pattern::Begin | Pattern::End) {
                return Err("BEGIN/END must have an action block".to_string());
            }
            // Default action: { print $0 }
            vec![Stmt::Print {
                args: Vec::new(),
                redir: None,
            }]
        };

        Ok(Rule { pattern, action })
    }

    fn parse_block_stmts(&mut self) -> Result<Vec<Stmt>, String> {
        self.expect(&Tok::LBrace)?;
        self.skip_seps();
        let mut stmts = Vec::new();
        while *self.peek() != Tok::RBrace && *self.peek() != Tok::Eof {
            stmts.push(self.parse_stmt()?);
            self.skip_seps();
        }
        self.expect(&Tok::RBrace)?;
        Ok(stmts)
    }

    fn parse_stmt(&mut self) -> Result<Stmt, String> {
        match self.peek() {
            Tok::Semi => {
                self.bump();
                Ok(Stmt::Empty)
            }
            Tok::LBrace => Ok(Stmt::Block(self.parse_block_stmts()?)),
            Tok::If => {
                self.bump();
                if matches!(self.peek(), Tok::LParen | Tok::CallLParen) {
            self.bump();
        } else {
            self.expect(&Tok::LParen)?;
        }
                let cond = self.parse_expr(false)?;
                self.expect(&Tok::RParen)?;
                self.skip_newlines();
                let then_b = Box::new(self.parse_stmt()?);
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
                if matches!(self.peek(), Tok::LParen | Tok::CallLParen) {
            self.bump();
        } else {
            self.expect(&Tok::LParen)?;
        }
                let cond = self.parse_expr(false)?;
                self.expect(&Tok::RParen)?;
                self.skip_newlines();
                let body = Box::new(self.parse_stmt()?);
                Ok(Stmt::While { cond, body })
            }
            Tok::Do => {
                self.bump();
                self.skip_newlines();
                let body = Box::new(self.parse_stmt()?);
                self.skip_seps();
                self.expect(&Tok::While)?;
                if matches!(self.peek(), Tok::LParen | Tok::CallLParen) {
            self.bump();
        } else {
            self.expect(&Tok::LParen)?;
        }
                let cond = self.parse_expr(false)?;
                self.expect(&Tok::RParen)?;
                Ok(Stmt::DoWhile { body, cond })
            }
            Tok::For => {
                self.bump();
                if matches!(self.peek(), Tok::LParen | Tok::CallLParen) {
            self.bump();
        } else {
            self.expect(&Tok::LParen)?;
        }
                // Check for `for (var in array)`
                if let (Tok::Ident(var), Tok::In, Tok::Ident(arr)) = (
                    self.peek().clone(),
                    self.peek_at(1).clone(),
                    self.peek_at(2).clone(),
                ) {
                    if *self.peek_at(3) == Tok::RParen {
                        self.bump();
                        self.bump();
                        self.bump();
                        self.bump();
                        self.skip_newlines();
                        let body = Box::new(self.parse_stmt()?);
                        return Ok(Stmt::ForIn {
                            var,
                            array: arr,
                            body,
                        });
                    }
                }
                let init = if *self.peek() == Tok::Semi {
                    None
                } else {
                    Some(Box::new(self.parse_simple_stmt()?))
                };
                self.expect(&Tok::Semi)?;
                self.skip_newlines();
                let cond = if *self.peek() == Tok::Semi {
                    None
                } else {
                    Some(self.parse_expr(false)?)
                };
                self.expect(&Tok::Semi)?;
                self.skip_newlines();
                let step = if *self.peek() == Tok::RParen {
                    None
                } else {
                    Some(Box::new(self.parse_simple_stmt()?))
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
            Tok::Next => {
                self.bump();
                Ok(Stmt::Next)
            }
            Tok::Nextfile => {
                self.bump();
                Ok(Stmt::Nextfile)
            }
            Tok::Exit => {
                self.bump();
                if matches!(
                    self.peek(),
                    Tok::Semi | Tok::Newline | Tok::RBrace | Tok::Eof
                ) {
                    Ok(Stmt::Exit(None))
                } else {
                    Ok(Stmt::Exit(Some(self.parse_expr(false)?)))
                }
            }
            Tok::Return => {
                self.bump();
                if matches!(
                    self.peek(),
                    Tok::Semi | Tok::Newline | Tok::RBrace | Tok::Eof
                ) {
                    Ok(Stmt::Return(None))
                } else {
                    Ok(Stmt::Return(Some(self.parse_expr(false)?)))
                }
            }
            _ => self.parse_simple_stmt(),
        }
    }

    fn parse_simple_stmt(&mut self) -> Result<Stmt, String> {
        match self.peek() {
            Tok::Delete => {
                self.bump();
                let array = match self.bump() {
                    Tok::Ident(s) => s,
                    other => return Err(format!("expected array name after delete, found {other:?}")),
                };
                if *self.peek() == Tok::LBracket {
                    self.bump();
                    let mut indices = vec![self.parse_expr(false)?];
                    while *self.peek() == Tok::Comma {
                        self.bump();
                        indices.push(self.parse_expr(false)?);
                    }
                    self.expect(&Tok::RBracket)?;
                    Ok(Stmt::Delete {
                        array,
                        indices: Some(indices),
                    })
                } else {
                    Ok(Stmt::Delete {
                        array,
                        indices: None,
                    })
                }
            }
            Tok::Print => {
                self.bump();
                let (args, redir) = self.parse_print_args(false)?;
                Ok(Stmt::Print { args, redir })
            }
            Tok::Printf => {
                self.bump();
                let (args, redir) = self.parse_print_args(true)?;
                Ok(Stmt::Printf { args, redir })
            }
            _ => Ok(Stmt::Expr(self.parse_expr(false)?)),
        }
    }

    fn parse_print_args(&mut self, is_printf: bool) -> Result<(Vec<Expr>, Option<Redirect>), String> {
        let mut args = Vec::new();

        // Check if parenthesized argument list: print(a, b) or printf(fmt, a)
        // Note: `print (a + b) * 2` is NOT a parenthesized list if followed by an operator,
        // so only consume `(...)` as arg list when `)` is followed by a terminator or redirect.
        if !matches!(
            self.peek(),
            Tok::Semi | Tok::Newline | Tok::RBrace | Tok::Eof | Tok::Gt | Tok::Append | Tok::Pipe
        ) {
            if matches!(self.peek(), Tok::LParen | Tok::CallLParen) {
                let save = self.pos;
                self.bump();
                let mut paren_args = Vec::new();
                if *self.peek() != Tok::RParen {
                    loop {
                        paren_args.push(self.parse_expr(false)?);
                        if *self.peek() == Tok::Comma {
                            self.bump();
                            self.skip_newlines();
                        } else {
                            break;
                        }
                    }
                }
                if *self.peek() == Tok::RParen {
                    self.bump();
                    if matches!(
                        self.peek(),
                        Tok::Semi
                            | Tok::Newline
                            | Tok::RBrace
                            | Tok::Eof
                            | Tok::Gt
                            | Tok::Append
                            | Tok::Pipe
                    ) {
                        args = paren_args;
                    } else {
                        // Backtrack: it was an expression starting with '('
                        self.pos = save;
                    }
                } else {
                    self.pos = save;
                }
            }

            if args.is_empty()
                && !matches!(
                    self.peek(),
                    Tok::Semi
                        | Tok::Newline
                        | Tok::RBrace
                        | Tok::Eof
                        | Tok::Gt
                        | Tok::Append
                        | Tok::Pipe
                )
            {
                loop {
                    args.push(self.parse_expr(true)?);
                    if *self.peek() == Tok::Comma {
                        self.bump();
                        self.skip_newlines();
                    } else {
                        break;
                    }
                }
            }
        }

        if is_printf && args.is_empty() {
            return Err("printf requires at least a format string".to_string());
        }

        let redir = match self.peek() {
            Tok::Gt => {
                self.bump();
                Some(Redirect::Write(self.parse_expr(false)?))
            }
            Tok::Append => {
                self.bump();
                Some(Redirect::Append(self.parse_expr(false)?))
            }
            Tok::Pipe => {
                self.bump();
                Some(Redirect::Pipe(self.parse_expr(false)?))
            }
            _ => None,
        };

        Ok((args, redir))
    }

    pub fn parse_expr(&mut self, no_gt: bool) -> Result<Expr, String> {
        self.parse_assign(no_gt)
    }

    fn parse_assign(&mut self, no_gt: bool) -> Result<Expr, String> {
        let lhs = self.parse_ternary(no_gt)?;
        let op = match self.peek() {
            Tok::Eq => Some(AssignOp::Set),
            Tok::PlusEq => Some(AssignOp::Add),
            Tok::MinusEq => Some(AssignOp::Sub),
            Tok::StarEq => Some(AssignOp::Mul),
            Tok::SlashEq => Some(AssignOp::Div),
            Tok::PercentEq => Some(AssignOp::Mod),
            Tok::CaretEq => Some(AssignOp::Pow),
            _ => None,
        };
        if let Some(op) = op {
            let lval = match lhs {
                Expr::LVal(lv) => lv,
                _ => return Err("invalid assignment target".to_string()),
            };
            self.bump();
            let rhs = self.parse_assign(no_gt)?;
            return Ok(Expr::Assign(lval, op, Box::new(rhs)));
        }
        Ok(lhs)
    }

    fn parse_ternary(&mut self, no_gt: bool) -> Result<Expr, String> {
        let cond = self.parse_or(no_gt)?;
        if *self.peek() == Tok::Question {
            self.bump();
            self.skip_newlines();
            let t = self.parse_expr(no_gt)?;
            self.expect(&Tok::Colon)?;
            self.skip_newlines();
            let f = self.parse_expr(no_gt)?;
            return Ok(Expr::Ternary(Box::new(cond), Box::new(t), Box::new(f)));
        }
        Ok(cond)
    }

    fn parse_or(&mut self, no_gt: bool) -> Result<Expr, String> {
        let mut lhs = self.parse_and(no_gt)?;
        while *self.peek() == Tok::OrOr {
            self.bump();
            self.skip_newlines();
            let rhs = self.parse_and(no_gt)?;
            lhs = Expr::Bin(BinOp::Or, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_and(&mut self, no_gt: bool) -> Result<Expr, String> {
        let mut lhs = self.parse_in(no_gt)?;
        while *self.peek() == Tok::AndAnd {
            self.bump();
            self.skip_newlines();
            let rhs = self.parse_in(no_gt)?;
            lhs = Expr::Bin(BinOp::And, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_in(&mut self, no_gt: bool) -> Result<Expr, String> {
        // Multi-key `(a, b) in arr`
        if matches!(self.peek(), Tok::LParen | Tok::CallLParen) {
            let save = self.pos;
            self.bump();
            let mut keys = Vec::new();
            let mut ok = true;
            if let Ok(first) = self.parse_expr(false) {
                keys.push(first);
                while *self.peek() == Tok::Comma {
                    self.bump();
                    match self.parse_expr(false) {
                        Ok(k) => keys.push(k),
                        Err(_) => {
                            ok = false;
                            break;
                        }
                    }
                }
            } else {
                ok = false;
            }
            if ok && keys.len() >= 2 && *self.peek() == Tok::RParen {
                self.bump();
                if *self.peek() == Tok::In {
                    self.bump();
                    if let Tok::Ident(arr) = self.bump() {
                        return Ok(Expr::In(keys, arr));
                    }
                }
            }
            self.pos = save;
        }

        let lhs = self.parse_match(no_gt)?;
        if *self.peek() == Tok::In {
            self.bump();
            let arr = match self.bump() {
                Tok::Ident(s) => s,
                other => return Err(format!("expected array name after `in', found {other:?}")),
            };
            return Ok(Expr::In(vec![lhs], arr));
        }
        Ok(lhs)
    }

    fn parse_match(&mut self, no_gt: bool) -> Result<Expr, String> {
        let mut lhs = self.parse_rel(no_gt)?;
        loop {
            let op = match self.peek() {
                Tok::Tilde => BinOp::Match,
                Tok::NotTilde => BinOp::NotMatch,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_rel(no_gt)?;
            lhs = Expr::Bin(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_rel(&mut self, no_gt: bool) -> Result<Expr, String> {
        let mut lhs = self.parse_concat(no_gt)?;
        // Handle `cmd | getline [var]`
        if !no_gt && *self.peek() == Tok::Pipe && *self.peek_at(1) == Tok::Getline {
            self.bump(); // '|'
            self.bump(); // 'getline'
            let target = self.try_parse_getline_target()?;
            lhs = Expr::Getline {
                target,
                source: GetlineSource::Pipe(Box::new(lhs)),
            };
        }
        loop {
            let op = match self.peek() {
                Tok::EqEq => BinOp::Eq,
                Tok::NotEq => BinOp::Ne,
                Tok::Lt => BinOp::Lt,
                Tok::Le => BinOp::Le,
                Tok::Gt if !no_gt => BinOp::Gt,
                Tok::Ge => BinOp::Ge,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_concat(no_gt)?;
            lhs = Expr::Bin(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn can_start_concat(tok: &Tok) -> bool {
        matches!(
            tok,
            Tok::Num(_)
                | Tok::Str(_)
                | Tok::Ident(_)
                | Tok::Dollar
                | Tok::LParen
                | Tok::CallLParen
                | Tok::Bang
                | Tok::PlusPlus
                | Tok::MinusMinus
                | Tok::Getline
        )
    }

    fn parse_concat(&mut self, no_gt: bool) -> Result<Expr, String> {
        let mut lhs = self.parse_add()?;
        while Self::can_start_concat(self.peek()) {
            let rhs = self.parse_add()?;
            lhs = Expr::Bin(BinOp::Concat, Box::new(lhs), Box::new(rhs));
        }
        let _ = no_gt;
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
        let mut lhs = self.parse_unary()?;
        loop {
            let op = match self.peek() {
                Tok::Star => BinOp::Mul,
                Tok::Slash => BinOp::Div,
                Tok::Percent => BinOp::Mod,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_unary()?;
            lhs = Expr::Bin(op, Box::new(lhs), Box::new(rhs));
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
                Ok(Expr::Pos(Box::new(self.parse_unary()?)))
            }
            Tok::Bang => {
                self.bump();
                Ok(Expr::Not(Box::new(self.parse_unary()?)))
            }
            _ => self.parse_pow(),
        }
    }

    fn parse_pow(&mut self) -> Result<Expr, String> {
        let lhs = self.parse_incdec()?;
        if *self.peek() == Tok::Caret {
            self.bump();
            let rhs = self.parse_unary()?;
            return Ok(Expr::Bin(BinOp::Pow, Box::new(lhs), Box::new(rhs)));
        }
        Ok(lhs)
    }

    fn parse_incdec(&mut self) -> Result<Expr, String> {
        match self.peek() {
            Tok::PlusPlus => {
                self.bump();
                match self.parse_field()? {
                    Expr::LVal(lv) => Ok(Expr::PreInc(lv)),
                    _ => Err("invalid target for ++".to_string()),
                }
            }
            Tok::MinusMinus => {
                self.bump();
                match self.parse_field()? {
                    Expr::LVal(lv) => Ok(Expr::PreDec(lv)),
                    _ => Err("invalid target for --".to_string()),
                }
            }
            _ => {
                let expr = self.parse_field()?;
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
        }
    }

    fn parse_field(&mut self) -> Result<Expr, String> {
        if *self.peek() == Tok::Dollar {
            self.bump();
            let idx = self.parse_field()?;
            return Ok(Expr::LVal(LVal::Field(Box::new(idx))));
        }
        self.parse_primary()
    }

    fn try_parse_getline_target(&mut self) -> Result<Option<LVal>, String> {
        if let Tok::Ident(name) = self.peek().clone() {
            self.bump();
            if *self.peek() == Tok::LBracket {
                self.bump();
                let mut indices = vec![self.parse_expr(false)?];
                while *self.peek() == Tok::Comma {
                    self.bump();
                    indices.push(self.parse_expr(false)?);
                }
                self.expect(&Tok::RBracket)?;
                return Ok(Some(LVal::ArrayElem(name, indices)));
            }
            return Ok(Some(LVal::Var(name)));
        }
        Ok(None)
    }

    fn parse_primary(&mut self) -> Result<Expr, String> {
        match self.bump() {
            Tok::Num(n) => Ok(Expr::Num(n)),
            Tok::Str(s) => Ok(Expr::Str(s)),
            Tok::Regex(p) => Ok(Expr::Regex(p)),
            Tok::LParen | Tok::CallLParen => {
                let e = self.parse_expr(false)?;
                self.expect(&Tok::RParen)?;
                Ok(e)
            }
            Tok::Getline => {
                let target = self.try_parse_getline_target()?;
                let source = if *self.peek() == Tok::Lt {
                    self.bump();
                    GetlineSource::File(Box::new(self.parse_field()?))
                } else {
                    GetlineSource::Stdin
                };
                Ok(Expr::Getline { target, source })
            }
            Tok::Ident(name) => {
                if *self.peek() == Tok::CallLParen {
                    self.bump();
                    let mut args = Vec::new();
                    if *self.peek() != Tok::RParen {
                        loop {
                            args.push(self.parse_expr(false)?);
                            if *self.peek() == Tok::Comma {
                                self.bump();
                                self.skip_newlines();
                            } else {
                                break;
                            }
                        }
                    }
                    self.expect(&Tok::RParen)?;
                    Ok(Expr::Call(name, args))
                } else if *self.peek() == Tok::LBracket {
                    self.bump();
                    let mut indices = vec![self.parse_expr(false)?];
                    while *self.peek() == Tok::Comma {
                        self.bump();
                        indices.push(self.parse_expr(false)?);
                    }
                    self.expect(&Tok::RBracket)?;
                    Ok(Expr::LVal(LVal::ArrayElem(name, indices)))
                } else {
                    Ok(Expr::LVal(LVal::Var(name)))
                }
            }
            other => Err(format!("unexpected token {other:?}")),
        }
    }
}
