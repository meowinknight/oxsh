//! Command history, saved to `$XDG_DATA_HOME/oxsh/history` (default
//! `~/.local/share/oxsh/history`), one entry per line. Newlines inside multi-line
//! commands are stored as `\n` and backslashes as `\\`.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;

const MAX_ENTRIES: usize = 10_000;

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

pub fn load() -> Vec<String> {
    let Some(p) = path() else { return vec![] };
    let Ok(text) = fs::read_to_string(&p) else { return vec![] };
    let mut entries: Vec<String> = text.lines().filter(|l| !l.is_empty()).map(decode).collect();
    if entries.len() > MAX_ENTRIES {
        entries.drain(..entries.len() - MAX_ENTRIES);
        // rewrite the file trimmed
        let body: String = entries.iter().map(|e| encode(e) + "\n").collect();
        let _ = fs::write(&p, body);
    }
    entries
}

/// Appends one entry to the history file.
pub fn append(entry: &str) {
    let Some(p) = path() else { return };
    if let Some(dir) = p.parent() {
        let _ = fs::create_dir_all(dir);
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&p) {
        let _ = writeln!(f, "{}", encode(entry));
    }
}

pub fn clear_file() {
    if let Some(p) = path() {
        let _ = fs::write(p, "");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        for s in ["simple", "two\nlines", r"back\slash", "trailing\\", r"lit\n"] {
            assert_eq!(decode(&encode(s)), s);
            assert!(!encode(s).contains('\n'));
        }
    }
}
