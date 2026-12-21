//! Command history, saved to `$XDG_DATA_HOME/oxsh/history` (default
//! `~/.local/share/oxsh/history`), one entry per line.
//!
//! A line is either
//!
//! * `\@<when> <duration> <status> <command>`: when the command started (seconds since
//!   the Unix epoch), how long it ran (seconds), its exit status, and the command; or
//! * `<command>` alone: the format before v0.5.0, still read (and kept) as it is.
//!
//! In both, newlines inside multi-line commands are stored as `\n` and backslashes as
//! `\\`. Because every backslash in a command is doubled, a command line can never
//! start with `\@`, so the two kinds can't be mixed up. A `\@` line whose numbers
//! don't read back is treated as a plain command, so nothing is ever lost.
//!
//! A command is written twice: when it starts, with `-` for the duration and status
//! (`\@1734790000 - - vim notes.txt`), and again when it finishes. So a command is
//! saved even if it never finishes (`exec vim`, a terminal closed while it runs). When
//! the file is read, the finished line replaces the started one (same time and command).

use crate::data::Value;
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;

const MAX_ENTRIES: usize = 10_000;

/// Starts a line with timestamps.
const MARK: &str = "\\@";

/// One command in the history.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub command: String,
    /// When it started, in seconds since the Unix epoch (unknown for old entries).
    pub when: Option<i64>,
    /// How long it ran, in seconds (unknown for old entries and while it runs).
    pub duration: Option<i64>,
    /// Its exit status (unknown for old entries and while it runs).
    pub status: Option<i32>,
}

impl Entry {
    /// An entry with only the command, like the ones saved before v0.5.0.
    pub fn plain(command: &str) -> Entry {
        Entry { command: command.to_string(), when: None, duration: None, status: None }
    }
}

pub fn path() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("OXSH_HISTFILE") {
        return Some(PathBuf::from(p));
    }
    let base = match std::env::var("XDG_DATA_HOME") {
        Ok(d) if !d.is_empty() => PathBuf::from(d),
        _ => PathBuf::from(std::env::var("HOME").ok()?).join(".local/share"),
    };
    Some(base.join("oxsh/history"))
}

/// The file whose existence means the one-time welcome was shown: `welcomed`, next to
/// the history file.
pub fn welcome_marker() -> Option<PathBuf> {
    let p = path()?;
    let dir = p.parent().filter(|d| !d.as_os_str().is_empty())?;
    Some(dir.join("welcomed"))
}

fn encode(entry: &str) -> String {
    entry.replace('\\', "\\\\").replace('\n', "\\n")
}

fn decode(line: &str) -> String {
    let mut out = String::new();
    let mut it = line.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('n') => out.push('\n'),
                Some(o) => out.push(o),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// One line of the history file for an entry: with timestamps when the start time is
/// known (`-` for an unknown duration or status), otherwise the old plain format (so
/// old entries are written back unchanged).
fn to_line(e: &Entry) -> String {
    let num = |n: Option<i64>| n.map_or("-".to_string(), |n| n.to_string());
    match e.when {
        Some(w) => format!("{MARK}{w} {} {} {}", num(e.duration), num(e.status.map(i64::from)), encode(&e.command)),
        None => encode(&e.command),
    }
}

/// Reads one line of the history file, in either format.
fn from_line(line: &str) -> Entry {
    // a number, or `-` for "not known"
    fn num<T: std::str::FromStr>(field: Option<&str>) -> Option<Option<T>> {
        match field? {
            "-" => Some(None),
            f => f.parse().ok().map(Some),
        }
    }
    let timed = line.strip_prefix(MARK).and_then(|rest| {
        let mut f = rest.splitn(4, ' ');
        let when = f.next()?.parse().ok()?;
        let duration = num(f.next())?;
        let status = num(f.next())?;
        let command = decode(f.next()?);
        Some(Entry { command, when: Some(when), duration, status })
    });
    timed.unwrap_or_else(|| Entry::plain(&decode(line)))
}

/// The entries in the lines of a history file. The line written when a command
/// finished replaces the one written when it started.
fn parse(text: &str) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();
    // started commands that haven't finished yet: (when, command) -> their places in
    // entries, oldest first (two terminals may start the same command in one second)
    let mut started: HashMap<(i64, String), Vec<usize>> = HashMap::new();
    for e in text.lines().filter(|l| !l.is_empty()).map(from_line) {
        let Some(when) = e.when else {
            entries.push(e);
            continue;
        };
        let waiting = started.entry((when, e.command.clone())).or_default();
        if e.status.is_none() {
            waiting.push(entries.len());
            entries.push(e);
        } else if !waiting.is_empty() {
            let i = waiting.remove(0);
            entries[i] = e;
        } else {
            entries.push(e);
        }
    }
    entries
}

