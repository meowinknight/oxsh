//! A small line editor in the spirit of fish and readline, written from scratch.
//!
//! It puts the terminal in raw mode, reads keys one byte at a time, keeps the line as
//! a vector of chars, and redraws the prompt plus line after every key. Syntax
//! highlighting, autosuggestions and tab completion come from a [`Helper`] (the shell).
//!
//! Every character is assumed to be one column wide. Wide characters (CJK, most
//! emoji) will misplace the cursor.

use crate::sys;

pub struct Completion {
    /// Char index in the line where the replaced word starts.
    pub start: usize,
    /// Replacement texts (already escaped), each ending in ' ' or '/' when complete.
    pub candidates: Vec<String>,
}

pub trait Helper {
    /// The line with ANSI colors added (visible text must be unchanged).
    fn highlight(&self, line: &str) -> String;
    /// Text to show greyed out after the cursor (an autosuggestion).
    fn hint(&self, line: &str) -> Option<String>;
    fn complete(&self, line: &str, pos: usize) -> Completion;
    /// The commands in the history, oldest first.
    fn history(&self) -> Vec<&str>;
}

pub enum ReadResult {
    Line(String),
    /// Ctrl+D on an empty line.
    Eof,
    /// Ctrl+C.
    Interrupted,
}

enum Key {
    Char(char),
    Enter,
    Tab,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    WordLeft,
    WordRight,
    KillWordRight,
    KillWordLeftAlt,
    Ctrl(u8),
    Escape,
    Unknown,
}

pub struct Editor {
    buf: Vec<char>,
    pos: usize,
    /// Row of the cursor (relative to the prompt's first row) after the last redraw.
    cursor_row: usize,
    kill_ring: String,
    orig: Option<sys::Termios>,
}

/// Visible width of a string that may contain ANSI escape sequences.
pub fn visible_width(s: &str) -> usize {
    let mut w = 0;
    let mut in_esc = false;
    for c in s.chars() {
        if in_esc {
            if c.is_ascii_alphabetic() {
                in_esc = false;
            }
        } else if c == '\x1b' {
            in_esc = true;
        } else if c != '\r' && c != '\n' {
            w += 1;
        }
    }
    w
}

fn common_prefix(items: &[String]) -> String {
    let Some(first) = items.first() else { return String::new() };
    let mut len = first.chars().count();
    for it in &items[1..] {
        len = len.min(first.chars().zip(it.chars()).take_while(|(a, b)| a == b).count());
    }
    first.chars().take(len).collect()
}

impl Editor {
    pub fn new() -> Editor {
        Editor { buf: Vec::new(), pos: 0, cursor_row: 0, kill_ring: String::new(), orig: None }
    }

    fn write(&self, s: &str) {
        sys::write_fd(1, s.as_bytes());
    }

    fn enable_raw(&mut self) {
        if let Some(t) = sys::get_termios(0) {
            sys::set_termios(0, &sys::raw_mode(&t));
            self.orig = Some(t);
        }
    }

    fn disable_raw(&mut self) {
        if let Some(t) = self.orig.take() {
            sys::set_termios(0, &t);
        }
    }

    fn line(&self) -> String {
        self.buf.iter().collect()
    }

    fn set_line(&mut self, s: &str) {
        self.buf = s.chars().collect();
        self.pos = self.buf.len();
    }

    /// Reads a line, showing `prompt`.
    pub fn read_line(&mut self, prompt: &str, helper: &dyn Helper) -> std::io::Result<ReadResult> {
        self.buf.clear();
        self.pos = 0;
        self.cursor_row = 0;
        self.enable_raw();
        // If the previous output didn't end with a newline, mark it with a reverse ⏎ and
        // move to a fresh line (the same trick zsh and fish use).
        let cols = sys::term_width();
        self.write(&format!("\x1b[7m⏎\x1b[0m{}\r\x1b[K", " ".repeat(cols.saturating_sub(1))));
        let result = self.edit(prompt, helper);
        self.disable_raw();
        result
    }

