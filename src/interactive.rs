//! Interactive features: syntax highlighting, tab completion and autosuggestions
//! (the [`Helper`] the line editor calls), plus the prompt.

use crate::editor::{Completion, ExternalEditor, Helper};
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
const UNDERLINE: &str = "\x1b[4m"; // an argument that is an existing file or folder
const TOOK: &str = "\x1b[33m"; // yellow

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

/// The operators of `where`.
const WHERE_OPS: &[&str] = &["==", "!=", "<", "<=", ">", ">=", "=~", "!~", "starts-with", "ends-with"];

impl Shell {
    /// Completions that depend on the command the word belongs to: the formats after
    /// `from` and `to`, the operations after `math`, the operators after `where
    /// <column>`, and column names after `where`, `sort-by`, `select`, `reject`, `get`,
    /// `count-by` and inside `{` in `each`. None means "complete normally".
    fn argument_candidates(&self, before: &[char], raw: &str, word: &str) -> Option<Vec<String>> {
        let text: String = before.iter().collect();
        let mut stages = pipeline_words(&text);
        let current = stages.pop()?;
        let (name, args) = current.split_first()?;
        if self.functions.contains_key(name) || self.aliases.contains_key(name) {
            return None;
        }
        let pick = |list: &[&str]| -> Vec<String> {
            list.iter().filter(|w| w.starts_with(word)).map(|w| format!("{w} ")).collect()
        };
        let first_arg = args.is_empty();
        match name.as_str() {
            "from" if first_arg => return Some(pick(&["json", "csv", "tsv", "lines"])),
            "to" if first_arg => return Some(pick(&["json", "csv", "tsv", "md", "text"])),
            "math" if first_arg => return Some(pick(&["sum", "avg", "min", "max"])),
            "detect" if first_arg => return Some(pick(&["columns"])),
            "where" if args.len() == 1 => return Some(pick(WHERE_OPS)),
            _ => {}
        }
        // `each echo {na`: the text up to and including the brace, and the name so far
        let placeholder = if name == "each" { open_placeholder(raw) } else { None };
        let column_spot = match name.as_str() {
            "where" | "get" | "count-by" => first_arg,
            "sort-by" => !word.starts_with('-') && args.iter().all(|a| a.starts_with('-')),
            "select" | "reject" => true,
            _ => false,
        };
        if !column_spot && placeholder.is_none() {
            return None;
        }
        // the stages before this one decide which columns arrive here
        if stages
            .iter()
            .any(|s| s.first().is_none_or(|w| self.functions.contains_key(w) || self.aliases.contains_key(w)))
        {
            return None;
        }
        let stages: Vec<Vec<String>> =
            stages.iter().map(|s| s.iter().map(|w| self.expand_tilde_simple(w)).collect()).collect();
        let cols = crate::data::columns_of(&stages)?;
        if let Some((head, prefix)) = placeholder {
            return Some(cols.iter().filter(|c| c.starts_with(prefix)).map(|c| format!("{head}{c}}}")).collect());
        }
        let listed = |c: &String| matches!(name.as_str(), "select" | "reject") && args.contains(c);
        Some(cols.iter().filter(|c| c.starts_with(word) && !listed(c)).map(|c| escape_for_shell(c) + " ").collect())
    }
}