pub fn load() -> Vec<Entry> {
    let Some(p) = path() else { return vec![] };
    let Ok(bytes) = fs::read(&p) else { return vec![] };
    let text = String::from_utf8_lossy(&bytes);
    let mut entries = parse(&text);
    // two lines per command: rewrite the file once it holds too many, but never one
    // that isn't valid UTF-8 (that would change the bytes that aren't)
    if text.lines().count() > MAX_ENTRIES * 2 && std::str::from_utf8(&bytes).is_ok() {
        entries.drain(..entries.len().saturating_sub(MAX_ENTRIES));
        // every entry in the format it had
        let body: String = entries.iter().map(|e| to_line(e) + "\n").collect();
        let _ = fs::write(&p, body);
    } else if entries.len() > MAX_ENTRIES {
        entries.drain(..entries.len() - MAX_ENTRIES);
    }
    entries
}

/// Appends one entry to the history file: when a command starts, and again when it
/// has finished.
pub fn append(entry: &Entry) {
    let Some(p) = path() else { return };
    if let Some(dir) = p.parent() {
        let _ = fs::create_dir_all(dir);
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&p) {
        let _ = writeln!(f, "{}", to_line(entry));
    }
}

pub fn clear_file() {
    if let Some(p) = path() {
        let _ = fs::write(p, "");
    }
}

/// The history as a table: command, when, duration and status. What isn't known
/// (for entries saved before v0.5.0, or the command running right now) is empty.
pub fn table(entries: &[Entry]) -> Value {
    let opt = |v: Option<Value>| v.unwrap_or(Value::Nothing);
    Value::List(
        entries
            .iter()
            .map(|e| {
                Value::Record(vec![
                    ("command".into(), Value::Str(e.command.clone())),
                    ("when".into(), opt(e.when.map(Value::Date))),
                    ("duration".into(), opt(e.duration.map(Value::Duration))),
                    ("status".into(), opt(e.status.map(|s| Value::Int(s as i64)))),
                ])
            })
            .collect(),
    )
}

/// The column names of [`table`], for completion.
pub const COLUMNS: &[&str] = &["command", "when", "duration", "status"];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        for s in ["simple", "two\nlines", r"back\slash", "trailing\\", r"lit\n", r"\@1 2 3 x", "@x"] {
            assert_eq!(decode(&encode(s)), s);
            assert!(!encode(s).contains('\n'));
            // a command alone can never look like a line with timestamps
            assert!(!encode(s).starts_with(MARK));
            assert_eq!(from_line(&to_line(&Entry::plain(s))), Entry::plain(s));
            let timed = Entry { command: s.into(), when: Some(1_700_000_000), duration: Some(3), status: Some(1) };
            assert_eq!(from_line(&to_line(&timed)), timed);
        }
    }

    #[test]
    fn old_and_new_lines() {
        assert_eq!(from_line("ls -l"), Entry::plain("ls -l"));
        assert_eq!(from_line(r"echo a\nb"), Entry::plain("echo a\nb"));
        let e = from_line(r"\@1700000000 12 0 git commit -m 'a b'");
        assert_eq!(e.command, "git commit -m 'a b'");
        assert_eq!((e.when, e.duration, e.status), (Some(1_700_000_000), Some(12), Some(0)));
        // a damaged timestamp line keeps its text instead of being dropped
        assert_eq!(from_line(r"\@soon 1 0 ls").command, "@soon 1 0 ls");
        // a command that is running: its duration and status are written as -
        let running = Entry { command: "x".into(), when: Some(5), duration: None, status: None };
        assert_eq!(to_line(&running), r"\@5 - - x");
        assert_eq!(from_line(r"\@5 - - x"), running);
    }

    #[test]
    fn finished_replaces_started() {
        let text = "old\n\\@5 - - vim\n\\@6 - - exec top\n\\@5 9 0 vim\n\\@5 1 2 vim\n";
        let e = parse(text);
        let summary: Vec<_> = e.iter().map(|e| (e.command.as_str(), e.when, e.duration, e.status)).collect();
        assert_eq!(
            summary,
            [
                ("old", None, None, None),
                // started at 5 and finished 9 seconds later, in its own place
                ("vim", Some(5), Some(9), Some(0)),
                // started and never finished: still in the history
                ("exec top", Some(6), None, None),
                // a second line for the same start: another run of the same command
                ("vim", Some(5), Some(1), Some(2)),
            ]
        );
        // two terminals started the same command in the same second
        let both = parse("\\@7 - - ls\n\\@7 - - ls\n\\@7 0 0 ls\n\\@7 0 1 ls\n");
        assert_eq!(both.iter().map(|e| e.status).collect::<Vec<_>>(), [Some(0), Some(1)]);
    }

    #[test]
    fn as_a_table() {
        let t = table(&[
            Entry::plain("old"),
            Entry { command: "new".into(), when: Some(10), duration: Some(2), status: Some(1) },
        ]);
        let Value::List(rows) = t else { panic!() };
        assert_eq!(
            rows[1],
            Value::Record(vec![
                ("command".into(), Value::Str("new".into())),
                ("when".into(), Value::Date(10)),
                ("duration".into(), Value::Duration(2)),
                ("status".into(), Value::Int(1)),
            ])
        );
        let Value::Record(old) = &rows[0] else { panic!() };
        assert_eq!(old[1].1, Value::Nothing);
        let Value::Record(new) = &rows[1] else { panic!() };
        assert_eq!(new.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), COLUMNS);
    }
}