    fn edit(&mut self, prompt: &str, helper: &dyn Helper) -> std::io::Result<ReadResult> {
        let mut hist_pos: Option<usize> = None; // index into history while browsing
        let mut hist_prefix = String::new();
        let mut saved_line = String::new();
        self.refresh(prompt, helper, true);
        loop {
            let key = self.read_key()?;
            match key {
                Key::Enter => {
                    self.pos = self.buf.len();
                    self.refresh(prompt, helper, false);
                    self.write("\r\n");
                    return Ok(ReadResult::Line(self.line()));
                }
                Key::Ctrl(b'c') => {
                    self.pos = self.buf.len();
                    self.refresh(prompt, helper, false);
                    self.write("^C\r\n");
                    return Ok(ReadResult::Interrupted);
                }
                Key::Ctrl(b'd') => {
                    if self.buf.is_empty() {
                        self.write("\r\n");
                        return Ok(ReadResult::Eof);
                    }
                    if self.pos < self.buf.len() {
                        self.buf.remove(self.pos);
                    }
                }
                Key::Char(c) => {
                    self.buf.insert(self.pos, c);
                    self.pos += 1;
                }
                Key::Backspace | Key::Ctrl(b'h') => {
                    if self.pos > 0 {
                        self.pos -= 1;
                        self.buf.remove(self.pos);
                    }
                }
                Key::Delete => {
                    if self.pos < self.buf.len() {
                        self.buf.remove(self.pos);
                    }
                }
                Key::Left | Key::Ctrl(b'b') => self.pos = self.pos.saturating_sub(1),
                Key::Right | Key::Ctrl(b'f') | Key::End | Key::Ctrl(b'e') => {
                    let at_end = self.pos == self.buf.len();
                    if at_end {
                        if let Some(h) = helper.hint(&self.line()) {
                            self.buf.extend(h.chars());
                        }
                        self.pos = self.buf.len();
                    } else if matches!(key, Key::End | Key::Ctrl(b'e')) {
                        self.pos = self.buf.len();
                    } else {
                        self.pos += 1;
                    }
                }
                Key::Home | Key::Ctrl(b'a') => self.pos = 0,
                Key::WordLeft => self.pos = self.word_start(self.pos),
                Key::WordRight => {
                    if self.pos == self.buf.len() {
                        // accept one word of the suggestion
                        if let Some(h) = helper.hint(&self.line()) {
                            let hc: Vec<char> = h.chars().collect();
                            let mut n = 0;
                            while n < hc.len() && hc[n] == ' ' {
                                n += 1;
                            }
                            while n < hc.len() && hc[n] != ' ' && hc[n] != '/' {
                                n += 1;
                            }
                            if n < hc.len() && hc[n] == '/' {
                                n += 1;
                            }
                            self.buf.extend(&hc[..n.max(1).min(hc.len())]);
                            self.pos = self.buf.len();
                        }
                    } else {
                        self.pos = self.word_end(self.pos);
                    }
                }
                Key::Ctrl(b'k') => {
                    self.kill_ring = self.buf[self.pos..].iter().collect();
                    self.buf.truncate(self.pos);
                }
                Key::Ctrl(b'u') => {
                    self.kill_ring = self.buf[..self.pos].iter().collect();
                    self.buf.drain(..self.pos);
                    self.pos = 0;
                }
                Key::Ctrl(b'w') | Key::KillWordLeftAlt => {
                    let start = if matches!(key, Key::Ctrl(b'w')) {
                        self.space_word_start(self.pos)
                    } else {
                        self.word_start(self.pos)
                    };
                    self.kill_ring = self.buf[start..self.pos].iter().collect();
                    self.buf.drain(start..self.pos);
                    self.pos = start;
                }
                Key::KillWordRight => {
                    let end = self.word_end(self.pos);
                    self.kill_ring = self.buf[self.pos..end].iter().collect();
                    self.buf.drain(self.pos..end);
                }
                Key::Ctrl(b'y') => {
                    let k: Vec<char> = self.kill_ring.chars().collect();
                    for (i, c) in k.iter().enumerate() {
                        self.buf.insert(self.pos + i, *c);
                    }
                    self.pos += k.len();
                }
                Key::Ctrl(b't') => {
                    if self.pos > 0 && self.buf.len() >= 2 {
                        let p = if self.pos == self.buf.len() { self.pos - 1 } else { self.pos };
                        self.buf.swap(p - 1, p);
                        self.pos = (p + 1).min(self.buf.len());
                    }
                }
                Key::Ctrl(b'l') => {
                    self.write("\x1b[H\x1b[2J");
                    self.cursor_row = 0;
                }
                Key::Up | Key::Ctrl(b'p') | Key::Down | Key::Ctrl(b'n') => {
                    let up = matches!(key, Key::Up | Key::Ctrl(b'p'));
                    let hist = helper.history();
                    if hist_pos.is_none() {
                        if !up {
                            continue;
                        }
                        saved_line = self.line();
                        hist_prefix = saved_line.clone();
                    }
                    // fish-style: browse entries that start with what was typed, skipping repeats
                    let current = self.line();
                    let mut i = hist_pos.unwrap_or(hist.len());
                    let found = loop {
                        if up {
                            if i == 0 {
                                break None;
                            }
                            i -= 1;
                        } else {
                            i += 1;
                            if i >= hist.len() {
                                break None;
                            }
                        }
                        let e = hist[i];
                        if e.starts_with(&hist_prefix) && e != current {
                            break Some(i);
                        }
                    };
                    match found {
                        Some(i) => {
                            hist_pos = Some(i);
                            let e = hist[i].to_string();
                            self.set_line(&e);
                        }
                        None if !up => {
                            hist_pos = None;
                            let s = saved_line.clone();
                            self.set_line(&s);
                        }
                        None => {}
                    }
                    self.refresh(prompt, helper, true);
                    continue;
                }
                Key::Ctrl(b'r') => {
                    if let Some(r) = self.search(prompt, helper)? {
                        return Ok(r);
                    }
                }
                Key::Tab => self.complete(prompt, helper),
                Key::Escape | Key::Unknown | Key::Ctrl(_) => {}
            }
            hist_pos = None;
            self.refresh(prompt, helper, true);
        }
    }

