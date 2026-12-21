//! A small line editor in the spirit of fish and readline, written from scratch.
//!
//! It puts the terminal in raw mode, reads keys one byte at a time, keeps the line as
//! a vector of chars, and redraws the prompt plus line after every key. Syntax
//! highlighting, autosuggestions and tab completion come from a [`Helper`] (the shell).
//!
//! Keys are decoded from a [`ByteSource`]: the terminal when you type, or a list of
//! bytes in the tests. Bracketed paste is on while a line is read, so pasted text
//! arrives as one [`Key::Paste`] and is inserted as it is, newlines and tabs included.
//!
//! Every character is assumed to be one column wide. Wide characters (CJK, most
//! emoji) will misplace the cursor.

use crate::sys;
use std::io;

pub struct Completion {
    /// Char index in the line where the replaced word starts.
    pub start: usize,
    /// Replacement texts (already escaped), each ending in ' ' or '/' when complete.
    pub candidates: Vec<String>,
}

/// An editor program to run for Alt+E: the program's path, its options, and the
/// environment to give it. The file to edit is added as the last argument.
pub struct ExternalEditor {
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

pub trait Helper {
    /// The line with ANSI colors added (visible text must be unchanged).
    fn highlight(&self, line: &str) -> String;
    /// Text to show greyed out after the cursor (an autosuggestion).
    fn hint(&self, line: &str) -> Option<String>;
    fn complete(&self, line: &str, pos: usize) -> Completion;
    /// The commands in the history, oldest first.
    fn history(&self) -> Vec<&str>;
    /// The editor to use for Alt+E, or a message saying why there is none.
    fn external_editor(&self) -> Result<ExternalEditor, String>;
}

pub enum ReadResult {
    Line(String),
    /// Ctrl+D on an empty line.
    Eof,
    /// Ctrl+C.
    Interrupted,
}

#[derive(Debug, PartialEq)]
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
    /// Alt+S: add or remove `sudo ` at the start.
    ToggleSudo,
    /// Alt+E or Ctrl+X Ctrl+E: edit the line in $VISUAL / $EDITOR.
    EditInEditor,
    /// Alt+.: insert the last argument of an earlier command.
    LastArg,
    /// Ctrl+Z or Ctrl+_.
    Undo,
    /// Text pasted while bracketed paste is on.
    Paste(String),
    /// The input ended (the terminal or pipe closed).
    EndOfInput,
    Ctrl(u8),
    Escape,
    Unknown,
}

/// Where key bytes come from: the terminal, or a list of bytes in tests.
trait ByteSource {
    /// The next byte, or None at the end of the input.
    fn next_byte(&mut self) -> io::Result<Option<u8>>;
    /// Whether another byte arrives within `ms` milliseconds (tells a lone Esc apart
    /// from the start of an escape sequence).
    fn more_within(&mut self, ms: i32) -> bool;
}

/// The terminal (stdin).
struct Terminal;

impl ByteSource for Terminal {
    fn next_byte(&mut self) -> io::Result<Option<u8>> {
        sys::read_byte(0)
    }

    fn more_within(&mut self, ms: i32) -> bool {
        sys::readable_within(0, ms)
    }
}

const PASTE_ON: &str = "\x1b[?2004h";
const PASTE_OFF: &str = "\x1b[?2004l";
/// The most undo steps kept for one line.
const UNDO_LIMIT: usize = 100;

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

// ------------------------------------------------------------ key decoding

/// Reads one key.
fn decode_key(src: &mut dyn ByteSource) -> io::Result<Key> {
    let Some(b) = src.next_byte()? else { return Ok(Key::EndOfInput) };
    Ok(match b {
        b'\r' | b'\n' => Key::Enter,
        b'\t' => Key::Tab,
        127 => Key::Backspace,
        0x1b => decode_escape(src)?,
        // Ctrl+X Ctrl+E
        24 => match src.next_byte()? {
            Some(5) => Key::EditInEditor,
            _ => Key::Unknown,
        },
        26 | 0x1f => Key::Undo,
        1..=25 => Key::Ctrl(b'a' + b - 1),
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
                bytes.extend(src.next_byte()?);
            }
            match std::str::from_utf8(&bytes).ok().and_then(|s| s.chars().next()) {
                Some(c) => Key::Char(c),
                None => Key::Unknown,
            }
        }
    })
}

