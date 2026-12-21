//! The shell's state: variables, functions, aliases, jobs, and lookups shared by the
//! executor, the line editor's helpers and the builtins.

use crate::ast::Command;
use crate::jobs::Job;
use crate::sys::{self, Pid, Termios};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct Var {
    pub value: String,
    pub exported: bool,
}

/// Non-local control flow requested by `break`, `continue`, `return` and `exit`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Flow {
    None,
    Break(u32),
    Continue(u32),
    Return,
    Exit(i32),
}

/// Names of every executable on PATH, for completion, highlighting and
/// "did you mean" hints. Rebuilt when PATH changes or after a few seconds.
#[derive(Default)]
pub struct CommandCache {
    path: String,
    built: Option<Instant>,
    pub names: BTreeSet<String>,
}

pub struct Shell {
    pub vars: HashMap<String, Var>,
    pub functions: HashMap<String, Rc<Command>>,
    pub aliases: BTreeMap<String, String>,
    /// `$1`, `$2`, ...
    pub params: Vec<String>,
    /// `$0`
    pub arg0: String,
    pub last_status: i32,
    pub last_bg: Option<Pid>,
    /// Status of the most recent command substitution (for `x=$(cmd)`).
    pub cmdsub_status: Option<i32>,
    /// In a pipeline child: whether this stage's command was chosen to run as a data
    /// command (decided by the parent, which knows the whole pipeline).
    pub data_stage: Option<bool>,
    /// In a pipeline child: the next stage is a data command, so send it data, not text.
    pub data_out: bool,
    /// In a pipeline child: stdin comes from the previous stage.
    pub pipe_input: bool,

    /// Reading commands from a terminal (prompt, line editor, job notifications).
    pub interactive: bool,
    /// Each pipeline gets its own process group and the terminal is handed to it.
    pub job_control: bool,
    pub jobs: Vec<Job>,
    pub shell_pgid: Pid,
    pub shell_termios: Option<Termios>,

    pub history: Vec<crate::history::Entry>,
    pub flow: Flow,
    pub loop_depth: u32,
    pub func_depth: u32,
    /// One frame per running function: variables shadowed by `local`, with their old values.
    pub locals: Vec<Vec<(String, Option<Var>)>>,
    pub commands: RefCell<CommandCache>,
    /// Aliases currently being expanded (stops `alias ls='ls -F'` from looping).
    pub alias_stack: Vec<String>,
    pub warned_stopped_jobs: bool,
    rng: u64,
}

pub const BUILTINS: &[(&str, &str)] = &[
    (".", "run a file in the current shell (same as source)"),
    (":", "do nothing, successfully"),
    ("alias", "define or list aliases: alias ll='ls -l'"),
    ("bg", "resume a stopped job in the background"),
    ("break", "leave the enclosing loop"),
    ("cd", "change directory (cd - goes back)"),
    ("command", "run an external command, skipping functions and aliases"),
    ("continue", "skip to the next loop iteration"),
    ("echo", "print arguments (-n: no newline, -e: escapes)"),
    ("eval", "run arguments as shell code"),
    ("exec", "replace the shell with a command, or apply redirections"),
    ("exit", "leave the shell"),
    ("export", "export variables to child processes"),
    ("false", "fail"),
    ("fg", "bring a job to the foreground"),
    ("help", "show help: help, help <command>, help keys, help tables"),
    ("history", "the commands you ran, as a table (-c clears it)"),
    ("jobs", "list jobs"),
    ("kill", "send a signal to a process or %job"),
    ("local", "make function-local variables"),
    ("pwd", "print the working directory"),
    ("read", "read a line into variables"),
    ("return", "return from a function"),
    ("set", "list variables, or set positional parameters with set -- a b"),
    ("shift", "drop positional parameters"),
    ("source", "run a file in the current shell"),
    ("true", "succeed"),
    ("type", "show what a name refers to"),
    ("unalias", "remove aliases"),
    ("unset", "remove variables (-f: functions)"),
    ("wait", "wait for background jobs"),
];

pub fn is_builtin(name: &str) -> bool {
    BUILTINS.iter().any(|b| b.0 == name)
}

impl Shell {
    pub fn new(arg0: String, params: Vec<String>) -> Shell {
        let mut vars = HashMap::new();
        for (k, v) in std::env::vars_os() {
            if let (Ok(k), Ok(v)) = (k.into_string(), v.into_string()) {
                vars.insert(k, Var { value: v, exported: true });
            }
        }
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(1)
            ^ ((sys::getpid() as u64) << 32);
        let mut sh = Shell {
            vars,
            functions: HashMap::new(),
            aliases: BTreeMap::new(),
            params,
            arg0,
            last_status: 0,
            last_bg: None,
            cmdsub_status: None,
            data_stage: None,
            data_out: false,
            pipe_input: false,
            interactive: false,
            job_control: false,
            jobs: Vec::new(),
            shell_pgid: sys::getpgrp(),
            shell_termios: None,
            history: Vec::new(),
            flow: Flow::None,
            loop_depth: 0,
            func_depth: 0,
            locals: Vec::new(),
            commands: RefCell::new(CommandCache::default()),
            alias_stack: Vec::new(),
            warned_stopped_jobs: false,
            rng: seed | 1,
        };
        if let Ok(cwd) = std::env::current_dir() {
            sh.set_exported("PWD", &cwd.to_string_lossy());
        }
        let level = sh.get_var("SHLVL").and_then(|v| v.parse::<i32>().ok()).unwrap_or(0) + 1;
        sh.set_exported("SHLVL", &level.to_string());
        sh.set_var("OXSH_VERSION", env!("CARGO_PKG_VERSION"));
        if sh.get_var("PATH").is_none() {
            sh.set_exported("PATH", "/usr/local/bin:/usr/bin:/bin");
        }
        sh
    }