    // ------------------------------------------------------------ word motion

    fn is_word_char(c: char) -> bool {
        c.is_alphanumeric() || c == '_'
    }

    fn word_start(&self, mut p: usize) -> usize {
        while p > 0 && !Self::is_word_char(self.buf[p - 1]) {
            p -= 1;
        }
        while p > 0 && Self::is_word_char(self.buf[p - 1]) {
            p -= 1;
        }
        p
    }

    fn word_end(&self, mut p: usize) -> usize {
        while p < self.buf.len() && !Self::is_word_char(self.buf[p]) {
            p += 1;
        }
        while p < self.buf.len() && Self::is_word_char(self.buf[p]) {
            p += 1;
        }
        p
    }

    /// Start of the whitespace-separated word before `p` (for Ctrl+W).
    fn space_word_start(&self, mut p: usize) -> usize {
        while p > 0 && self.buf[p - 1] == ' ' {
            p -= 1;
        }
        while p > 0 && self.buf[p - 1] != ' ' {
            p -= 1;
        }
        p
    }

    // ------------------------------------------------------------ input

    fn read_byte(&self) -> std::io::Result<u8> {
        match sys::read_byte(0)? {
            Some(b) => Ok(b),
            None => Ok(4), // EOF on the terminal: behave like Ctrl+D
        }
    }

    fn read_key(&self) -> std::io::Result<Key> {
        let b = self.read_byte()?;
        Ok(match b {
            b'\r' | b'\n' => Key::Enter,
            b'\t' => Key::Tab,
            127 => Key::Backspace,
            0x1b => self.read_escape()?,
            1..=26 => Key::Ctrl(b'a' + b - 1),
            0..=31 => Key::Unknown,
            _ => {
                // UTF-8: work out how many continuation bytes follow
                let extra = match b {
                    0xc0..=0xdf => 1,
                    0xe0..=0xef => 2,
                    0xf0..=0xf7 => 3,
                    _ => 0,
                };
                let mut bytes = vec![b];
                for _ in 0..extra {
                    bytes.push(self.read_byte()?);
                }
                match std::str::from_utf8(&bytes).ok().and_then(|s| s.chars().next()) {
                    Some(c) => Key::Char(c),
                    None => Key::Unknown,
                }
            }
        })
    }