/// The key after an Esc byte: an Alt+key, an escape sequence, or Esc on its own.
fn decode_escape(src: &mut dyn ByteSource) -> io::Result<Key> {
    // a lone Esc: nothing follows quickly
    if !src.more_within(30) {
        return Ok(Key::Escape);
    }
    let Some(b) = src.next_byte()? else { return Ok(Key::Escape) };
    Ok(match b {
        b'[' | b'O' => decode_sequence(src)?,
        // some terminals send Alt+← as Esc followed by ← (only one level deep, so a long
        // run of Esc bytes can't recurse without end)
        0x1b if !src.more_within(30) => Key::Escape,
        0x1b => match src.next_byte()? {
            Some(b'[' | b'O') => match decode_sequence(src)? {
                Key::Left => Key::WordLeft,
                Key::Right => Key::WordRight,
                _ => Key::Unknown,
            },
            _ => Key::Unknown,
        },
        b'b' => Key::WordLeft,
        b'f' => Key::WordRight,
        b'd' => Key::KillWordRight,
        b's' => Key::ToggleSudo,
        b'e' => Key::EditInEditor,
        b'.' => Key::LastArg,
        127 | 8 => Key::KillWordLeftAlt,
        _ => Key::Unknown,
    })
}

/// The rest of `Esc [` or `Esc O`: parameters, then one final byte.
fn decode_sequence(src: &mut dyn ByteSource) -> io::Result<Key> {
    let mut params = String::new();
    let fin = loop {
        let Some(c) = src.next_byte()? else { return Ok(Key::Unknown) };
        if (0x40..=0x7e).contains(&c) {
            break c;
        }
        if params.len() > 32 {
            return Ok(Key::Unknown);
        }
        params.push(c as char);
    };
    // ;5 is Ctrl, ;3 is Alt: both move by words
    let word = params.ends_with(";5") || params.ends_with(";3");
    Ok(match (fin, params.as_str()) {
        (b'~', "200") => read_paste(src)?,
        (b'A', _) => Key::Up,
        (b'B', _) => Key::Down,
        (b'C', _) if word => Key::WordRight,
        (b'D', _) if word => Key::WordLeft,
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

/// Reads pasted text up to the end marker `Esc [ 201 ~`.
fn read_paste(src: &mut dyn ByteSource) -> io::Result<Key> {
    const END: &[u8] = b"\x1b[201~";
    let mut bytes = Vec::new();
    while let Some(b) = src.next_byte()? {
        bytes.push(b);
        if bytes.ends_with(END) {
            bytes.truncate(bytes.len() - END.len());
            break;
        }
    }
    Ok(Key::Paste(paste_text(&bytes)))
}

/// Pasted bytes as text: line ends become `\n`, tabs stay, other control characters
/// (which would mess up the display) are dropped.
fn paste_text(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes).replace("\r\n", "\n").replace('\r', "\n");
    text.chars().filter(|&c| c == '\n' || c == '\t' || !c.is_control()).collect()
}

// ------------------------------------------------------------ pure edits

/// Inserts `text` at `pos`; returns the new cursor position (after the text).
fn insert_text(buf: &mut Vec<char>, pos: usize, text: &str) -> usize {
    let new: Vec<char> = text.chars().collect();
    let n = new.len();
    buf.splice(pos..pos, new);
    pos + n
}

/// Alt+S: removes `sudo ` from the start of the line if it's there, else adds it.
/// An empty line gets the previous command with `sudo ` in front (as it is, if it
/// already has it). Returns the new line and cursor.
fn toggle_sudo(buf: &[char], pos: usize, previous: Option<&str>) -> (Vec<char>, usize) {
    let line: String = buf.iter().collect();
    if line.trim().is_empty() {
        return match previous {
            Some(p) => {
                let p = p.trim_start();
                let text = if p.starts_with("sudo ") { p.to_string() } else { format!("sudo {p}") };
                let new: Vec<char> = text.chars().collect();
                let end = new.len();
                (new, end)
            }
            None => (buf.to_vec(), pos),
        };
    }
    // leading spaces stay first (they keep a command out of the history)
    let start = buf.iter().take_while(|c| **c == ' ').count();
    let rest = &buf[start..];
    let mut new = buf.to_vec();
    if rest.starts_with(&['s', 'u', 'd', 'o']) && rest.get(4).is_none_or(|c| *c == ' ') {
        // `sudo` and every space after it, so no new leading space is left behind
        let n = 4 + rest[4..].iter().take_while(|c| **c == ' ').count();
        new.drain(start..start + n);
        let pos = if pos >= start + n { pos - n } else { pos.min(start) };
        (new, pos)
    } else {
        let pos = if pos >= start { pos + 5 } else { pos };
        insert_text(&mut new, start, "sudo ");
        (new, pos)
    }
}

/// The last word of a command, as typed (quotes kept), for Alt+. — redirections,
/// `|`, `;` and `&` separate words, and comments are skipped.
fn last_argument(cmd: &str) -> Option<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote: Option<char> = None;
    let mut comment = false;
    let mut chars = cmd.chars();
    while let Some(ch) = chars.next() {
        if comment {
            comment = ch != '\n';
            continue;
        }
        match quote {
            Some(q) => {
                word.push(ch);
                if ch == q {
                    quote = None;
                } else if ch == '\\' && q == '"' {
                    word.extend(chars.next());
                }
            }
            None => match ch {
                '\\' => {
                    word.push(ch);
                    word.extend(chars.next());
                }
                '\'' | '"' => {
                    quote = Some(ch);
                    word.push(ch);
                }
                '#' if word.is_empty() => comment = true,
                c if c.is_whitespace() || "|;&<>()".contains(c) => {
                    if !word.is_empty() {
                        words.push(std::mem::take(&mut word));
                    }
                }
                c => word.push(c),
            },
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    words.pop()
}

/// The newest history entry before index `before` that has a last argument other
/// than `skip`: its index and that argument.
fn older_last_argument(hist: &[&str], before: usize, skip: &str) -> Option<(usize, String)> {
    (0..before.min(hist.len())).rev().find_map(|i| last_argument(hist[i]).filter(|a| a != skip).map(|a| (i, a)))
}

/// Which kind of edit an undo step was, so runs of the same kind become one step.
#[derive(Clone, Copy, PartialEq)]
enum EditKind {
    /// Typing characters: a whole run is undone at once.
    Typing,
    /// Browsing history with ↑ and ↓: undo goes back to what was there before.
    Browsing,
    /// Pressing Alt+. again and again: undo removes the inserted argument.
    Arguments,
    /// Anything else: one step each.
    Other,
}

/// Snapshots of the line (and cursor) before each edit, newest last.
struct Undo {
    steps: Vec<(Vec<char>, usize)>,
    /// The kind of the last edit, while a run of the same kind can still grow.
    run: Option<EditKind>,
}

impl Undo {
    fn new() -> Undo {
        Undo { steps: Vec::new(), run: None }
    }

    /// Remembers the line as it was before an edit of `kind`. A typed character right
    /// after another typed character joins its step instead of making a new one.
    fn save(&mut self, buf: &[char], pos: usize, kind: EditKind) {
        if kind != EditKind::Other && self.run == Some(kind) {
            return;
        }
        if self.steps.len() >= UNDO_LIMIT {
            self.steps.remove(0);
        }
        self.steps.push((buf.to_vec(), pos));
        self.run = Some(kind);
    }

    /// Ends the current run (the cursor moved, or another key was pressed).
    fn break_run(&mut self) {
        self.run = None;
    }

    /// The line and cursor before the last edit, if there is one.
    fn undo(&mut self) -> Option<(Vec<char>, usize)> {
        self.run = None;
        self.steps.pop()
    }
}

/// How many temporary files Alt+E has made (numbers their names).
static EDIT_FILES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Writes `text` to a temporary file, opens it in the editor, and returns what it
/// holds afterwards (without the one trailing newline, and with line ends and control
/// characters cleaned up like a paste). The file is removed.
fn run_editor(ed: &ExternalEditor, text: &str) -> Result<String, String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::process::CommandExt;
    // a new file only you can read; a name that's taken (left over from an oxsh that
    // was killed) is skipped
    let (path, mut file) = loop {
        let n = EDIT_FILES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("oxsh-edit-{}-{n}.sh", sys::getpid()));
        match std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path) {
            Ok(file) => break (path, file),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && n % 100 != 99 => continue,
            Err(e) => return Err(format!("can't create a temporary file {}: {e}", path.display())),
        }
    };
    let written = file.write_all(format!("{text}\n").as_bytes());
    drop(file);
    if let Err(e) = written {
        let _ = std::fs::remove_file(&path);
        return Err(format!("can't write {}: {e}", path.display()));
    }
    let mut cmd = std::process::Command::new(&ed.program);
    cmd.args(&ed.args).arg(&path).env_clear().envs(ed.env.iter().map(|(k, v)| (k, v)));
    // SAFETY: only signal() runs between fork and exec, which is async-signal-safe.
    // Ctrl+C and Ctrl+\ work in the editor again; Ctrl+Z stays off, because the shell
    // would wait for a stopped editor forever.
    unsafe {
        cmd.pre_exec(|| {
            for s in [sys::SIGINT, sys::SIGQUIT, sys::SIGPIPE] {
                sys::default_signal(s);
            }
            Ok(())
        });
    }
    let status = cmd.status();
    let back = std::fs::read(&path);
    let _ = std::fs::remove_file(&path);
    let status = status.map_err(|e| format!("can't run the editor {}: {e}", ed.program))?;
    if !status.success() {
        let code = status.code().map(|c| c.to_string()).unwrap_or_else(|| "a signal".into());
        return Err(format!("the editor {} exited with {code}, so the line is unchanged", ed.program));
    }
    let back = back.map_err(|e| format!("can't read back {}: {e}", path.display()))?;
    // cleaned up like a paste: \r\n line ends (and stray control characters) would
    // break the display of the line
    let back = paste_text(&back);
    Ok(back.strip_suffix('\n').unwrap_or(&back).to_string())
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
    pub fn read_line(&mut self, prompt: &str, helper: &dyn Helper) -> io::Result<ReadResult> {
        self.buf.clear();
        self.pos = 0;
        self.cursor_row = 0;
        self.enable_raw();
        // If the previous output didn't end with a newline, mark it with a reverse ⏎ and
        // move to a fresh line (the same trick zsh and fish use).
        let cols = sys::term_width();
        self.write(&format!("\x1b[7m⏎\x1b[0m{}\r\x1b[K", " ".repeat(cols.saturating_sub(1))));
        self.write(PASTE_ON);
        let result = self.edit(prompt, helper);
        self.write(PASTE_OFF);
        self.disable_raw();
        result
    }

    fn read_key(&self) -> io::Result<Key> {
        decode_key(&mut Terminal)
    }

    fn edit(&mut self, prompt: &str, helper: &dyn Helper) -> io::Result<ReadResult> {
        let mut hist_pos: Option<usize> = None; // index into history while browsing
        let mut hist_prefix = String::new();
        let mut saved_line = String::new();
        let mut undo = Undo::new();
        // after Alt+.: where the inserted argument is (start, length) and which entry it came from
        let mut last_arg: Option<(usize, usize, usize)> = None;
        self.refresh(prompt, helper, true);
        loop {
            let key = self.read_key()?;
            let before = (self.buf.clone(), self.pos);
            let mut browsing = false;
            let mut inserted_arg = None;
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
                // the input ended (terminal or pipe closed): no more keys will ever come,
                // so stop. A half-typed line is dropped, never run.
                Key::EndOfInput => {
                    self.write("\r\n");
                    return Ok(ReadResult::Eof);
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
                Key::Paste(ref text) => self.pos = insert_text(&mut self.buf, self.pos, text),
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
                        self.accept_hint_word(helper);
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
                    let k = self.kill_ring.clone();
                    self.pos = insert_text(&mut self.buf, self.pos, &k);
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
                    browsing = true;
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
                }
                Key::Ctrl(b'r') => {
                    if let Some(r) = self.search(prompt, helper)? {
                        return Ok(r);
                    }
                }
                Key::Tab => self.complete(prompt, helper),
                Key::ToggleSudo => {
                    let hist = helper.history();
                    let (buf, pos) = toggle_sudo(&self.buf, self.pos, hist.last().copied());
                    self.buf = buf;
                    self.pos = pos;
                }
                Key::LastArg => {
                    let hist = helper.history();
                    // pressed again: replace the argument inserted last time with an older one
                    let (from, skip) = match last_arg {
                        Some((start, len, index)) => {
                            let old: String = self.buf[start..start + len].iter().collect();
                            self.buf.drain(start..start + len);
                            self.pos = start;
                            (index, old)
                        }
                        None => (hist.len(), String::new()),
                    };
                    match older_last_argument(&hist, from, &skip) {
                        Some((index, arg)) => {
                            let start = self.pos;
                            self.pos = insert_text(&mut self.buf, start, &arg);
                            inserted_arg = Some((start, self.pos - start, index));
                        }
                        None => {
                            // nothing older: put the previous one back and ring the bell
                            if let Some((start, _, index)) = last_arg {
                                self.pos = insert_text(&mut self.buf, start, &skip);
                                inserted_arg = Some((start, self.pos - start, index));
                            }
                            self.write("\x07");
                        }
                    }
                }
                Key::Undo => match undo.undo() {
                    Some((buf, pos)) => {
                        self.buf = buf;
                        self.pos = pos.min(self.buf.len());
                    }
                    None => self.write("\x07"),
                },
                Key::EditInEditor => self.edit_in_editor(prompt, helper),
                Key::Escape | Key::Unknown | Key::Ctrl(_) => {}
            }
            // remember the line before this key changed it, for undo
            if key != Key::Undo {
                if self.buf != before.0 {
                    let kind = match key {
                        Key::Char(_) => EditKind::Typing,
                        Key::LastArg => EditKind::Arguments,
                        _ if browsing => EditKind::Browsing,
                        _ => EditKind::Other,
                    };
                    undo.save(&before.0, before.1, kind);
                } else if self.pos != before.1 || !browsing {
                    undo.break_run();
                }
            }
            if !browsing {
                hist_pos = None;
            }
            last_arg = inserted_arg;
            self.refresh(prompt, helper, true);
        }
    }

    /// Alt+F / Ctrl+→ at the end of the line: accept one word of the suggestion.
    fn accept_hint_word(&mut self, helper: &dyn Helper) {
        let Some(h) = helper.hint(&self.line()) else { return };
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

    /// Alt+E: opens the line in the user's editor, with the terminal back in its normal
    /// mode, and puts what was saved back in the line (without running it).
    fn edit_in_editor(&mut self, prompt: &str, helper: &dyn Helper) {
        let text = self.line();
        // leave the line on the screen and start below it
        self.pos = self.buf.len();
        self.refresh(prompt, helper, false);
        self.write("\r\n");
        self.cursor_row = 0;
        let editor = match helper.external_editor() {
            Ok(e) => e,
            Err(msg) => {
                self.write(&format!("oxsh: {msg}\r\n"));
                return;
            }
        };
        self.write(PASTE_OFF);
        self.disable_raw();
        let result = run_editor(&editor, &text);
        self.enable_raw();
        self.write(PASTE_ON);
        match result {
            Ok(new) => self.set_line(&new),
            Err(msg) => self.write(&format!("oxsh: {msg}\r\n")),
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
        // newlines inside a multi-line command are shown as a dim ↵ and tabs as a dim ⇥
        // (each still one column)
        let shown;
        let highlighted = if highlighted.contains(['\n', '\t']) {
            shown = highlighted.replace('\n', "\x1b[2m↵\x1b[22m").replace('\t', "\x1b[2m⇥\x1b[22m");
            shown.as_str()
        } else {
            highlighted
        };
        let hint = hint.map(|h| h.replace('\t', "⇥"));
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
    fn search(&mut self, prompt: &str, helper: &dyn Helper) -> io::Result<Option<ReadResult>> {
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
            // a pasted tab is shown as ⇥, one column like everywhere else
            let p = format!("\x1b[2m({label})\x1b[0m '{}': ", query.replace('\t', "⇥"));
            let hl = helper.highlight(&shown);
            self.draw(&p, &hl, None);
            match self.read_key()? {
                Key::Char(c) => {
                    query.push(c);
                    skip = 0;
                }
                // pasting into the search: the first line of the text
                Key::Paste(text) => {
                    query.push_str(text.lines().next().unwrap_or(""));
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
    use std::collections::VecDeque;

    /// Bytes to decode, as if typed all at once.
    struct Bytes(VecDeque<u8>);

    impl ByteSource for Bytes {
        fn next_byte(&mut self) -> io::Result<Option<u8>> {
            Ok(self.0.pop_front())
        }

        fn more_within(&mut self, _ms: i32) -> bool {
            !self.0.is_empty()
        }
    }

    /// Every key in `bytes`.
    fn keys(bytes: &[u8]) -> Vec<Key> {
        let mut src = Bytes(bytes.iter().copied().collect());
        let mut out = Vec::new();
        while !src.0.is_empty() {
            out.push(decode_key(&mut src).unwrap());
        }
        out
    }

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

    #[test]
    fn decodes_plain_keys() {
        assert_eq!(keys(b"a\r\t\x7f"), [Key::Char('a'), Key::Enter, Key::Tab, Key::Backspace]);
        assert_eq!(keys("é❯".as_bytes()), [Key::Char('é'), Key::Char('❯')]);
        assert_eq!(keys(b"\x01\x12\x03"), [Key::Ctrl(b'a'), Key::Ctrl(b'r'), Key::Ctrl(b'c')]);
        assert_eq!(decode_key(&mut Bytes(VecDeque::new())).unwrap(), Key::EndOfInput);
    }

    #[test]
    fn decodes_escape_sequences() {
        assert_eq!(keys(b"\x1b[A\x1b[B\x1b[C\x1b[D"), [Key::Up, Key::Down, Key::Right, Key::Left]);
        assert_eq!(keys(b"\x1bOH\x1b[F\x1b[3~\x1b[1~"), [Key::Home, Key::End, Key::Delete, Key::Home]);
        // Ctrl+← →, Alt+← → (two ways), Alt+B Alt+F
        assert_eq!(keys(b"\x1b[1;5D\x1b[1;5C"), [Key::WordLeft, Key::WordRight]);
        assert_eq!(keys(b"\x1b[1;3D\x1b[1;3C"), [Key::WordLeft, Key::WordRight]);
        assert_eq!(keys(b"\x1b\x1b[D\x1b\x1b[C"), [Key::WordLeft, Key::WordRight]);
        assert_eq!(
            keys(b"\x1bb\x1bf\x1bd\x1b\x7f"),
            [Key::WordLeft, Key::WordRight, Key::KillWordRight, Key::KillWordLeftAlt]
        );
        assert_eq!(keys(b"\x1b"), [Key::Escape]);
        // a long run of Esc bytes is decoded without deep recursion
        assert_eq!(keys(&[0x1b; 200_000]).len(), 66_667);
        assert_eq!(keys(b"\x1b[99Z"), [Key::Unknown]);
    }

    #[test]
    fn decodes_new_keys() {
        assert_eq!(keys(b"\x1bs\x1be\x1b."), [Key::ToggleSudo, Key::EditInEditor, Key::LastArg]);
        assert_eq!(keys(b"\x18\x05"), [Key::EditInEditor]);
        assert_eq!(keys(b"\x18x"), [Key::Unknown]);
        assert_eq!(keys(b"\x1a\x1f"), [Key::Undo, Key::Undo]);
    }

    #[test]
    fn decodes_bracketed_paste() {
        let k = keys(b"\x1b[200~echo a\r\necho\tb\rls\x1b[201~x");
        assert_eq!(k, [Key::Paste("echo a\necho\tb\nls".into()), Key::Char('x')]);
        // other control characters are dropped; a paste that never ends takes the rest
        assert_eq!(keys(b"\x1b[200~a\x07\x1b[1mb"), [Key::Paste("a[1mb".into())]);
        assert_eq!(keys("\x1b[200~ünï\x1b[201~".as_bytes()), [Key::Paste("ünï".into())]);
    }

    #[test]
    fn pasting_inserts_at_the_cursor() {
        let mut buf: Vec<char> = "echo ".chars().collect();
        let pos = insert_text(&mut buf, 5, "a\nb\tc");
        assert_eq!(buf.iter().collect::<String>(), "echo a\nb\tc");
        assert_eq!(pos, 10);
        let mut buf: Vec<char> = "ab".chars().collect();
        assert_eq!(insert_text(&mut buf, 1, "XY"), 3);
        assert_eq!(buf.iter().collect::<String>(), "aXYb");
    }

    /// Runs toggle_sudo on `line` with the cursor at `pos`.
    fn sudo(line: &str, pos: usize, prev: Option<&str>) -> (String, usize) {
        let buf: Vec<char> = line.chars().collect();
        let (b, p) = toggle_sudo(&buf, pos, prev);
        (b.into_iter().collect(), p)
    }

    #[test]
    fn toggles_sudo() {
        assert_eq!(sudo("apt update", 3, None), ("sudo apt update".into(), 8));
        assert_eq!(sudo("sudo apt update", 8, None), ("apt update".into(), 3));
        assert_eq!(sudo("sudo apt", 2, None), ("apt".into(), 0));
        assert_eq!(sudo("sudo", 4, None), ("".into(), 0));
        // leading spaces stay first
        assert_eq!(sudo("  ls", 4, None), ("  sudo ls".into(), 9));
        assert_eq!(sudo("  sudo ls", 9, None), ("  ls".into(), 4));
        // an empty line: the previous command
        assert_eq!(sudo("", 0, Some("rm x")), ("sudo rm x".into(), 9));
        assert_eq!(sudo(" ", 1, None), (" ".into(), 1));
        assert_eq!(sudo("sudoku", 6, None), ("sudo sudoku".into(), 11));
        // all the spaces after sudo go, so the line doesn't start with a space (which
        // would keep it out of the history)
        assert_eq!(sudo("sudo   ls", 9, None), ("ls".into(), 2));
        // the previous command already had sudo: not twice
        assert_eq!(sudo("", 0, Some("sudo rm x")), ("sudo rm x".into(), 9));
    }

    #[test]
    fn finds_last_arguments() {
        assert_eq!(last_argument("cp a.txt backup/").as_deref(), Some("backup/"));
        assert_eq!(last_argument("mv x 'my file.txt'").as_deref(), Some("'my file.txt'"));
        assert_eq!(last_argument("echo \"a \\\" b\"").as_deref(), Some("\"a \\\" b\""));
        assert_eq!(last_argument("cat my\\ file").as_deref(), Some("my\\ file"));
        assert_eq!(last_argument("ls > out.txt").as_deref(), Some("out.txt"));
        assert_eq!(last_argument("make &").as_deref(), Some("make"));
        assert_eq!(last_argument("ls | grep foo # find it").as_deref(), Some("foo"));
        assert_eq!(last_argument("ls a#b").as_deref(), Some("a#b"));
        assert_eq!(last_argument("ls").as_deref(), Some("ls"));
        assert_eq!(last_argument("  "), None);
        assert_eq!(last_argument("# only a comment"), None);
    }

    #[test]
    fn cycles_through_older_last_arguments() {
        let hist = ["vim a.txt", "ls", "# note", "cat b.txt", "less b.txt"];
        assert_eq!(older_last_argument(&hist, 5, ""), Some((4, "b.txt".into())));
        // pressing again skips the same argument
        assert_eq!(older_last_argument(&hist, 4, "b.txt"), Some((1, "ls".into())));
        assert_eq!(older_last_argument(&hist, 1, "ls"), Some((0, "a.txt".into())));
        assert_eq!(older_last_argument(&hist, 0, "a.txt"), None);
        assert_eq!(older_last_argument(&[], 0, ""), None);
    }

    #[test]
    fn undo_joins_typed_characters() {
        let mut u = Undo::new();
        let chars = |s: &str| s.chars().collect::<Vec<char>>();
        // type "ab", then delete a word, then type "c"
        u.save(&chars(""), 0, EditKind::Typing);
        u.save(&chars("a"), 1, EditKind::Typing);
        u.save(&chars("ab"), 2, EditKind::Other);
        u.save(&chars(""), 0, EditKind::Typing);
        assert_eq!(u.undo(), Some((chars(""), 0)));
        assert_eq!(u.undo(), Some((chars("ab"), 2)));
        assert_eq!(u.undo(), Some((chars(""), 0)));
        assert_eq!(u.undo(), None);
        // moving the cursor ends a run of typing
        u.save(&chars(""), 0, EditKind::Typing);
        u.break_run();
        u.save(&chars("x"), 1, EditKind::Typing);
        assert_eq!(u.undo(), Some((chars("x"), 1)));
        assert_eq!(u.undo(), Some((chars(""), 0)));
        // two Other edits are two steps
        u.save(&chars("a"), 1, EditKind::Other);
        u.save(&chars("b"), 1, EditKind::Other);
        assert_eq!(u.steps.len(), 2);
    }

    #[test]
    fn undo_keeps_a_limited_number_of_steps() {
        let mut u = Undo::new();
        for i in 0..UNDO_LIMIT + 10 {
            u.save(&[], i, EditKind::Other);
        }
        assert_eq!(u.steps.len(), UNDO_LIMIT);
        assert_eq!(u.steps[0].1, 10);
    }

    #[test]
    fn runs_an_editor_on_the_line() {
        let ed = |script: &str| ExternalEditor {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into(), "sh".into()],
            env: vec![],
        };
        // the editor sees the line (with a newline) and its changes come back
        let got = run_editor(&ed("grep -qx 'echo hi' \"$1\" && printf 'echo bye\\nls\\n' > \"$1\""), "echo hi");
        assert_eq!(got, Ok("echo bye\nls".into()));
        // Windows line ends and control characters are cleaned up like a paste
        let got = run_editor(&ed("printf 'echo a\\r\\necho\\033b\\r\\n' > \"$1\""), "x");
        assert_eq!(got, Ok("echo a\nechob".into()));
        let err = run_editor(&ed("exit 3"), "x").unwrap_err();
        assert!(err.contains("exited with 3"), "{err}");
        // a file left over with the next name is skipped, not an error
        let n = EDIT_FILES.load(std::sync::atomic::Ordering::Relaxed);
        let stale = std::env::temp_dir().join(format!("oxsh-edit-{}-{n}.sh", sys::getpid()));
        std::fs::write(&stale, "old").unwrap();
        assert_eq!(run_editor(&ed("true"), "kept"), Ok("kept".into()));
        assert_eq!(std::fs::read_to_string(&stale).unwrap(), "old");
        std::fs::remove_file(&stale).unwrap();
        let missing = ExternalEditor { program: "/nonexistent/editor".into(), args: vec![], env: vec![] };
        assert!(run_editor(&missing, "x").unwrap_err().starts_with("can't run the editor"));
    }
}