    // ------------------------------------------------------------ variables

    /// Looks up a variable, including the special parameters `$?`, `$$`, `$1`...
    pub fn get_var(&mut self, name: &str) -> Option<String> {
        match name {
            "?" => Some(self.last_status.to_string()),
            "$" => Some(sys::getpid().to_string()),
            "#" => Some(self.params.len().to_string()),
            "@" | "*" => Some(self.params.join(" ")),
            "!" => self.last_bg.map(|p| p.to_string()),
            "0" => Some(self.arg0.clone()),
            "RANDOM" if !self.vars.contains_key("RANDOM") => {
                // xorshift64
                self.rng ^= self.rng << 13;
                self.rng ^= self.rng >> 7;
                self.rng ^= self.rng << 17;
                Some((self.rng % 32768).to_string())
            }
            _ if name.chars().all(|c| c.is_ascii_digit()) => {
                let n: usize = name.parse().ok()?;
                self.params.get(n.checked_sub(1)?).cloned()
            }
            _ => self.vars.get(name).map(|v| v.value.clone()),
        }
    }

    /// Reads a plain variable without side effects (for highlighting and completion).
    pub fn peek_var(&self, name: &str) -> Option<&str> {
        self.vars.get(name).map(|v| v.value.as_str())
    }

    /// Sets a variable, keeping its exported flag.
    pub fn set_var(&mut self, name: &str, value: &str) {
        match self.vars.get_mut(name) {
            Some(v) => v.value = value.to_string(),
            None => {
                self.vars.insert(name.to_string(), Var { value: value.to_string(), exported: false });
            }
        }
    }

    pub fn set_exported(&mut self, name: &str, value: &str) {
        self.vars.insert(name.to_string(), Var { value: value.to_string(), exported: true });
    }

    pub fn unset_var(&mut self, name: &str) {
        self.vars.remove(name);
    }

    /// `local NAME`: remember the old value so it comes back when the function returns.
    pub fn make_local(&mut self, name: &str) {
        let old = self.vars.get(name).cloned();
        if let Some(frame) = self.locals.last_mut()
            && !frame.iter().any(|(n, _)| n == name)
        {
            frame.push((name.to_string(), old));
        }
    }

    /// The environment for a child process: exported variables plus `extra` (from
    /// `NAME=value cmd`).
    pub fn env_for_child(&self, extra: &[(String, String)]) -> Vec<String> {
        let mut env: BTreeMap<&str, &str> =
            self.vars.iter().filter(|(_, v)| v.exported).map(|(k, v)| (k.as_str(), v.value.as_str())).collect();
        for (k, v) in extra {
            env.insert(k, v);
        }
        env.into_iter().map(|(k, v)| format!("{k}={v}")).collect()
    }

    pub fn home(&self) -> String {
        self.peek_var("HOME").map(str::to_string).unwrap_or_else(|| "/".into())
    }

    // ------------------------------------------------------------ commands

    /// Finds an executable: a path containing '/', or a name searched on PATH.
    pub fn find_command(&self, name: &str) -> Option<String> {
        if name.is_empty() {
            return None;
        }
        if name.contains('/') {
            return std::path::Path::new(name).is_file().then(|| name.to_string());
        }
        let path = self.peek_var("PATH").unwrap_or("");
        for dir in path.split(':') {
            let dir = if dir.is_empty() { "." } else { dir };
            let full = format!("{dir}/{name}");
            if std::path::Path::new(&full).is_file() && sys::is_executable(&full) {
                return Some(full);
            }
        }
        None
    }