    fn read_escape(&self) -> std::io::Result<Key> {
        // a lone Esc: nothing follows quickly
        if !sys::readable_within(0, 30) {
            return Ok(Key::Escape);
        }
        let b = self.read_byte()?;
        match b {
            b'[' | b'O' => {
                let mut params = String::new();
                let fin = loop {
                    let c = self.read_byte()?;
                    if (0x40..=0x7e).contains(&c) {
                        break c;
                    }
                    params.push(c as char);
                };
                let ctrl = params.ends_with(";5") || params.ends_with(";3");
                Ok(match (fin, params.as_str()) {
                    (b'A', _) => Key::Up,
                    (b'B', _) => Key::Down,
                    (b'C', _) if ctrl => Key::WordRight,
                    (b'D', _) if ctrl => Key::WordLeft,
                    (b'C', _) => Key::Right,
                    (b'D', _) => Key::Left,
                    (b'H', _) => Key::Home,
                    (b'F', _) => Key::End,
                    (b'~', "1" | "7") => Key::Home,
                    (b'~', "4" | "8") => Key::End,
                    (b'~', "3") => Key::Delete,
                    _ => Key::Unknown,
                })
            }
            b'b' => Ok(Key::WordLeft),
            b'f' => Ok(Key::WordRight),
            b'd' => Ok(Key::KillWordRight),
            127 | 8 => Ok(Key::KillWordLeftAlt),
            _ => Ok(Key::Unknown),
        }
    }

    // ------------------------------------------------------------ drawing

    /// Redraws the prompt and line. Handles lines that wrap across several rows.
    fn refresh(&mut self, prompt: &str, helper: &dyn Helper, show_hint: bool) {
        self.draw(
            prompt,
            &helper.highlight(&self.line()),
            if show_hint && self.pos == self.buf.len() { helper.hint(&self.line()) } else { None },
        );
    }

    fn draw(&mut self, prompt: &str, highlighted: &str, hint: Option<String>) {
        // newlines inside a multi-line command are shown as a dim ↵ (still one column)
        let shown;
        let highlighted = if highlighted.contains('\n') {
            shown = highlighted.replace('\n', "\x1b[2m↵\x1b[22m");
            shown.as_str()
        } else {
            highlighted
        };
        let cols = sys::term_width().max(1);
        let pw = visible_width(prompt);
        let mut out = String::new();
        if self.cursor_row > 0 {
            out.push_str(&format!("\x1b[{}A", self.cursor_row));
        }
        out.push_str("\r\x1b[J");
        out.push_str(prompt);
        out.push_str(highlighted);
        let hint_len = hint.as_ref().map(|h| h.chars().count()).unwrap_or(0);
        if let Some(h) = &hint {
            out.push_str("\x1b[90m");
            out.push_str(h);
            out.push_str("\x1b[0m");
        }
        let total = pw + self.buf.len() + hint_len;
        // at an exact multiple of the width the cursor sits in the "pending wrap" spot;
        // print a space and return so it really moves to the next row
        if total > 0 && total.is_multiple_of(cols) {
            out.push_str(" \r");
        }
        let end_row = total / cols;
        let cur = pw + self.pos;
        let (row, col) = (cur / cols, cur % cols);
        if end_row > row {
            out.push_str(&format!("\x1b[{}A", end_row - row));
        }
        out.push('\r');
        if col > 0 {
            out.push_str(&format!("\x1b[{col}C"));
        }
        self.cursor_row = row;
        self.write(&out);
    }

    // ------------------------------------------------------------ completion

