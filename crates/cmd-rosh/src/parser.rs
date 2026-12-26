//! Recursive-descent POSIX shell parser for `rosh`.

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

    fn peek_word(&self) -> Option<&str> {
        match self.peek() {
            Tok::Word(s) => Some(s.as_str()),
            _ => None,
        }
    }

    fn is_stop_keyword(&self, stops: &[&str]) -> bool {
        if let Some(w) = self.peek_word() {
            return stops.contains(&w);
        }
        matches!(self.peek(), Tok::Eof | Tok::RParen | Tok::DSemi | Tok::SemiAmp)
    }

    pub fn parse_program(&mut self) -> Result<List, String> {
        self.skip_newlines();
        let list = self.parse_list(&[])?;
        self.skip_newlines();
        if *self.peek() != Tok::Eof {
            return Err(format!("unexpected token {:?}", self.peek()));
        }
        Ok(list)
    }

    fn parse_list(&mut self, stops: &[&str]) -> Result<List, String> {
        let mut items = Vec::new();
        self.skip_newlines();

        while !self.is_stop_keyword(stops) {
            if matches!(self.peek(), Tok::Semi | Tok::Newline) {
                self.bump();
                continue;
            }
            let and_or = self.parse_and_or()?;
            let mut background = false;
            match self.peek() {
                Tok::Amp => {
                    background = true;
                    self.bump();
                }
                Tok::Semi | Tok::Newline => {
                    self.bump();
                }
                _ => {}
            }
            items.push(ListItem { and_or, background });
            self.skip_newlines();
        }

        Ok(List { items })
    }

    fn parse_and_or(&mut self) -> Result<AndOr, String> {
        let first = self.parse_pipeline()?;
        let mut rest = Vec::new();
        loop {
            let is_and = match self.peek() {
                Tok::AndIf => true,
                Tok::OrIf => false,
                _ => break,
            };
            self.bump();
            self.skip_newlines();
            let next_pipe = self.parse_pipeline()?;
            rest.push((is_and, next_pipe));
        }
        Ok(AndOr { first, rest })
    }

    fn parse_pipeline(&mut self) -> Result<Pipeline, String> {
        let mut negated = false;
        while self.peek_word() == Some("!") {
            negated = !negated;
            self.bump();
        }
        let mut commands = vec![self.parse_command()?];
        while *self.peek() == Tok::Pipe {
            self.bump();
            self.skip_newlines();
            commands.push(self.parse_command()?);
        }
        Ok(Pipeline { negated, commands })
    }

    fn parse_command(&mut self) -> Result<Command, String> {
        // Subshell: ( list )
        if *self.peek() == Tok::LParen {
            self.bump();
            let list = self.parse_list(&[])?;
            if *self.peek() != Tok::RParen {
                return Err("expected `)'".to_string());
            }
            self.bump();
            let redirs = self.parse_redirs()?;
            return Ok(Command::Subshell(list, redirs));
        }

        // Compound commands & function definitions
        if let Some(w) = self.peek_word().map(str::to_string) {
            match w.as_str() {
                "{" => {
                    self.bump();
                    let list = self.parse_list(&["}"])?;
                    if self.peek_word() != Some("}") {
                        return Err("expected `}'".to_string());
                    }
                    self.bump();
                    let redirs = self.parse_redirs()?;
                    return Ok(Command::BraceGroup(list, redirs));
                }
                "if" => return self.parse_if(),
                "for" => return self.parse_for(),
                "while" => return self.parse_while(false),
                "until" => return self.parse_while(true),
                "case" => return self.parse_case(),
                _ => {
                    // Function definition: `name () compound_cmd`
                    if *self.peek_at(1) == Tok::LParen && *self.peek_at(2) == Tok::RParen {
                        let name = w;
                        self.bump(); // name
                        self.bump(); // (
                        self.bump(); // )
                        self.skip_newlines();
                        let body = Box::new(self.parse_command()?);
                        return Ok(Command::FuncDef { name, body });
                    }
                }
            }
        }

        self.parse_simple_command()
    }

    fn parse_if(&mut self) -> Result<Command, String> {
        self.bump(); // `if`
        let mut branches = Vec::new();
        loop {
            let cond = self.parse_list(&["then"])?;
            if self.peek_word() != Some("then") {
                return Err("expected `then'".to_string());
            }
            self.bump();
            let body = self.parse_list(&["elif", "else", "fi"])?;
            branches.push((cond, body));
            if self.peek_word() == Some("elif") {
                self.bump();
            } else {
                break;
            }
        }
        let else_body = if self.peek_word() == Some("else") {
            self.bump();
            Some(self.parse_list(&["fi"])?)
        } else {
            None
        };
        if self.peek_word() != Some("fi") {
            return Err("expected `fi'".to_string());
        }
        self.bump();
        let redirs = self.parse_redirs()?;
        Ok(Command::If {
            branches,
            else_body,
            redirs,
        })
    }

    fn parse_for(&mut self) -> Result<Command, String> {
        self.bump(); // `for`
        let var = match self.bump() {
            Tok::Word(s) => s,
            other => return Err(format!("expected variable name after `for', found {other:?}")),
        };
        self.skip_newlines();
        let words = if self.peek_word() == Some("in") {
            self.bump();
            let mut ws = Vec::new();
            while let Tok::Word(w) = self.peek().clone() {
                ws.push(w);
                self.bump();
            }
            if matches!(self.peek(), Tok::Semi | Tok::Newline) {
                self.bump();
            }
            Some(ws)
        } else {
            if matches!(self.peek(), Tok::Semi | Tok::Newline) {
                self.bump();
            }
            None
        };
        self.skip_newlines();
        if self.peek_word() != Some("do") {
            return Err("expected `do'".to_string());
        }
        self.bump();
        let body = self.parse_list(&["done"])?;
        if self.peek_word() != Some("done") {
            return Err("expected `done'".to_string());
        }
        self.bump();
        let redirs = self.parse_redirs()?;
        Ok(Command::For {
            var,
            words,
            body,
            redirs,
        })
    }

    fn parse_while(&mut self, until: bool) -> Result<Command, String> {
        self.bump(); // `while` or `until`
        let cond = self.parse_list(&["do"])?;
        if self.peek_word() != Some("do") {
            return Err("expected `do'".to_string());
        }
        self.bump();
        let body = self.parse_list(&["done"])?;
        if self.peek_word() != Some("done") {
            return Err("expected `done'".to_string());
        }
        self.bump();
        let redirs = self.parse_redirs()?;
        Ok(Command::While {
            cond,
            body,
            until,
            redirs,
        })
    }

    fn parse_case(&mut self) -> Result<Command, String> {
        self.bump(); // `case`
        let word = match self.bump() {
            Tok::Word(s) => s,
            other => return Err(format!("expected word after `case', found {other:?}")),
        };
        self.skip_newlines();
        if self.peek_word() != Some("in") {
            return Err("expected `in' in case statement".to_string());
        }
        self.bump();
        self.skip_newlines();

        let mut arms = Vec::new();
        while self.peek_word() != Some("esac") && *self.peek() != Tok::Eof {
            if *self.peek() == Tok::LParen {
                self.bump();
            }
            let mut pats = Vec::new();
            loop {
                match self.bump() {
                    Tok::Word(p) => pats.push(p),
                    other => return Err(format!("expected case pattern, found {other:?}")),
                }
                if *self.peek() == Tok::Pipe {
                    self.bump();
                } else {
                    break;
                }
            }
            if *self.peek() != Tok::RParen {
                return Err("expected `)' after case pattern".to_string());
            }
            self.bump();
            self.skip_newlines();
            let body = self.parse_list(&["esac"])?;
            let fallthrough = match self.peek() {
                Tok::DSemi => {
                    self.bump();
                    false
                }
                Tok::SemiAmp => {
                    self.bump();
                    true
                }
                _ => false,
            };
            self.skip_newlines();
            arms.push((pats, body, fallthrough));
        }

        if self.peek_word() != Some("esac") {
            return Err("expected `esac'".to_string());
        }
        self.bump();
        let redirs = self.parse_redirs()?;
        Ok(Command::Case { word, arms, redirs })
    }

    fn parse_simple_command(&mut self) -> Result<Command, String> {
        let mut assigns = Vec::new();
        let mut words = Vec::new();
        let mut redirs = Vec::new();

        loop {
            if let Some(r) = self.try_parse_redir()? {
                redirs.push(r);
                continue;
            }
            match self.peek().clone() {
                Tok::Word(w) => {
                    self.bump();
                    if words.is_empty() {
                        if let Some((k, v)) = split_assignment(&w) {
                            assigns.push((k, v));
                            continue;
                        }
                    }
                    words.push(w);
                }
                _ => break,
            }
        }

        if assigns.is_empty() && words.is_empty() && redirs.is_empty() {
            return Err(format!("unexpected token {:?}", self.peek()));
        }

        Ok(Command::Simple {
            assigns,
            words,
            redirs,
        })
    }

    fn parse_redirs(&mut self) -> Result<Vec<Redir>, String> {
        let mut redirs = Vec::new();
        while let Some(r) = self.try_parse_redir()? {
            redirs.push(r);
        }
        Ok(redirs)
    }

    fn try_parse_redir(&mut self) -> Result<Option<Redir>, String> {
        let save = self.pos;
        let fd = if let Tok::IoNumber(n) = *self.peek() {
            self.bump();
            Some(n)
        } else {
            None
        };

        let kind = match self.peek() {
            Tok::Less => {
                self.bump();
                RedirKind::In(self.expect_word()?)
            }
            Tok::Great => {
                self.bump();
                RedirKind::Out(self.expect_word()?)
            }
            Tok::DGreat => {
                self.bump();
                RedirKind::Append(self.expect_word()?)
            }
            Tok::Clobber => {
                self.bump();
                RedirKind::Clobber(self.expect_word()?)
            }
            Tok::LessGreat => {
                self.bump();
                RedirKind::InOut(self.expect_word()?)
            }
            Tok::LessAnd => {
                self.bump();
                RedirKind::DupIn(self.expect_word()?)
            }
            Tok::GreatAnd => {
                self.bump();
                RedirKind::DupOut(self.expect_word()?)
            }
            Tok::DLess | Tok::DLessDash => {
                self.bump();
                match self.bump() {
                    Tok::Heredoc(body, expand) => RedirKind::Heredoc(body, expand),
                    other => return Err(format!("expected heredoc body, found {other:?}")),
                }
            }
            Tok::TLess => {
                self.bump();
                RedirKind::HereString(self.expect_word()?)
            }
            _ => {
                self.pos = save;
                return Ok(None);
            }
        };

        Ok(Some(Redir { fd, kind }))
    }

    fn expect_word(&mut self) -> Result<String, String> {
        match self.bump() {
            Tok::Word(w) => Ok(w),
            other => Err(format!("expected word for redirection, found {other:?}")),
        }
    }
}

pub fn is_valid_name(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

pub fn split_assignment(word: &str) -> Option<(String, String)> {
    let eq = word.find('=')?;
    let name = &word[..eq];
    if is_valid_name(name) {
        Some((name.to_string(), word[eq + 1..].to_string()))
    } else {
        None
    }
}