    /// What `name` would run as: used by highlighting and `type`.
    pub fn command_kind(&self, name: &str) -> Option<&'static str> {
        if self.aliases.contains_key(name) {
            Some("alias")
        } else if crate::parser::KEYWORDS.contains(&name) {
            Some("keyword")
        } else if self.functions.contains_key(name) {
            Some("function")
        } else if is_builtin(name) {
            Some("builtin")
        } else if crate::data::is_data_command(name) {
            Some("data")
        } else if let Some(real) = name.strip_prefix('^') {
            self.find_command(real).map(|_| "file")
        } else if self.find_command(name).is_some() {
            Some("file")
        } else {
            None
        }
    }

    /// Every command name on PATH (cached).
    pub fn path_commands(&self) -> std::cell::Ref<'_, CommandCache> {
        {
            let path = self.peek_var("PATH").unwrap_or("").to_string();
            let mut c = self.commands.borrow_mut();
            let stale = c.built.is_none_or(|t| t.elapsed() > Duration::from_secs(5)) || c.path != path;
            if stale {
                let mut names = BTreeSet::new();
                for dir in path.split(':').filter(|d| !d.is_empty()) {
                    if let Ok(rd) = std::fs::read_dir(dir) {
                        for e in rd.flatten() {
                            let n = e.file_name().to_string_lossy().into_owned();
                            if e.metadata().map(|m| m.is_file() || m.is_symlink()).unwrap_or(false) {
                                names.insert(n);
                            }
                        }
                    }
                }
                c.names = names;
                c.path = path;
                c.built = Some(Instant::now());
            }
        }
        self.commands.borrow()
    }

    /// A close match for an unknown command name, for "did you mean" hints.
    pub fn suggest_command(&self, name: &str) -> Option<String> {
        if name.contains('/') {
            return None;
        }
        let cache = self.path_commands();
        let candidates = cache
            .names
            .iter()
            .map(String::as_str)
            .chain(BUILTINS.iter().map(|b| b.0))
            .chain(crate::data::DATA_COMMANDS.iter().map(|b| b.0))
            .chain(self.functions.keys().map(String::as_str));
        closest(name, candidates).map(str::to_string)
    }

    /// The interactive config file: `$XDG_CONFIG_HOME/oxsh/config.oxsh`, or
    /// `~/.config/oxsh/config.oxsh`.
    pub fn config_path(&self) -> std::path::PathBuf {
        match self.peek_var("XDG_CONFIG_HOME") {
            Some(d) if !d.is_empty() => std::path::PathBuf::from(d),
            _ => std::path::PathBuf::from(self.home()).join(".config"),
        }
        .join("oxsh/config.oxsh")
    }
}

/// The candidate closest to a misspelled `word`, if it's close enough to be what was
/// meant (for "did you mean" hints): `sise` → `size`, `jsno` → `json`.
pub fn closest<'a>(word: &str, candidates: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    // count characters, not bytes, so `ößé` is a 3-letter word
    let len = word.chars().count();
    if len < 2 {
        return None;
    }
    let lower = word.to_lowercase();
    let mut best: Option<(usize, &str)> = None;
    for cand in candidates {
        if cand == word || cand.chars().count().abs_diff(len) > 2 {
            continue;
        }
        let d = edit_distance(&lower, &cand.to_lowercase());
        // one typo in a short word, two in a longer one
        if d <= (len / 3).clamp(1, 2) && best.is_none_or(|(bd, _)| d < bd) {
            best = Some((d, cand));
        }
    }
    best.map(|(_, c)| c)
}

/// Levenshtein distance (with transpositions counting as one edit).
pub fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = (a[i - 1] != b[j - 1]) as usize;
            d[i][j] = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[a.len()][b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distances() {
        assert_eq!(edit_distance("gti", "git"), 1);
        assert_eq!(edit_distance("ls", "ls"), 0);
        assert_eq!(edit_distance("kitten", "sitting"), 3);
    }

    #[test]
    fn closest_matches() {
        let cols = ["name", "type", "size", "modified"];
        assert_eq!(closest("sise", cols), Some("size"));
        assert_eq!(closest("Size", cols), Some("size"));
        assert_eq!(closest("modifed", cols), Some("modified"));
        assert_eq!(closest("nope", cols), None);
        assert_eq!(closest("x", cols), None);
        assert_eq!(closest("jsno", ["json", "csv"]), Some("json"));
        assert_eq!(closest("summ", ["sum", "avg"]), Some("sum"));
        // short words with multi-byte letters allow one typo, not two
        assert_eq!(closest("äöü", ["aöu"]), None);
    }

    #[test]
    fn special_parameters() {
        let mut sh = Shell::new("oxsh".into(), vec!["a".into(), "b".into()]);
        sh.last_status = 3;
        assert_eq!(sh.get_var("?").as_deref(), Some("3"));
        assert_eq!(sh.get_var("#").as_deref(), Some("2"));
        assert_eq!(sh.get_var("1").as_deref(), Some("a"));
        assert_eq!(sh.get_var("3"), None);
        assert_eq!(sh.get_var("@").as_deref(), Some("a b"));
        let r: i32 = sh.get_var("RANDOM").unwrap().parse().unwrap();
        assert!((0..32768).contains(&r));
    }

    #[test]
    fn child_environment() {
        let mut sh = Shell::new("oxsh".into(), vec![]);
        sh.set_var("LOCAL_ONLY", "x");
        sh.set_exported("EXPORTED_ONE", "y");
        let env = sh.env_for_child(&[("EXTRA".into(), "z".into())]);
        assert!(env.contains(&"EXPORTED_ONE=y".to_string()));
        assert!(env.contains(&"EXTRA=z".to_string()));
        assert!(!env.iter().any(|e| e.starts_with("LOCAL_ONLY=")));
    }
}