    fn complete(&mut self, prompt: &str, helper: &dyn Helper) {
        let line = self.line();
        let comp = helper.complete(&line, self.pos);
        if comp.candidates.is_empty() {
            self.write("\x07");
            return;
        }
        let current: String = self.buf[comp.start..self.pos].iter().collect();
        let prefix = common_prefix(&comp.candidates);
        if prefix.chars().count() > current.chars().count() || comp.candidates.len() == 1 {
            let new: Vec<char> = prefix.chars().collect();
            self.buf.splice(comp.start..self.pos, new.iter().copied());
            self.pos = comp.start + new.len();
            return;
        }
        // list the candidates below the line, in columns
        let names: Vec<String> = comp
            .candidates
            .iter()
            .map(|c| {
                let c = c.trim_end_matches(' ');
                let base = c.trim_end_matches('/');
                let tail = &c[base.len()..];
                let short = base.rsplit('/').next().unwrap_or(base);
                format!("{short}{tail}").replace('\\', "")
            })
            .collect();
        let cols = sys::term_width();
        let width = names.iter().map(|n| n.chars().count()).max().unwrap_or(1) + 2;
        let per_row = (cols / width).max(1);
        let limit = 200;
        self.pos = self.buf.len();
        self.refresh(prompt, helper, false);
        let mut out = String::from("\r\n");
        for (i, n) in names.iter().take(limit).enumerate() {
            out.push_str(&format!("{n:<width$}"));
            if (i + 1) % per_row == 0 {
                out.push_str("\r\n");
            }
        }
        if names.len().min(limit) % per_row != 0 {
            out.push_str("\r\n");
        }
        if names.len() > limit {
            out.push_str(&format!("\x1b[2m... and {} more\x1b[0m\r\n", names.len() - limit));
        }
        self.write(&out);
        self.cursor_row = 0;
    }

    // ------------------------------------------------------------ Ctrl+R

    /// Incremental reverse history search. Returns Some(result) if Enter was pressed.
    fn search(&mut self, prompt: &str, helper: &dyn Helper) -> std::io::Result<Option<ReadResult>> {
        let original = self.line();
        let mut query = String::new();
        let mut skip = 0usize; // how many matches to skip (Ctrl+R again = older)
        loop {
            let hist = helper.history();
            let matches: Vec<&str> = {
                let mut seen = Vec::new();
                for &e in hist.iter().rev() {
                    if e.contains(&query) && !seen.contains(&e) {
                        seen.push(e);
                    }
                }
                seen
            };
            let found =
                if query.is_empty() { None } else { matches.get(skip.min(matches.len().saturating_sub(1))).copied() };
            let shown = found.map(str::to_string).unwrap_or_default();
            self.set_line(&shown);
            let label = if found.is_some() || query.is_empty() { "search" } else { "no match" };
            let p = format!("\x1b[2m({label})\x1b[0m '{query}': ");
            let hl = helper.highlight(&shown);
            self.draw(&p, &hl, None);
            match self.read_key()? {
                Key::Char(c) => {
                    query.push(c);
                    skip = 0;
                }
                Key::Backspace => {
                    query.pop();
                    skip = 0;
                }
                Key::Ctrl(b'r') => skip += 1,
                Key::Ctrl(b's') => skip = skip.saturating_sub(1),
                Key::Enter => {
                    self.draw(prompt, &hl, None);
                    self.write("\r\n");
                    return Ok(Some(ReadResult::Line(shown)));
                }
                Key::Ctrl(b'g') | Key::Ctrl(b'c') | Key::Escape => {
                    self.set_line(&original);
                    return Ok(None);
                }
                _ => {
                    // any other key: keep the match and go back to editing
                    if found.is_none() {
                        self.set_line(&original);
                    }
                    return Ok(None);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths() {
        assert_eq!(visible_width("\x1b[32mabc\x1b[0m ❯ "), 6);
        assert_eq!(visible_width(""), 0);
    }

    #[test]
    fn prefixes() {
        assert_eq!(common_prefix(&["foobar".into(), "foobaz".into(), "foo".into()]), "foo");
        assert_eq!(common_prefix(&["abc".into()]), "abc");
        assert_eq!(common_prefix(&[]), "");
    }
}
