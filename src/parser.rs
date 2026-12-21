//! A hand-written recursive-descent parser for oxsh's POSIX-style grammar.
//!
//! The parser works directly on characters; there is no separate token stream,
//! because what counts as a token depends on context (`}` is a keyword at the start
//! of a command but an ordinary word after `echo`, quotes change everything, ...).
//!
//! Incomplete input (an open quote, an `if` without `fi`, a trailing `|`) is reported
//! as [`ParseError::Incomplete`], so the interactive prompt can ask for another line.

use crate::ast::*;
use std::rc::Rc;

#[derive(Debug, Clone, PartialEq)]
pub enum ParseError {
    /// The input ends in the middle of something; more lines would complete it.
    Incomplete(String),
    /// The input can never be valid.
    Syntax(String),
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            ParseError::Incomplete(m) => write!(f, "unexpected end of input: {m}"),
            ParseError::Syntax(m) => write!(f, "syntax error: {m}"),
        }
    }
}

type PResult<T> = Result<T, ParseError>;

/// Words that start or end compound commands when they appear in command position.
pub const KEYWORDS: &[&str] = &[
    "if", "then", "elif", "else", "fi", "while", "until", "for", "in", "do", "done", "case", "esac", "function", "{",
    "}", "!",
];

/// Parses a whole script.
pub fn parse(src: &str) -> PResult<List> {
    let mut p = Parser { s: src.chars().collect(), i: 0 };
    let list = p.parse_list(&[], false)?;
    p.skip_space_and_newlines();
    match p.peek() {
        None => Ok(list),
        Some(')') => Err(p.syntax("unexpected ')'")),
        Some(';') => Err(p.syntax("unexpected ';;'")),
        Some(_) => {
            let w = p.peek_plain_word().unwrap_or_default();
            Err(p.syntax(&format!("unexpected '{w}'")))
        }
    }
}

/// Parses text with double-quote rules (`$` expansions and a few backslash escapes, no
/// other quoting), as used for unquoted here-document bodies and `$((...))`.
pub fn parse_dquote_text(src: &str) -> PResult<Word> {
    let mut p = Parser { s: src.chars().collect(), i: 0 };
    p.parse_dquoted_until(None)
}

/// True if `c` ends an unquoted word.
fn is_delim(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | ';' | '&' | '|' | '<' | '>' | '(' | ')')
}

fn is_name_start(c: char) -> bool {
    c == '_' || c.is_ascii_alphabetic()
}

fn is_name_char(c: char) -> bool {
    c == '_' || c.is_ascii_alphanumeric()
}

struct Parser {
    s: Vec<char>,
    i: usize,
}

impl Parser {
    // ------------------------------------------------------------ helpers

    fn peek(&self) -> Option<char> {
        self.s.get(self.i).copied()
    }

    fn peek_at(&self, n: usize) -> Option<char> {
        self.s.get(self.i + n).copied()
    }

    fn starts_with(&self, t: &str) -> bool {
        t.chars().enumerate().all(|(k, c)| self.peek_at(k) == Some(c))
    }

    fn line(&self) -> usize {
        self.s[..self.i.min(self.s.len())].iter().filter(|&&c| c == '\n').count() + 1
    }

    fn syntax(&self, msg: &str) -> ParseError {
        ParseError::Syntax(format!("{msg} (line {})", self.line()))
    }

    fn incomplete(&self, msg: &str) -> ParseError {
        ParseError::Incomplete(msg.to_string())
    }

