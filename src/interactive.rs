//! Interactive features: syntax highlighting, tab completion and autosuggestions
//! (the [`Helper`] the line editor calls), plus the prompt.

use crate::editor::{Completion, Helper};
use crate::parser::KEYWORDS;
use crate::shell::{BUILTINS, Shell};
use std::fs;

const RESET: &str = "\x1b[0m";
const CMD_OK: &str = "\x1b[32m"; // green
const CMD_BAD: &str = "\x1b[31m"; // red
const KEYWORD: &str = "\x1b[35m"; // magenta
const STRING: &str = "\x1b[33m"; // yellow
const VAR: &str = "\x1b[36m"; // cyan
const OP: &str = "\x1b[34m"; // blue
const COMMENT: &str = "\x1b[90m"; // grey
const OPTION: &str = "\x1b[37m"; // light grey

/// Characters that need a backslash when inserted by completion.
const SPECIAL: &str = " \t'\"\\$&;|<>()*?[]#~{}!`";

pub fn escape_for_shell(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if SPECIAL.contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn unescape_word(s: &str) -> String {
    let mut out = String::new();
    let mut esc = false;
    for c in s.chars() {
        if esc {
            out.push(c);
            esc = false;
        } else if c == '\\' {
            esc = true;
        } else if c != '\'' && c != '"' {
            out.push(c);
        }
    }
    out
}

/// Words after which the next word is a command again.
fn keeps_command_position(word: &str) -> bool {
    matches!(word, "if" | "then" | "elif" | "else" | "while" | "until" | "do" | "!" | "{" | "time" | "exec" | "command")
}

impl Shell {
    fn is_runnable(&self, name: &str) -> bool {
        let plain = unescape_word(name);
        self.command_kind(&plain).is_some()
            || (plain.contains('/') && std::path::Path::new(&self.expand_tilde_simple(&plain)).is_file())
    }

    fn expand_tilde_simple(&self, s: &str) -> String {
        if s == "~" {
            self.home()
        } else if let Some(r) = s.strip_prefix("~/") {
            format!("{}/{r}", self.home().trim_end_matches('/'))
        } else {
            s.to_string()
        }
    }

    /// Is the word ending at char index `start` in command position?
    fn in_command_position(&self, before: &[char]) -> bool {
        let text: String = before.iter().collect();
        let t = text.trim_end();
        if t.is_empty() {
            return true;
        }
        if t.ends_with(['|', ';', '&', '(', '\n']) {
            return true;
        }
        let last = t.rsplit(|c: char| c.is_whitespace() || "|;&(".contains(c)).next().unwrap_or("");
        keeps_command_position(last)
    }

    /// Is the word starting after `before` the first argument of `help`?
    fn is_help_argument(&self, before: &[char]) -> bool {
        let text: String = before.iter().collect();
        let Some(rest) = text.strip_suffix(char::is_whitespace) else { return false };
        let rest = rest.trim_end();
        let Some(head) = rest.strip_suffix("help") else { return false };
        let chars: Vec<char> = head.chars().collect();
        (head.is_empty() || head.ends_with(|c: char| c.is_whitespace() || "|;&(".contains(c)))
            && self.in_command_position(&chars)
    }
}

impl Helper for Shell {
    fn highlight(&self, line: &str) -> String {
        let c: Vec<char> = line.chars().collect();
        let mut out = String::new();
        let mut i = 0;
        let mut cmd_pos = true;
        let mut after_redirect = false;
        while i < c.len() {
            let ch = c[i];
            if ch == ' ' || ch == '\t' {
                out.push(ch);
                i += 1;
                continue;
            }
            if ch == '#' {
                out.push_str(COMMENT);
                out.extend(&c[i..]);
                out.push_str(RESET);
                break;
            }
            if "|;&()".contains(ch) || ch == '\n' {
                let mut op = String::from(ch);
                if i + 1 < c.len() && (c[i + 1] == ch && "|&;".contains(ch)) {
                    op.push(c[i + 1]);
                }
                if ch == '&' && c.get(i + 1) == Some(&'>') {
                    op.push('>');
                    after_redirect = true;
                } else {
                    cmd_pos = true;
                }
                out.push_str(OP);
                out.push_str(&op);
                out.push_str(RESET);
                i += op.chars().count();
                continue;
            }
            // a redirection like 2> or >> or <
            let mut j = i;
            while j < c.len() && c[j].is_ascii_digit() {
                j += 1;
            }
            if j < c.len() && (c[j] == '<' || c[j] == '>') {
                let mut k = j + 1;
                while k < c.len() && (c[k] == '>' || c[k] == '&' || c[k] == '<' || c[k] == '-') {
                    k += 1;
                }
                out.push_str(OP);
                out.extend(&c[i..k]);
                out.push_str(RESET);
                i = k;
                after_redirect = true;
                continue;
            }
            // a word: find its end, respecting quotes
            let start = i;
            let mut quote: Option<char> = None;
            while i < c.len() {
                let x = c[i];
                match quote {
                    Some(q) => {
                        if x == '\\' && q == '"' {
                            i += 1;
                        } else if x == q {
                            quote = None;
                        }
                    }
                    None => {
                        if x == '\\' {
                            i += 1;
                        } else if x == '\'' || x == '"' {
                            quote = Some(x);
                        } else if " \t|;&()<>\n".contains(x) {
                            break;
                        }
                    }
                }
                i += 1;
            }
            let i_end = i.min(c.len());
            let word: String = c[start..i_end].iter().collect();
            i = i_end;
            if after_redirect {
                after_redirect = false;
                out.push_str(&highlight_word(&word, None));
            } else if cmd_pos {
                if KEYWORDS.contains(&word.as_str()) {
                    out.push_str(KEYWORD);
                    out.push_str(&word);
                    out.push_str(RESET);
                    cmd_pos = keeps_command_position(&word);
                } else if word.contains('=')
                    && !word.starts_with('=')
                    && word.split('=').next().unwrap().chars().all(|x| x == '_' || x.is_ascii_alphanumeric())
                {
                    // NAME=value before the command
                    let (n, v) = word.split_once('=').unwrap();
                    out.push_str(VAR);
                    out.push_str(n);
                    out.push_str(RESET);
                    out.push('=');
                    out.push_str(&highlight_word(v, None));
                } else {
                    let color = if self.is_runnable(&word) { CMD_OK } else { CMD_BAD };
                    // still typing the first word: don't shout red until it's finished
                    let typing = i == c.len();
                    let color = if color == CMD_BAD && typing && self.has_command_prefix(&unescape_word(&word)) {
                        CMD_OK
                    } else {
                        color
                    };
                    out.push_str(&highlight_word(&word, Some(color)));
                    cmd_pos = keeps_command_position(&word);
                }
            } else {
                let base = if word.starts_with('-') { Some(OPTION) } else { None };
                out.push_str(&highlight_word(&word, base));
            }
        }
        out
    }

    fn hint(&self, line: &str) -> Option<String> {
        if line.trim().is_empty() {
            return None;
        }
        // newest history entry that extends what's typed
        for e in self.history.iter().rev() {
            if e.len() > line.len() && e.starts_with(line) && !e.contains('\n') {
                return Some(e[line.len()..].to_string());
            }
        }
        // otherwise, a unique completion of the last word
        if line.ends_with(' ') {
            return None;
        }
        let n = line.chars().count();
        let comp = self.complete(line, n);
        if comp.candidates.len() == 1 {
            let cur: String = line.chars().skip(comp.start).collect();
            let cand = comp.candidates[0].trim_end_matches(' ');
            if cand.len() > cur.len() && cand.starts_with(&cur) {
                return Some(cand[cur.len()..].to_string());
            }
        }
        None
    }

    fn complete(&self, line: &str, pos: usize) -> Completion {
        let c: Vec<char> = line.chars().collect();
        let pos = pos.min(c.len());
        // find the start of the word under the cursor (backslash-escaped spaces stay in it)
        let mut start = pos;
        while start > 0 {
            let x = c[start - 1];
            let escaped = start >= 2 && c[start - 2] == '\\';
            if !escaped && (x.is_whitespace() || "|;&<>()".contains(x)) {
                break;
            }
            start -= 1;
        }
        let raw: String = c[start..pos].iter().collect();
        let word = unescape_word(&raw);
        let mut cands: Vec<String> = Vec::new();

        if let Some(var) = word.strip_prefix('$') {
            let mut names: Vec<&String> = self.vars.keys().filter(|k| k.starts_with(var)).collect();
            names.sort();
            cands = names.into_iter().map(|n| format!("${n}")).collect();
        } else if self.is_help_argument(&c[..start]) {
            let mut names: Vec<&str> = crate::help::names().filter(|n| n.starts_with(&word)).collect();
            names.sort();
            names.dedup();
            cands = names.into_iter().map(|n| escape_for_shell(n) + " ").collect();
        } else if self.in_command_position(&c[..start])
            && !word.contains('/')
            && !word.starts_with('~')
            && !word.starts_with('.')
        {
            let mut names: Vec<String> = Vec::new();
            names.extend(BUILTINS.iter().map(|b| b.0.to_string()));
            names.extend(crate::data::DATA_COMMANDS.iter().map(|b| b.0.to_string()));
            names.extend(self.functions.keys().cloned());
            names.extend(self.aliases.keys().cloned());
            names.extend(self.path_commands().names.iter().cloned());
            names.retain(|n| n.starts_with(&word));
            names.sort();
            names.dedup();
            cands = names.into_iter().map(|n| escape_for_shell(&n) + " ").collect();
        } else {
            let only_exec = self.in_command_position(&c[..start]);
            let (dir_typed, prefix) = match word.rfind('/') {
                Some(k) => (&word[..=k], &word[k + 1..]),
                None => ("", word.as_str()),
            };
            let dir_real = if dir_typed.is_empty() { ".".to_string() } else { self.expand_tilde_simple(dir_typed) };
            if let Ok(rd) = fs::read_dir(&dir_real) {
                let mut entries: Vec<(String, bool)> = rd
                    .flatten()
                    .map(|e| {
                        let n = e.file_name().to_string_lossy().into_owned();
                        let is_dir = fs::metadata(e.path()).map(|m| m.is_dir()).unwrap_or(false);
                        (n, is_dir)
                    })
                    .filter(|(n, _)| n.starts_with(prefix) && (!n.starts_with('.') || prefix.starts_with('.')))
                    .filter(|(n, d)| !only_exec || *d || crate::sys::is_executable(&format!("{dir_real}/{n}")))
                    .collect();
                entries.sort();
                // `~/` stays as typed; the rest is escaped
                let typed_prefix = escape_for_shell(dir_typed).replacen("\\~", "~", 1);
                cands = entries
                    .into_iter()
                    .map(|(n, d)| format!("{typed_prefix}{}{}", escape_for_shell(&n), if d { "/" } else { " " }))
                    .collect();
            }
        }
        Completion { start, candidates: cands }
    }

    fn history(&self) -> &[String] {
        &self.history
    }
}

impl Shell {
    fn has_command_prefix(&self, prefix: &str) -> bool {
        if prefix.is_empty() || prefix.contains('/') {
            return true;
        }
        BUILTINS.iter().chain(crate::data::DATA_COMMANDS).any(|b| b.0.starts_with(prefix))
            || self.functions.keys().any(|k| k.starts_with(prefix))
            || self.aliases.keys().any(|k| k.starts_with(prefix))
            || self.path_commands().names.range(prefix.to_string()..).next().is_some_and(|n| n.starts_with(prefix))
    }

    /// The prompt: the `oxsh_prompt` function's output if defined, otherwise
    /// `user@host ~/dir (branch) ❯ ` with the arrow red after a failed command.
    pub fn prompt(&mut self) -> String {
        if self.functions.contains_key("oxsh_prompt") {
            let status = self.last_status;
            let list = crate::parser::parse("oxsh_prompt").unwrap_or_default();
            let p = self.command_substitution(&list);
            self.last_status = status;
            return p;
        }
        let user = self.peek_var("USER").unwrap_or("").to_string();
        let host = hostname();
        let cwd = std::env::current_dir().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        let home = self.home();
        let dir = if home != "/" && (cwd == home || cwd.starts_with(&format!("{home}/"))) {
            format!("~{}", &cwd[home.len()..])
        } else {
            cwd.clone()
        };
        let branch = git_branch(&cwd).map(|b| format!(" \x1b[35m({b})\x1b[0m")).unwrap_or_default();
        let status =
            if self.last_status != 0 { format!(" \x1b[31m[{}]\x1b[0m", self.last_status) } else { String::new() };
        let arrow_color = if self.last_status == 0 { "\x1b[32m" } else { "\x1b[31m" };
        let arrow = if crate::sys::euid() == 0 { "#" } else { "❯" };
        format!("\x1b[32m{user}@{host}\x1b[0m \x1b[36m{dir}\x1b[0m{branch}{status} {arrow_color}{arrow}\x1b[0m ")
    }
}

/// Colors the quoted strings and `$variables` inside a word, on top of `base`.
fn highlight_word(word: &str, base: Option<&str>) -> String {
    let base = base.unwrap_or("");
    let c: Vec<char> = word.chars().collect();
    let mut out = String::from(base);
    let mut i = 0;
    let mut quote: Option<char> = None;
    while i < c.len() {
        let x = c[i];
        match quote {
            None if x == '\'' || x == '"' => {
                quote = Some(x);
                out.push_str(STRING);
                out.push(x);
            }
            Some(q) if x == q => {
                out.push(x);
                out.push_str(RESET);
                out.push_str(base);
                quote = None;
            }
            Some('\'') => out.push(x),
            _ if x == '\\' => {
                out.push(x);
                if i + 1 < c.len() {
                    out.push(c[i + 1]);
                    i += 1;
                }
            }
            _ if x == '$' => {
                let resume = if quote.is_some() { STRING } else { base };
                out.push_str(VAR);
                out.push('$');
                let mut j = i + 1;
                if j < c.len() && (c[j] == '{' || c[j] == '(') {
                    let close = if c[j] == '{' { '}' } else { ')' };
                    while j < c.len() && c[j] != close {
                        out.push(c[j]);
                        j += 1;
                    }
                    if j < c.len() {
                        out.push(c[j]);
                        j += 1;
                    }
                } else {
                    while j < c.len()
                        && (c[j].is_ascii_alphanumeric() || c[j] == '_' || (j == i + 1 && "?$#@*!".contains(c[j])))
                    {
                        out.push(c[j]);
                        j += 1;
                        if "?$#@*!".contains(c[j - 1]) && j == i + 2 {
                            break;
                        }
                    }
                }
                out.push_str(RESET);
                out.push_str(resume);
                i = j;
                continue;
            }
            _ => out.push(x),
        }
        i += 1;
    }
    out.push_str(RESET);
    out
}

fn hostname() -> String {
    fs::read_to_string("/proc/sys/kernel/hostname")
        .or_else(|_| fs::read_to_string("/etc/hostname"))
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "localhost".into())
}