/// Splits the text before the cursor into the words of each stage of the pipeline the
/// cursor is in (quotes and backslashes removed). The last stage is the one being
/// typed. Redirections and their targets are left out, except a lone `<` or `>` right
/// after `where <column>`, which is its operator.
fn pipeline_words(text: &str) -> Vec<Vec<String>> {
    // each token: (text, is it an operator like > or 2>)
    let mut stages: Vec<Vec<(String, bool)>> = vec![Vec::new()];
    let mut word = String::new();
    let mut in_word = false;
    let mut quote: Option<char> = None;
    let mut chars = text.chars().peekable();
    let end_word = |stages: &mut Vec<Vec<(String, bool)>>, word: &mut String, in_word: &mut bool| {
        if *in_word {
            stages.last_mut().unwrap().push((std::mem::take(word), false));
            *in_word = false;
        }
    };
    while let Some(ch) = chars.next() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some('"') if ch == '\\' => word.extend(chars.next()),
            Some(_) => word.push(ch),
            None => match ch {
                '\\' => {
                    word.extend(chars.next());
                    in_word = true;
                }
                '\'' | '"' => {
                    quote = Some(ch);
                    in_word = true;
                }
                '|' if chars.peek() != Some(&'|') => {
                    end_word(&mut stages, &mut word, &mut in_word);
                    stages.push(Vec::new());
                }
                // a new command: forget the pipeline so far
                '|' | ';' | '&' | '\n' | '(' | ')' => {
                    if ch == '|' || (ch == '&' && chars.peek() == Some(&'&')) {
                        chars.next();
                    }
                    word.clear();
                    in_word = false;
                    stages = vec![Vec::new()];
                }
                '<' | '>' => {
                    // `2>`: the number belongs to the redirection
                    if in_word && word.chars().all(|d| d.is_ascii_digit()) {
                        word.clear();
                        in_word = false;
                    }
                    end_word(&mut stages, &mut word, &mut in_word);
                    let mut op = String::from(ch);
                    while let Some(&n) = chars.peek().filter(|n| matches!(n, '<' | '>' | '&' | '=')) {
                        op.push(n);
                        chars.next();
                    }
                    stages.last_mut().unwrap().push((op, true));
                }
                c if c.is_whitespace() => end_word(&mut stages, &mut word, &mut in_word),
                c => {
                    word.push(c);
                    in_word = true;
                }
            },
        }
    }
    stages
        .into_iter()
        .map(|tokens| {
            let is_where = tokens.first().is_some_and(|t| t.0 == "where" && !t.1);
            let mut words = Vec::new();
            let mut skip_target = false;
            for (i, (t, op)) in tokens.into_iter().enumerate() {
                if op && is_where && i == 2 {
                    words.push(t);
                } else if op {
                    skip_target = true;
                } else if std::mem::take(&mut skip_target) {
                    continue;
                } else {
                    words.push(t);
                }
            }
            // `then ls`, `! ls`, `X=1 ls`: the command is ls
            let lead = words.iter().take_while(|w| is_keyword_before_command(w) || is_assignment(w)).count();
            words.split_off(lead)
        })
        .collect()
}

/// Keywords that can come before a command: `if ls | where …`, `then cd …`.
fn is_keyword_before_command(w: &str) -> bool {
    matches!(w, "if" | "then" | "elif" | "else" | "while" | "until" | "do" | "!" | "{")
}