    /// Skips spaces, tabs, comments and backslash-newline continuations (not newlines).
    fn skip_blanks(&mut self) -> PResult<()> {
        loop {
            match self.peek() {
                Some(' ' | '\t' | '\r') => self.i += 1,
                Some('\\') if self.peek_at(1) == Some('\n') => self.i += 2,
                Some('\\') if self.peek_at(1).is_none() => return Err(self.incomplete("line continuation")),
                Some('#') => {
                    while let Some(c) = self.peek() {
                        if c == '\n' {
                            break;
                        }
                        self.i += 1;
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    fn skip_space_and_newlines(&mut self) {
        loop {
            if self.skip_blanks().is_err() {
                return;
            }
            if self.peek() == Some('\n') {
                self.i += 1;
            } else {
                return;
            }
        }
    }

    /// If the next word is plain text (no quotes, `$` or escapes), returns it without consuming.
    fn peek_plain_word(&self) -> Option<String> {
        let mut j = self.i;
        let mut w = String::new();
        while let Some(&c) = self.s.get(j) {
            if is_delim(c) {
                break;
            }
            if matches!(c, '\'' | '"' | '\\' | '$' | '`') {
                return None;
            }
            w.push(c);
            j += 1;
        }
        if w.is_empty() { None } else { Some(w) }
    }

    fn at_keyword(&self, kws: &[&str]) -> bool {
        matches!(self.peek_plain_word(), Some(w) if kws.contains(&w.as_str()))
    }

    /// Consumes the keyword `kw`, which must come next (after blanks and newlines).
    fn expect_keyword(&mut self, kw: &str) -> PResult<()> {
        self.skip_space_and_newlines();
        match self.peek_plain_word() {
            Some(w) if w == kw => {
                self.i += w.chars().count();
                Ok(())
            }
            _ if self.peek().is_none() => Err(self.incomplete(&format!("expected '{kw}'"))),
            Some(w) => Err(self.syntax(&format!("expected '{kw}', found '{w}'"))),
            None => {
                let c = self.peek().unwrap();
                Err(self.syntax(&format!("expected '{kw}', found '{c}'")))
            }
        }
    }

    // ------------------------------------------------------------ lists

    /// Parses items until end of input, one of the `stop` keywords in command
    /// position, a `)` (when `in_paren`), or `;;` (inside `case`).
    fn parse_list(&mut self, stop: &[&str], in_paren: bool) -> PResult<List> {
        let mut items = Vec::new();
        loop {
            self.skip_space_and_newlines();
            match self.peek() {
                None => break,
                Some(')') if in_paren => break,
                Some(';') if self.peek_at(1) == Some(';') => break,
                _ => {}
            }
            if self.at_keyword(stop) {
                break;
            }
            let start = self.i;
            let and_or = self.parse_and_or()?;
            let text: String = self.s[start..self.i].iter().collect::<String>().trim().to_string();
            self.skip_blanks()?;
            let mut background = false;
            match self.peek() {
                Some(';') if self.peek_at(1) != Some(';') => self.i += 1,
                Some('&') => {
                    background = true;
                    self.i += 1;
                }
                Some('\n') => self.i += 1,
                None | Some(';') => {}
                Some(')') if in_paren => {}
                Some(c) => {
                    let w = self.peek_plain_word().unwrap_or_else(|| c.to_string());
                    return Err(self.syntax(&format!("unexpected '{w}'")));
                }
            }
            items.push(Item { and_or, background, text });
        }
        Ok(items)
    }

    fn parse_and_or(&mut self) -> PResult<AndOr> {
        let first = self.parse_pipeline()?;
        let mut rest = Vec::new();
        loop {
            self.skip_blanks()?;
            let conn = if self.starts_with("&&") {
                Conn::And
            } else if self.starts_with("||") {
                Conn::Or
            } else {
                break;
            };
            self.i += 2;
            self.skip_space_and_newlines();
            if self.peek().is_none() {
                return Err(self.incomplete("command after '&&' or '||'"));
            }
            rest.push((conn, self.parse_pipeline()?));
        }
        Ok(AndOr { first, rest })
    }

    fn parse_pipeline(&mut self) -> PResult<Pipeline> {
        self.skip_blanks()?;
        let mut negate = false;
        if self.peek_plain_word().as_deref() == Some("!") {
            negate = true;
            self.i += 1;
        }
        let mut cmds = vec![self.parse_command()?];
        loop {
            self.skip_blanks()?;
            if self.peek() == Some('|') && self.peek_at(1) != Some('|') {
                self.i += 1;
                self.skip_space_and_newlines();
                if self.peek().is_none() {
                    return Err(self.incomplete("command after '|'"));
                }
                cmds.push(self.parse_command()?);
            } else {
                break;
            }
        }
        Ok(Pipeline { cmds, negate })
    }

    // ------------------------------------------------------------ commands

    fn parse_command(&mut self) -> PResult<Command> {
        self.skip_blanks()?;
        let kind = match self.peek_plain_word().as_deref() {
            Some("if") => self.parse_if()?,
            Some("while") => self.parse_loop(false)?,
            Some("until") => self.parse_loop(true)?,
            Some("for") => self.parse_for()?,
            Some("case") => self.parse_case()?,
            Some("function") => self.parse_function_keyword()?,
            Some("{") => {
                self.i += 1;
                let body = self.parse_list(&["}"], false)?;
                self.expect_keyword("}")?;
                CmdKind::Group(body)
            }
            Some(w @ ("then" | "elif" | "else" | "fi" | "do" | "done" | "esac" | "}" | "in")) => {
                return Err(self.syntax(&format!("unexpected '{w}'")));
            }
            _ if self.peek() == Some('(') => {
                self.i += 1;
                let body = self.parse_list(&[], true)?;
                self.skip_space_and_newlines();
                match self.peek() {
                    Some(')') => self.i += 1,
                    None => return Err(self.incomplete("expected ')'")),
                    Some(c) => return Err(self.syntax(&format!("expected ')', found '{c}'"))),
                }
                CmdKind::Subshell(body)
            }
            _ => return self.parse_simple(),
        };
        // redirections after a compound command apply to all of it
        let mut redirs = Vec::new();
        loop {
            self.skip_blanks()?;
            if self.at_redirect() {
                redirs.extend(self.parse_redirect()?);
            } else {
                break;
            }
        }
        Ok(Command { kind, redirs })
    }

    fn parse_if(&mut self) -> PResult<CmdKind> {
        self.expect_keyword("if")?;
        let mut branches = Vec::new();
        let mut otherwise = None;
        loop {
            let cond = self.parse_list(&["then"], false)?;
            self.expect_keyword("then")?;
            let body = self.parse_list(&["elif", "else", "fi"], false)?;
            branches.push((cond, body));
            self.skip_space_and_newlines();
            match self.peek_plain_word().as_deref() {
                Some("elif") => {
                    self.i += 4;
                }
                Some("else") => {
                    self.i += 4;
                    otherwise = Some(self.parse_list(&["fi"], false)?);
                    self.expect_keyword("fi")?;
                    break;
                }
                _ => {
                    self.expect_keyword("fi")?;
                    break;
                }
            }
        }
        Ok(CmdKind::If { branches, otherwise })
    }

    fn parse_loop(&mut self, until: bool) -> PResult<CmdKind> {
        self.expect_keyword(if until { "until" } else { "while" })?;
        let cond = self.parse_list(&["do"], false)?;
        self.expect_keyword("do")?;
        let body = self.parse_list(&["done"], false)?;
        self.expect_keyword("done")?;
        Ok(CmdKind::Loop { cond, body, until })
    }

    fn parse_name(&mut self, what: &str) -> PResult<String> {
        self.skip_blanks()?;
        let mut name = String::new();
        while let Some(c) = self.peek() {
            if !is_name_char(c) {
                break;
            }
            name.push(c);
            self.i += 1;
        }
        if name.is_empty() || !is_name_start(name.chars().next().unwrap()) {
            if self.peek().is_none() {
                return Err(self.incomplete(&format!("expected {what}")));
            }
            return Err(self.syntax(&format!("expected {what}")));
        }
        Ok(name)
    }

    fn parse_for(&mut self) -> PResult<CmdKind> {
        self.expect_keyword("for")?;
        let var = self.parse_name("a variable name after 'for'")?;
        self.skip_blanks()?;
        let mut items = None;
        if self.peek_plain_word().as_deref() == Some("in") {
            self.i += 2;
            let mut words = Vec::new();
            loop {
                self.skip_blanks()?;
                match self.peek() {
                    None | Some(';' | '\n') => break,
                    Some(c) if is_delim(c) => return Err(self.syntax(&format!("unexpected '{c}' in 'for'"))),
                    _ => words.push(self.parse_word()?),
                }
            }
            items = Some(words);
        }
        self.skip_blanks()?;
        if self.peek() == Some(';') {
            self.i += 1;
        }
        self.expect_keyword("do")?;
        let body = self.parse_list(&["done"], false)?;
        self.expect_keyword("done")?;
        Ok(CmdKind::For { var, items, body })
    }

    fn parse_case(&mut self) -> PResult<CmdKind> {
        self.expect_keyword("case")?;
        self.skip_blanks()?;
        if self.peek().is_none() {
            return Err(self.incomplete("expected a word after 'case'"));
        }
        let subject = self.parse_word()?;
        self.expect_keyword("in")?;
        let mut arms = Vec::new();
        loop {
            self.skip_space_and_newlines();
            if self.peek().is_none() {
                return Err(self.incomplete("expected 'esac'"));
            }
            if self.at_keyword(&["esac"]) {
                self.i += 4;
                break;
            }
            if self.peek() == Some('(') {
                self.i += 1;
            }
            let mut patterns = Vec::new();
            loop {
                self.skip_blanks()?;
                match self.peek() {
                    None => return Err(self.incomplete("expected ')' in 'case'")),
                    Some(')') => {
                        self.i += 1;
                        break;
                    }
                    Some('|') => self.i += 1,
                    Some(c) if is_delim(c) => return Err(self.syntax(&format!("unexpected '{c}' in case pattern"))),
                    _ => patterns.push(self.parse_word()?),
                }
            }
            let body = self.parse_list(&["esac"], false)?;
            arms.push(CaseArm { patterns, body });
            self.skip_space_and_newlines();
            if self.starts_with(";;") {
                self.i += 2;
            } else if self.at_keyword(&["esac"]) {
                continue;
            } else if self.peek().is_none() {
                return Err(self.incomplete("expected ';;' or 'esac'"));
            } else {
                return Err(self.syntax("expected ';;' or 'esac'"));
            }
        }
        Ok(CmdKind::Case { subject, arms })
    }

    fn parse_function_keyword(&mut self) -> PResult<CmdKind> {
        self.expect_keyword("function")?;
        let name = self.parse_name("a function name")?;
        self.skip_blanks()?;
        if self.starts_with("()") {
            self.i += 2;
        }
        self.parse_function_body(name)
    }

    fn parse_function_body(&mut self, name: String) -> PResult<CmdKind> {
        self.skip_space_and_newlines();
        if self.peek().is_none() {
            return Err(self.incomplete("expected a function body"));
        }
        let body = self.parse_command()?;
        if matches!(body.kind, CmdKind::Simple(_)) {
            return Err(self.syntax("a function body must be a compound command like { ...; }"));
        }
        Ok(CmdKind::FuncDef { name, body: Rc::new(body) })
    }

    /// Is the next thing an assignment `NAME=...`?
    fn at_assignment(&self) -> bool {
        let mut j = self.i;
        match self.s.get(j) {
            Some(&c) if is_name_start(c) => j += 1,
            _ => return false,
        }
        while let Some(&c) = self.s.get(j) {
            if c == '=' {
                return true;
            }
            if !is_name_char(c) {
                return false;
            }
            j += 1;
        }
        false
    }

    fn parse_simple(&mut self) -> PResult<Command> {
        let mut cmd = Simple::default();
        loop {
            self.skip_blanks()?;
            let Some(c) = self.peek() else { break };
            // `where size > 1kb`: in a `where`, a lone < > <= >= after the column name is
            // a comparison, not a redirection
            if matches!(c, '<' | '>')
                && cmd.words.len() == 2
                && matches!(cmd.words[0].as_slice(), [Seg::Lit(w)] if w == "where")
            {
                let len = if self.peek_at(1) == Some('=') { 2 } else { 1 };
                if matches!(self.peek_at(len), None | Some(' ' | '\t')) {
                    let op: String = self.s[self.i..self.i + len].iter().collect();
                    self.i += len;
                    cmd.words.push(vec![Seg::Lit(op)]);
                    continue;
                }
            }
            if self.at_redirect() {
                cmd.redirs.extend(self.parse_redirect()?);
                continue;
            }
            if matches!(c, ';' | '&' | '|' | '\n' | ')') {
                break;
            }
            if c == '(' {
                // `name() { ... }`
                if cmd.words.len() == 1
                    && cmd.assigns.is_empty()
                    && self.starts_with("()")
                    && let [Seg::Lit(name)] = cmd.words[0].as_slice()
                    && name.chars().all(|c| is_name_char(c) || c == '-' || c == '.')
                {
                    let name = name.clone();
                    self.i += 2;
                    let kind = self.parse_function_body(name)?;
                    return Ok(Command { kind, redirs: vec![] });
                }
                return Err(self.syntax("unexpected '('"));
            }
            if cmd.words.is_empty() && self.at_assignment() {
                let mut name = String::new();
                while let Some(c) = self.peek() {
                    self.i += 1;
                    if c == '=' {
                        break;
                    }
                    name.push(c);
                }
                let value = self.parse_word()?;
                cmd.assigns.push(Assign { name, value });
                continue;
            }
            cmd.words.push(self.parse_word()?);
        }
        if cmd.words.is_empty() && cmd.assigns.is_empty() && cmd.redirs.is_empty() {
            return match self.peek() {
                None => Err(self.incomplete("expected a command")),
                Some(c) => {
                    let t = if self.starts_with("&&") || self.starts_with("||") || self.starts_with(";;") {
                        self.s[self.i..self.i + 2].iter().collect()
                    } else {
                        c.to_string()
                    };
                    Err(self.syntax(&format!("unexpected '{}'", if t == "\n" { "newline".into() } else { t })))
                }
            };
        }
        Ok(Command { kind: CmdKind::Simple(cmd), redirs: vec![] })
    }

    // ------------------------------------------------------------ redirections

    fn at_redirect(&self) -> bool {
        let mut j = self.i;
        while matches!(self.s.get(j), Some(c) if c.is_ascii_digit()) {
            j += 1;
        }
        match self.s.get(j) {
            Some('<' | '>') => true,
            Some('&') if j == self.i => self.s.get(j + 1) == Some(&'>'),
            _ => false,
        }
    }

    fn parse_redirect(&mut self) -> PResult<Vec<Redir>> {
        let mut digits = String::new();
        while let Some(c) = self.peek() {
            if !c.is_ascii_digit() {
                break;
            }
            digits.push(c);
            self.i += 1;
        }
        let explicit_fd: Option<i32> = digits.parse().ok();

        // `&>file` and `&>>file`: stdout and stderr to the same file
        if self.starts_with("&>") {
            self.i += 2;
            let op = if self.peek() == Some('>') {
                self.i += 1;
                RedirOp::Append
            } else {
                RedirOp::Write
            };
            let target = self.parse_redirect_target()?;
            return Ok(vec![
                Redir { fd: 1, op, target },
                Redir { fd: 2, op: RedirOp::Dup, target: vec![Seg::Lit("1".into())] },
            ]);
        }

        let (op, default_fd, len) = if self.starts_with("<<") {
            (RedirOp::HereDoc, 0, 2)
        } else if self.starts_with("<&") {
            (RedirOp::Dup, 0, 2)
        } else if self.starts_with("<") {
            (RedirOp::Read, 0, 1)
        } else if self.starts_with(">>") {
            (RedirOp::Append, 1, 2)
        } else if self.starts_with(">&") {
            (RedirOp::Dup, 1, 2)
        } else if self.starts_with(">|") {
            (RedirOp::Write, 1, 2)
        } else {
            (RedirOp::Write, 1, 1)
        };
        self.i += len;
        let fd = explicit_fd.unwrap_or(default_fd);
        if op == RedirOp::HereDoc {
            let strip_tabs = self.peek() == Some('-');
            if strip_tabs {
                self.i += 1;
            }
            return Ok(vec![self.parse_heredoc(fd, strip_tabs)?]);
        }
        let target = self.parse_redirect_target()?;
        Ok(vec![Redir { fd, op, target }])
    }

    fn parse_redirect_target(&mut self) -> PResult<Word> {
        self.skip_blanks()?;
        match self.peek() {
            None => Err(self.incomplete("expected a file name after redirection")),
            Some(c) if is_delim(c) => Err(self.syntax("expected a file name after redirection")),
            _ => self.parse_word(),
        }
    }

    /// `<<DELIM`: the body is the lines after the current one, up to a line that is
    /// exactly DELIM. Those lines are removed from the input so parsing continues
    /// after the end of the current line as if they weren't there.
    fn parse_heredoc(&mut self, fd: i32, strip_tabs: bool) -> PResult<Redir> {
        self.skip_blanks()?;
        if self.peek().is_none() {
            return Err(self.incomplete("expected a here-document delimiter"));
        }
        let start = self.i;
        let word = self.parse_word()?;
        let raw: String = self.s[start..self.i].iter().collect();
        let quoted = raw.contains(['\'', '"', '\\']);
        let delim: String = raw.chars().filter(|c| !matches!(c, '\'' | '"' | '\\')).collect();
        let _ = word;

        // find the end of the current line
        let Some(nl) = self.s[self.i..].iter().position(|&c| c == '\n').map(|p| p + self.i) else {
            return Err(self.incomplete("here-document body"));
        };
        let mut body = String::new();
        let mut j = nl + 1;
        let mut found = false;
        while j <= self.s.len() {
            let end = self.s[j..].iter().position(|&c| c == '\n').map(|p| p + j).unwrap_or(self.s.len());
            let mut line: String = self.s[j..end].iter().collect();
            if strip_tabs {
                line = line.trim_start_matches('\t').to_string();
            }
            if line == delim {
                found = true;
                j = (end + 1).min(self.s.len());
                break;
            }
            if end == self.s.len() {
                break;
            }
            body.push_str(&line);
            body.push('\n');
            j = end + 1;
        }
        if !found {
            return Err(self.incomplete(&format!("here-document ending with '{delim}'")));
        }
        self.s.drain(nl + 1..j);
        let target = if quoted { vec![Seg::Quoted(body)] } else { parse_dquote_text(&body)? };
        Ok(Redir { fd, op: RedirOp::HereDoc, target })
    }

    // ------------------------------------------------------------ words

    /// Parses one word, stopping at an unquoted delimiter. May return an empty word
    /// (e.g. the value in `X=`).
    fn parse_word(&mut self) -> PResult<Word> {
        let mut segs: Word = Vec::new();
        let mut lit = String::new();
        let flush = |segs: &mut Word, lit: &mut String| {
            if !lit.is_empty() {
                segs.push(Seg::Lit(std::mem::take(lit)));
            }
        };
        while let Some(c) = self.peek() {
            if is_delim(c) {
                break;
            }
            match c {
                '\\' => match self.peek_at(1) {
                    Some('\n') => self.i += 2,
                    Some(n) => {
                        flush(&mut segs, &mut lit);
                        segs.push(Seg::Quoted(n.to_string()));
                        self.i += 2;
                    }
                    None => return Err(self.incomplete("line continuation")),
                },
                '\'' => {
                    flush(&mut segs, &mut lit);
                    self.i += 1;
                    let mut q = String::new();
                    loop {
                        match self.peek() {
                            None => return Err(self.incomplete("unclosed single quote")),
                            Some('\'') => {
                                self.i += 1;
                                break;
                            }
                            Some(c) => {
                                q.push(c);
                                self.i += 1;
                            }
                        }
                    }
                    segs.push(Seg::Quoted(q));
                }
                '"' => {
                    flush(&mut segs, &mut lit);
                    self.i += 1;
                    let inner = self.parse_dquoted_until(Some('"'))?;
                    if inner.is_empty() {
                        segs.push(Seg::Quoted(String::new()));
                    } else {
                        segs.extend(inner);
                    }
                }
                '$' => match self.parse_dollar(false)? {
                    Some(seg) => {
                        flush(&mut segs, &mut lit);
                        segs.push(seg);
                    }
                    None => lit.push('$'),
                },
                '`' => {
                    flush(&mut segs, &mut lit);
                    segs.push(self.parse_backticks(false)?);
                }
                _ => {
                    lit.push(c);
                    self.i += 1;
                }
            }
        }
        flush(&mut segs, &mut lit);
        Ok(segs)
    }

    /// Parses the inside of double quotes up to `end` (or to the end of input when
    /// `end` is None). All segments are marked quoted.
    fn parse_dquoted_until(&mut self, end: Option<char>) -> PResult<Word> {
        let mut segs: Word = Vec::new();
        let mut text = String::new();
        let flush = |segs: &mut Word, text: &mut String| {
            if !text.is_empty() {
                segs.push(Seg::Quoted(std::mem::take(text)));
            }
        };
        loop {
            let Some(c) = self.peek() else {
                if end.is_some() {
                    return Err(self.incomplete("unclosed double quote"));
                }
                break;
            };
            if Some(c) == end {
                self.i += 1;
                break;
            }
            match c {
                '\\' => match self.peek_at(1) {
                    Some('\n') => self.i += 2,
                    Some(n @ ('$' | '`' | '"' | '\\')) => {
                        text.push(n);
                        self.i += 2;
                    }
                    _ => {
                        text.push('\\');
                        self.i += 1;
                    }
                },
                '$' => match self.parse_dollar(true)? {
                    Some(seg) => {
                        flush(&mut segs, &mut text);
                        segs.push(seg);
                    }
                    None => text.push('$'),
                },
                '`' => {
                    flush(&mut segs, &mut text);
                    segs.push(self.parse_backticks(true)?);
                }
                _ => {
                    text.push(c);
                    self.i += 1;
                }
            }
        }
        flush(&mut segs, &mut text);
        Ok(segs)
    }

    /// Parses what follows a `$`. Returns None (consuming the `$`) when it is just a
    /// literal dollar sign.
    fn parse_dollar(&mut self, quoted: bool) -> PResult<Option<Seg>> {
        self.i += 1; // the '$'
        match self.peek() {
            Some('(') if self.peek_at(1) == Some('(') => {
                self.i += 2;
                // $(( expr )): collect text up to the matching '))'
                let mut depth = 0;
                let mut text = String::new();
                loop {
                    match self.peek() {
                        None => return Err(self.incomplete("unclosed $((")),
                        Some(')') if depth == 0 && self.peek_at(1) == Some(')') => {
                            self.i += 2;
                            break;
                        }
                        Some(c) => {
                            if c == '(' {
                                depth += 1;
                            } else if c == ')' {
                                depth -= 1;
                            }
                            text.push(c);
                            self.i += 1;
                        }
                    }
                }
                Ok(Some(Seg::Arith(parse_dquote_text(&text)?)))
            }
            Some('(') => {
                self.i += 1;
                let list = self.parse_list(&[], true)?;
                self.skip_space_and_newlines();
                match self.peek() {
                    Some(')') => self.i += 1,
                    None => return Err(self.incomplete("unclosed $(")),
                    Some(c) => return Err(self.syntax(&format!("expected ')', found '{c}'"))),
                }
                Ok(Some(Seg::CmdSub { list, quoted }))
            }
            Some('{') => {
                self.i += 1;
                let length = self.peek() == Some('#') && self.peek_at(1) != Some('}');
                if length {
                    self.i += 1;
                }
                let mut name = String::new();
                while let Some(c) = self.peek() {
                    if c == '}' || c == ':' {
                        break;
                    }
                    if !(is_name_char(c) || (name.is_empty() && matches!(c, '?' | '$' | '#' | '@' | '*' | '!'))) {
                        return Err(self.syntax(&format!("bad character '{c}' in ${{...}}")));
                    }
                    name.push(c);
                    self.i += 1;
                }
                let op = if self.starts_with(":-") {
                    self.i += 2;
                    // default value: text up to the matching '}', with double-quote rules
                    let mut depth = 0;
                    let mut text = String::new();
                    loop {
                        match self.peek() {
                            None => return Err(self.incomplete("unclosed ${")),
                            Some('}') if depth == 0 => break,
                            Some(c) => {
                                if c == '{' {
                                    depth += 1;
                                } else if c == '}' {
                                    depth -= 1;
                                }
                                text.push(c);
                                self.i += 1;
                            }
                        }
                    }
                    ParamOp::Default(parse_dquote_text(&text)?)
                } else if length {
                    ParamOp::Length
                } else {
                    ParamOp::Plain
                };
                match self.peek() {
                    Some('}') => self.i += 1,
                    None => return Err(self.incomplete("unclosed ${")),
                    Some(c) => return Err(self.syntax(&format!("unsupported '{c}' in ${{...}}"))),
                }
                if name.is_empty() {
                    return Err(self.syntax("empty ${}"));
                }
                Ok(Some(Seg::Param { name, op, quoted }))
            }
            Some(c) if is_name_start(c) => {
                let mut name = String::new();
                while let Some(c) = self.peek() {
                    if !is_name_char(c) {
                        break;
                    }
                    name.push(c);
                    self.i += 1;
                }
                Ok(Some(Seg::Param { name, op: ParamOp::Plain, quoted }))
            }
            Some(c) if c.is_ascii_digit() || matches!(c, '?' | '$' | '#' | '@' | '*' | '!') => {
                self.i += 1;
                Ok(Some(Seg::Param { name: c.to_string(), op: ParamOp::Plain, quoted }))
            }
            _ => Ok(None),
        }
    }

    fn parse_backticks(&mut self, quoted: bool) -> PResult<Seg> {
        self.i += 1;
        let mut inner = String::new();
        loop {
            match self.peek() {
                None => return Err(self.incomplete("unclosed backquote")),
                Some('`') => {
                    self.i += 1;
                    break;
                }
                Some('\\') if matches!(self.peek_at(1), Some('`' | '\\' | '$')) => {
                    inner.push(self.peek_at(1).unwrap());
                    self.i += 2;
                }
                Some(c) => {
                    inner.push(c);
                    self.i += 1;
                }
            }
        }
        let list = parse(&inner)?;
        Ok(Seg::CmdSub { list, quoted })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn simple(src: &str) -> Simple {
        let list = parse(src).unwrap();
        match &list[0].and_or.first.cmds[0].kind {
            CmdKind::Simple(s) => s.clone(),
            k => panic!("not simple: {k:?}"),
        }
    }

    fn lit(s: &str) -> Seg {
        Seg::Lit(s.into())
    }

    #[test]
    fn simple_words_and_quotes() {
        let s = simple(r#"echo hello 'single q' "dq $HOME" a\ b"#);
        assert_eq!(s.words.len(), 5);
        assert_eq!(s.words[0], vec![lit("echo")]);
        assert_eq!(s.words[2], vec![Seg::Quoted("single q".into())]);
        assert_eq!(
            s.words[3],
            vec![Seg::Quoted("dq ".into()), Seg::Param { name: "HOME".into(), op: ParamOp::Plain, quoted: true }]
        );
        assert_eq!(s.words[4], vec![lit("a"), Seg::Quoted(" ".into()), lit("b")]);
    }

    #[test]
    fn empty_quotes_make_a_word() {
        let s = simple("printf '' \"\"");
        assert_eq!(s.words[1], vec![Seg::Quoted(String::new())]);
        assert_eq!(s.words[2], vec![Seg::Quoted(String::new())]);
    }

    #[test]
    fn assignments_and_redirects() {
        let s = simple("A=1 B= cmd arg >out 2>&1 <in >>log &>both");
        assert_eq!(s.assigns.len(), 2);
        assert_eq!(s.assigns[1].value, vec![]);
        assert_eq!(s.words.len(), 2);
        let ops: Vec<(i32, RedirOp)> = s.redirs.iter().map(|r| (r.fd, r.op)).collect();
        assert_eq!(
            ops,
            vec![
                (1, RedirOp::Write),
                (2, RedirOp::Dup),
                (0, RedirOp::Read),
                (1, RedirOp::Append),
                (1, RedirOp::Write),
                (2, RedirOp::Dup)
            ]
        );
    }

    #[test]
    fn pipelines_and_lists() {
        let list = parse("a | b && c || d; e & f\ng").unwrap();
        assert_eq!(list.len(), 4);
        assert_eq!(list[0].and_or.first.cmds.len(), 2);
        assert_eq!(list[0].and_or.rest.len(), 2);
        assert!(list[1].background);
        assert_eq!(list[1].text, "e");
        assert!(!list[2].background);
    }

    #[test]
    fn compound_commands() {
        let src = "if a; then b; elif c; then d; else e; fi
for x in 1 2 3; do echo $x; done
while false; do :; done
case $x in a|b) echo ab ;; *) echo other ;; esac
f() { echo hi; }
{ a; b; } > out
( cd /tmp; ls )";
        let list = parse(src).unwrap();
        assert_eq!(list.len(), 7);
        let kinds: Vec<&CmdKind> = list.iter().map(|i| &i.and_or.first.cmds[0].kind).collect();
        assert!(matches!(kinds[0], CmdKind::If { branches, otherwise: Some(_) } if branches.len() == 2));
        assert!(matches!(kinds[1], CmdKind::For { items: Some(v), .. } if v.len() == 3));
        assert!(matches!(kinds[2], CmdKind::Loop { until: false, .. }));
        assert!(matches!(kinds[3], CmdKind::Case { arms, .. } if arms.len() == 2));
        assert!(matches!(kinds[4], CmdKind::FuncDef { name, .. } if name == "f"));
        assert!(matches!(kinds[5], CmdKind::Group(_)));
        assert_eq!(list[5].and_or.first.cmds[0].redirs.len(), 1);
        assert!(matches!(kinds[6], CmdKind::Subshell(_)));
    }

    #[test]
    fn keywords_are_plain_words_in_argument_position() {
        let s = simple("echo if then fi }");
        assert_eq!(s.words.len(), 5);
    }

    #[test]
    fn incomplete_input() {
        for src in [
            "echo 'abc",
            "echo \"abc",
            "if true; then",
            "for x in a b; do",
            "echo a |",
            "a &&",
            "echo \\",
            "f() {",
            "cat <<EOF\nhello",
            "echo $(ls",
        ] {
            assert!(matches!(parse(src), Err(ParseError::Incomplete(_))), "{src:?} should be incomplete");
        }
    }

    #[test]
    fn syntax_errors() {
        for src in ["fi", "echo hi; then", "| a", "a ;; b", "done", "echo )"] {
            assert!(matches!(parse(src), Err(ParseError::Syntax(_))), "{src:?} should be a syntax error");
        }
    }

    #[test]
    fn expansions() {
        let s = simple("echo ${HOME} ${x:-def} ${#x} $(ls -l) `pwd` $((1 + 2)) $? $1 $@ $ 5$");
        assert!(matches!(&s.words[1][0], Seg::Param { name, op: ParamOp::Plain, .. } if name == "HOME"));
        assert!(matches!(&s.words[2][0], Seg::Param { op: ParamOp::Default(_), .. }));
        assert!(matches!(&s.words[3][0], Seg::Param { op: ParamOp::Length, .. }));
        assert!(matches!(&s.words[4][0], Seg::CmdSub { quoted: false, .. }));
        assert!(matches!(&s.words[5][0], Seg::CmdSub { .. }));
        assert!(matches!(&s.words[6][0], Seg::Arith(_)));
        assert!(matches!(&s.words[7][0], Seg::Param { name, .. } if name == "?"));
        assert_eq!(s.words[10], vec![lit("$")]);
        assert_eq!(s.words[11], vec![lit("5$")]);
    }

    #[test]
    fn heredoc() {
        let list = parse("cat <<EOF; echo after\nline $x\nEOF\necho next").unwrap();
        assert_eq!(list.len(), 3);
        let CmdKind::Simple(s) = &list[0].and_or.first.cmds[0].kind else { panic!() };
        assert_eq!(s.redirs[0].op, RedirOp::HereDoc);
        assert_eq!(s.redirs[0].target[0], Seg::Quoted("line ".into()));
        let quoted = parse("cat <<'EOF'\n$x\nEOF").unwrap();
        let CmdKind::Simple(s) = &quoted[0].and_or.first.cmds[0].kind else { panic!() };
        assert_eq!(s.redirs[0].target, vec![Seg::Quoted("$x\n".into())]);
    }

    #[test]
    fn comments_and_continuations() {
        let list = parse("echo a # comment\necho b \\\n  c").unwrap();
        assert_eq!(list.len(), 2);
        let CmdKind::Simple(s) = &list[1].and_or.first.cmds[0].kind else { panic!() };
        assert_eq!(s.words.len(), 3);
    }
}