/// The current git branch (or short commit when detached), found by reading
/// `.git/HEAD` in this directory or a parent. No `git` process is started.
fn git_branch(cwd: &str) -> Option<String> {
    let mut dir = std::path::PathBuf::from(cwd);
    loop {
        let dotgit = dir.join(".git");
        if dotgit.is_dir() {
            return read_head(&dotgit);
        }
        if dotgit.is_file() {
            // worktrees and submodules: ".git" is a file pointing at the real git dir
            let text = fs::read_to_string(&dotgit).ok()?;
            let gitdir = text.trim().strip_prefix("gitdir:")?.trim();
            return read_head(&dir.join(gitdir));
        }
        if !dir.pop() {
            return None;
        }
    }
}

fn read_head(gitdir: &std::path::Path) -> Option<String> {
    let head = fs::read_to_string(gitdir.join("HEAD")).ok()?;
    let head = head.trim();
    match head.strip_prefix("ref: refs/heads/") {
        Some(b) => Some(b.to_string()),
        None => Some(head.chars().take(7).collect()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::visible_width;

    #[test]
    fn highlighting_keeps_the_text() {
        let sh = Shell::new("oxsh".into(), vec![]);
        for line in [
            "echo \"hi $USER\" | grep -i x > out.txt",
            "if true; then ls; fi # done",
            "A=1 nosuchcmd_zz 'x'",
            "echo ${HOME} $(pwd) $?",
        ] {
            let h = sh.highlight(line);
            assert_eq!(visible_width(&h), line.chars().count(), "{line}");
            let stripped: String = {
                let mut s = String::new();
                let mut esc = false;
                for ch in h.chars() {
                    if esc {
                        if ch.is_ascii_alphabetic() {
                            esc = false;
                        }
                    } else if ch == '\x1b' {
                        esc = true;
                    } else {
                        s.push(ch);
                    }
                }
                s
            };
            assert_eq!(stripped, line);
        }
    }

    #[test]
    fn unknown_commands_are_red() {
        let sh = Shell::new("oxsh".into(), vec![]);
        assert!(sh.highlight("nosuchcmd_zz arg").starts_with(CMD_BAD));
        assert!(sh.highlight("echo arg").starts_with(CMD_OK));
    }

    #[test]
    fn completes_builtins_and_variables() {
        let mut sh = Shell::new("oxsh".into(), vec![]);
        sh.set_var("OXSH_TEST_VAR", "1");
        let c = sh.complete("histo", 5);
        assert!(c.candidates.contains(&"history ".to_string()));
        let c = sh.complete("echo $OXSH_TEST_V", 17);
        assert_eq!(c.candidates, vec!["$OXSH_TEST_VAR".to_string()]);
        assert_eq!(c.start, 5);
    }

    #[test]
    fn completes_help_topics() {
        let sh = Shell::new("oxsh".into(), vec![]);
        assert_eq!(sh.complete("help ke", 7).candidates, vec!["keys ".to_string()]);
        assert_eq!(sh.complete("ls | help sort", 14).candidates, vec!["sort-by ".to_string()]);
        // only the first argument of help itself
        assert!(!sh.complete("echo help ke", 12).candidates.contains(&"keys ".to_string()));
        assert!(!sh.complete("help keys ke", 12).candidates.contains(&"keys ".to_string()));
    }

    #[test]
    fn escaping_for_completion() {
        assert_eq!(escape_for_shell("my file (1).txt"), "my\\ file\\ \\(1\\).txt");
    }
}