/// `NAME=value` before a command.
fn is_assignment(w: &str) -> bool {
    w.split_once('=').is_some_and(|(name, _)| {
        name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// In `each`, an unfinished `{column` at the end of the word: the text up to and
/// including the `{`, and the column name typed so far. `${var` isn't one.
fn open_placeholder(raw: &str) -> Option<(&str, &str)> {
    let i = raw.rfind('{')?;
    let name = &raw[i + 1..];
    let ok = name.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.')) && !raw[..i].ends_with('$');
    ok.then(|| (&raw[..=i], name))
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
                // a comment runs to the end of its line
                let end = c[i..].iter().position(|&x| x == '\n').map_or(c.len(), |n| i + n);
                out.push_str(COMMENT);
                out.extend(&c[i..end]);
                out.push_str(RESET);
                i = end;
                continue;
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
                let base = if self.is_existing_path(&word) { Some(UNDERLINE) } else { None };
                out.push_str(&highlight_word(&word, base));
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
            } else if word.starts_with('-') {
                out.push_str(&highlight_word(&word, Some(OPTION)));
            } else {
                let base = if self.is_existing_path(&word) { Some(UNDERLINE) } else { None };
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
        for e in self.history.iter().rev().map(|e| &e.command) {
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
        } else if let Some(found) = self.argument_candidates(&c[..start], &raw, &word) {
            cands = found;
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
            // cd and pushd only take folders
            let before: String = c[..start].iter().collect();
            let only_dirs = !only_exec
                && pipeline_words(&before).last().and_then(|s| s.first()).is_some_and(|w| w == "cd" || w == "pushd");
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
                    .filter(|(_, d)| !only_dirs || *d)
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

    fn history(&self) -> Vec<&str> {
        self.history.iter().map(|e| e.command.as_str()).collect()
    }

    fn external_editor(&self) -> Result<ExternalEditor, String> {
        let words = match editor_words(self.peek_var("VISUAL"), self.peek_var("EDITOR")) {
            Some(w) => w,
            None => match ["nano", "vi"].into_iter().find(|n| self.find_command(n).is_some()) {
                Some(n) => vec![n.to_string()],
                None => {
                    return Err("no editor found: set one in your config, like: export EDITOR=nano".into());
                }
            },
        };
        let name = self.expand_tilde_simple(&words[0]);
        let Some(program) = self.find_command(&name) else {
            let var = if self.peek_var("VISUAL").is_some_and(|v| !v.trim().is_empty()) { "VISUAL" } else { "EDITOR" };
            return Err(format!("the editor '{name}' (from ${var}) wasn't found: set {var} to an editor you have"));
        };
        let env = self
            .env_for_child(&[])
            .into_iter()
            .filter_map(|kv| kv.split_once('=').map(|(k, v)| (k.to_string(), v.to_string())))
            .collect();
        Ok(ExternalEditor { program, args: words[1..].to_vec(), env })
    }
}

/// The editor command for Alt+E split into words: $VISUAL, else $EDITOR (empty ones
/// are skipped). The first word is the program, the rest are its options.
fn editor_words(visual: Option<&str>, editor: Option<&str>) -> Option<Vec<String>> {
    [visual, editor]
        .into_iter()
        .flatten()
        .map(|v| v.split_whitespace().map(str::to_string).collect::<Vec<_>>())
        .find(|w| !w.is_empty())
}

impl Shell {
    /// Is the argument an existing file or folder (to underline it)? `~/` and paths
    /// relative to the current folder count. Words with globs or `$` are skipped, and
    /// so are very long ones, so this costs at most one stat per word.
    fn is_existing_path(&self, word: &str) -> bool {
        if word.is_empty() || word.len() > 4096 || word.contains(['*', '?', '[', '$', '`']) {
            return false;
        }
        let plain = unescape_word(word);
        // `'~/x'` in quotes is a folder named ~, like the shell sees it
        let path = if word.starts_with('~') { self.expand_tilde_simple(&plain) } else { plain };
        !path.is_empty() && fs::metadata(path).is_ok()
    }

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
        let took = slow_note(self.peek_var("OXSH_DURATION"), self.peek_var("OXSH_SLOW"))
            .map(|t| format!(" {TOOK}{t}{RESET}"))
            .unwrap_or_default();
        let arrow_color = if self.last_status == 0 { "\x1b[32m" } else { "\x1b[31m" };
        let arrow = if crate::sys::euid() == 0 { "#" } else { "❯" };
        format!("\x1b[32m{user}@{host}\x1b[0m \x1b[36m{dir}\x1b[0m{branch}{status}{took} {arrow_color}{arrow}\x1b[0m ")
    }
}

/// `took 4s` for the prompt, when the last command (`OXSH_DURATION` seconds) took at
/// least `OXSH_SLOW` seconds (3 when unset or not a number; 0 turns this off).
fn slow_note(duration: Option<&str>, slow: Option<&str>) -> Option<String> {
    let secs: u64 = duration?.trim().parse().ok()?;
    let limit = slow.and_then(|s| s.trim().parse::<u64>().ok()).unwrap_or(3);
    (limit > 0 && secs >= limit).then(|| format!("took {}", format_duration(secs)))
}

/// A duration in words: `4s`, `2m 5s`, `1h 3m`.
fn format_duration(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    let parts = if h > 0 { [(h, "h"), (m, "m")] } else { [(m, "m"), (s, "s")] };
    let shown: Vec<String> = parts.iter().filter(|p| p.0 > 0).map(|(n, unit)| format!("{n}{unit}")).collect();
    if shown.is_empty() { "0s".into() } else { shown.join(" ") }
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

    /// The candidates for completing at the end of `line`.
    fn complete_end(sh: &Shell, line: &str) -> Vec<String> {
        sh.complete(line, line.chars().count()).candidates
    }

    #[test]
    fn splits_pipelines_into_words() {
        let w = |t: &str| pipeline_words(t);
        assert_eq!(w("ls -l | where 'a b' > "), [vec!["ls", "-l"], vec!["where", "a b", ">"]]);
        assert_eq!(w("cd x; ls 2>/dev/null | sort-by "), [vec!["ls"], vec!["sort-by"]]);
        assert_eq!(w("a || ls | get "), [vec!["ls"], vec!["get"]]);
        assert_eq!(w("ls | where size > 1kb > out | "), [vec!["ls"], vec!["where", "size", ">", "1kb"], vec![]]);
        assert_eq!(w("ls | each 'echo "), [vec!["ls"], vec!["each"]]);
        // keywords and assignments before the command are left out
        assert_eq!(w("if true; then ls -l | where "), [vec!["ls", "-l"], vec!["where"]]);
        assert_eq!(w("X=1 Y=2 cd "), [vec!["cd"]]);
        assert_eq!(w("! history | get "), [vec!["history"], vec!["get"]]);
        assert_eq!(w("ls | where a=b "), [vec!["ls"], vec!["where", "a=b"]]);
    }

    #[test]
    fn completes_columns_of_known_data() {
        let sh = Shell::new("oxsh".into(), vec![]);
        assert_eq!(complete_end(&sh, "ls | where s"), ["size "]);
        assert_eq!(complete_end(&sh, "ls | where "), ["name ", "type ", "size ", "modified "]);
        assert!(complete_end(&sh, "ls -la | sort-by ").contains(&"user ".to_string()));
        assert!(!complete_end(&sh, "ls | sort-by ").contains(&"user ".to_string()));
        assert_eq!(complete_end(&sh, "ps | sort-by -r m"), ["mem "]);
        assert_eq!(complete_end(&sh, "du | get "), ["name ", "size "]);
        assert_eq!(complete_end(&sh, "history | where c"), ["command "]);
        assert!(complete_end(&sh, "sys | get ").contains(&"kernel ".to_string()));
        // select and reject change the columns that come after them
        assert_eq!(complete_end(&sh, "ls | select name size | sort-by "), ["name ", "size "]);
        assert_eq!(complete_end(&sh, "ls | reject type modified | first 2 | get "), ["name ", "size "]);
        assert_eq!(complete_end(&sh, "ps | count-by user | sort-by "), ["user ", "count "]);
        // columns already listed aren't offered again
        assert_eq!(complete_end(&sh, "ls | select name "), ["type ", "size ", "modified "]);
        // each: inside {
        assert_eq!(complete_end(&sh, "ls | each echo {n"), ["{name}"]);
        assert_eq!(complete_end(&sh, "ls | each 'mv {name} old/{s"), ["old/{size}"]);
        // unknown data: normal completion (files here), not columns
        let files = complete_end(&sh, "cat x | where ");
        assert!(!files.contains(&"size ".to_string()));
        assert!(!complete_end(&sh, "ls | get name | where ").contains(&"size ".to_string()));
        assert!(!complete_end(&sh, "^ls | where ").contains(&"size ".to_string()));
    }

    #[test]
    fn completes_columns_of_files() {
        let d = std::env::temp_dir().join(format!("oxsh-complete-test-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("people.csv"), "name,age,\"home town\"\nann,31,Oslo\n").unwrap();
        std::fs::write(d.join("t.tsv"), "a\tb\n1\t2\n").unwrap();
        std::fs::write(d.join("cfg.json"), r#"{"scripts": {}, "version": "1"}"#).unwrap();
        let sh = Shell::new("oxsh".into(), vec![]);
        let at = |f: &str, rest: &str| complete_end(&sh, &format!("open {} | {rest}", d.join(f).display()));
        assert_eq!(at("people.csv", "where "), ["name ", "age ", "home\\ town "]);
        assert_eq!(at("t.tsv", "select "), ["a ", "b "]);
        assert_eq!(at("cfg.json", "get "), ["scripts ", "version "]);
        assert!(!at("people.csv --raw", "get ").contains(&"age ".to_string()));
        // names with spaces and quotes, typed quoted or escaped
        std::fs::write(d.join("it's my.csv"), "x,y\n").unwrap();
        let dir = d.display();
        assert_eq!(complete_end(&sh, &format!("open \"{dir}/it's my.csv\" | get ")), ["x ", "y "]);
        assert_eq!(complete_end(&sh, &format!("open {dir}/it\\'s\\ my.csv | get ")), ["x ", "y "]);
        // a folder, or a named pipe (reading it would wait forever): no columns
        std::fs::create_dir_all(d.join("folder.csv")).unwrap();
        assert!(!at("folder.csv", "get ").contains(&"x ".to_string()));
        if std::process::Command::new("mkfifo").arg(d.join("pipe.csv")).status().is_ok_and(|s| s.success()) {
            assert!(!at("pipe.csv", "get ").contains(&"x ".to_string()));
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn completes_sub_words_and_operators() {
        let sh = Shell::new("oxsh".into(), vec![]);
        assert_eq!(complete_end(&sh, "cat x | from j"), ["json "]);
        assert_eq!(complete_end(&sh, "ls | to "), ["json ", "csv ", "tsv ", "md ", "text "]);
        assert_eq!(complete_end(&sh, "ls | get size | math a"), ["avg "]);
        assert_eq!(
            complete_end(&sh, "ls | where size "),
            WHERE_OPS.iter().map(|o| format!("{o} ")).collect::<Vec<_>>()
        );
        assert_eq!(complete_end(&sh, "ls | where name ="), ["== ", "=~ "]);
        assert_eq!(complete_end(&sh, "cat x | where it s"), ["starts-with "]);
    }

    #[test]
    fn cd_completes_folders_only() {
        let d = std::env::temp_dir().join(format!("oxsh-cd-complete-{}", std::process::id()));
        std::fs::create_dir_all(d.join("dir-a")).unwrap();
        std::fs::write(d.join("dir-file"), "").unwrap();
        let sh = Shell::new("oxsh".into(), vec![]);
        let base = format!("{}/dir-", d.display());
        assert_eq!(complete_end(&sh, &format!("cd {base}")), [format!("{base}a/")]);
        assert_eq!(complete_end(&sh, &format!("ls {base}")).len(), 2);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn slow_commands_show_in_the_prompt() {
        assert_eq!(slow_note(Some("4"), None).as_deref(), Some("took 4s"));
        assert_eq!(slow_note(Some("2"), None), None);
        assert_eq!(slow_note(Some("3"), Some("")).as_deref(), Some("took 3s"));
        assert_eq!(slow_note(Some("125"), Some("10")).as_deref(), Some("took 2m 5s"));
        assert_eq!(slow_note(Some("5"), Some("10")), None);
        assert_eq!(slow_note(Some("500"), Some("0")), None);
        assert_eq!(slow_note(None, None), None);
        assert_eq!(format_duration(120), "2m");
        assert_eq!(format_duration(3725), "1h 2m");
        assert_eq!(format_duration(0), "0s");
        // the default prompt has it before the arrow
        let mut sh = Shell::new("oxsh".into(), vec![]);
        sh.set_var("OXSH_DURATION", "4");
        assert!(sh.prompt().contains(&format!("{TOOK}took 4s{RESET} ")));
        sh.set_var("OXSH_DURATION", "1");
        assert!(!sh.prompt().contains("took"));
    }

    #[test]
    fn picks_an_editor() {
        let w = |v: Option<&str>, e: Option<&str>| editor_words(v, e);
        assert_eq!(w(Some("code -w"), Some("vim")), Some(vec!["code".into(), "-w".into()]));
        assert_eq!(w(Some(" "), Some("vim")), Some(vec!["vim".into()]));
        assert_eq!(w(None, None), None);
        let mut sh = Shell::new("oxsh".into(), vec![]);
        sh.set_var("VISUAL", "");
        sh.set_var("EDITOR", "/nonexistent/editor-zz -x");
        let err = sh.external_editor().err().unwrap();
        assert!(err.contains("'/nonexistent/editor-zz' (from $EDITOR) wasn't found"), "{err}");
        sh.set_var("EDITOR", "sh -e");
        let ed = sh.external_editor().ok().unwrap();
        assert!(ed.program.ends_with("/sh"));
        assert_eq!(ed.args, ["-e"]);
    }

    #[test]
    fn existing_paths_are_underlined() {
        let d = std::env::temp_dir().join(format!("oxsh-underline-{}", std::process::id()));
        std::fs::create_dir_all(d.join("sub dir")).unwrap();
        std::fs::write(d.join("file.txt"), "").unwrap();
        let mut sh = Shell::new("oxsh".into(), vec![]);
        sh.set_var("HOME", &d.to_string_lossy());
        let under = |line: &str| sh.highlight(line).contains(UNDERLINE);
        let dir = d.display();
        assert!(under(&format!("cat {dir}/file.txt")));
        assert!(under("cat ~/file.txt"));
        assert!(under("ls ~/sub\\ dir"));
        assert!(!under("ls '~/sub dir'"));
        assert!(under(&format!("ls \"{dir}/sub dir\"")));
        assert!(under(&format!("echo hi > {dir}/file.txt")));
        // not: missing files, a prefix still being typed, globs, variables, options
        assert!(!under(&format!("cat {dir}/nope.txt")));
        assert!(!under(&format!("cat {dir}/fil")));
        assert!(!under(&format!("cat {dir}/*.txt")));
        assert!(!under("cat $HOME/file.txt"));
        assert!(!under("ls -l"));
        // the command itself isn't underlined
        assert!(!under(&format!("{dir}/file.txt")));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn comments_end_at_the_end_of_their_line() {
        let sh = Shell::new("oxsh".into(), vec![]);
        let h = sh.highlight("# note\necho hi");
        assert!(h.ends_with(&format!("{CMD_OK}echo{RESET} hi{RESET}")), "{h:?}");
    }

    #[test]
    fn escaping_for_completion() {
        assert_eq!(escape_for_shell("my file (1).txt"), "my\\ file\\ \\(1\\).txt");
    }
}
