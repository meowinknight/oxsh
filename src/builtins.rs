//! Builtin commands: everything that has to run inside the shell process (`cd`,
//! `export`, `fg`...) plus a few that are faster or friendlier as builtins (`echo`, `type`).
//!
//! Builtins write through `std::io::stdout()` / `stderr()` directly, so output
//! redirections (which `dup2` over fds 1 and 2) apply to them.

use crate::jobs::ProcState;
use crate::shell::{Flow, Shell};
use crate::sys;
use std::io::Write;

pub fn run(sh: &mut Shell, argv: &[String]) -> i32 {
    let args = &argv[1..];
    match argv[0].as_str() {
        ":" | "true" => 0,
        "false" => 1,
        "cd" => cd(sh, args),
        "pwd" => pwd(sh),
        "echo" => echo(args),
        "exit" => exit(sh, args),
        "export" => export(sh, args),
        "unset" => unset(sh, args),
        "set" => set(sh, args),
        "local" => local(sh, args),
        "source" | "." => source(sh, args),
        "eval" => sh.run_source(&args.join(" "), "eval"),
        "alias" => alias(sh, args),
        "unalias" => unalias(sh, args),
        "jobs" => jobs(sh),
        "fg" => fg_bg(sh, args, true),
        "bg" => fg_bg(sh, args, false),
        "wait" => wait(sh, args),
        "kill" => kill(sh, args),
        "history" => history(sh, args),
        "type" => type_(sh, args),
        "command" => command(sh, args),
        "return" => flow(sh, args, "return"),
        "break" => flow(sh, args, "break"),
        "continue" => flow(sh, args, "continue"),
        "shift" => shift(sh, args),
        "read" => read(sh, args),
        "help" => crate::help::help(sh, args),
        other => {
            err(&format!("{other}: not a builtin"));
            1
        }
    }
}

fn out(s: &str) {
    let _ = std::io::stdout().write_all(s.as_bytes());
}

fn err(s: &str) {
    let _ = writeln!(std::io::stderr(), "oxsh: {s}");
}

/// Quotes a value so it can be pasted back into the shell.
pub fn shell_quote(s: &str) -> String {
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_./:=@%+,".contains(c)) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

fn cd(sh: &mut Shell, args: &[String]) -> i32 {
    let target = match args.first().map(String::as_str) {
        None => sh.home(),
        Some("-") => match sh.peek_var("OLDPWD") {
            Some(o) => {
                out(&format!("{o}\n"));
                o.to_string()
            }
            None => {
                err("cd: no previous directory");
                return 1;
            }
        },
        Some(d) => d.to_string(),
    };
    if let Err(e) = std::env::set_current_dir(&target) {
        let why = match e.kind() {
            std::io::ErrorKind::NotFound => "no such directory",
            std::io::ErrorKind::PermissionDenied => "permission denied",
            _ if std::path::Path::new(&target).exists() => "not a directory",
            _ => "cannot change directory",
        };
        err(&format!("cd: {why}: {target}"));
        return 1;
    }
    let old = sh.peek_var("PWD").unwrap_or("").to_string();
    sh.set_exported("OLDPWD", &old);
    let new = std::env::current_dir().map(|p| p.to_string_lossy().into_owned()).unwrap_or(target);
    sh.set_exported("PWD", &new);
    0
}

fn pwd(sh: &mut Shell) -> i32 {
    let p = match std::env::current_dir() {
        Ok(p) => p.to_string_lossy().into_owned(),
        Err(_) => sh.peek_var("PWD").unwrap_or("").to_string(),
    };
    out(&format!("{p}\n"));
    0
}

fn echo(args: &[String]) -> i32 {
    let mut newline = true;
    let mut escapes = false;
    let mut i = 0;
    while let Some(a) = args.get(i) {
        if a.len() < 2 || !a.starts_with('-') || !a[1..].chars().all(|c| matches!(c, 'n' | 'e' | 'E')) {
            break;
        }
        for c in a[1..].chars() {
            match c {
                'n' => newline = false,
                'e' => escapes = true,
                _ => escapes = false,
            }
        }
        i += 1;
    }
    let mut s = args[i..].join(" ");
    if escapes {
        let (t, stop) = unescape(&s);
        s = t;
        if stop {
            newline = false;
        }
    }
    if newline {
        s.push('\n');
    }
    out(&s);
    0
}

/// `echo -e` escapes. Returns the text and whether `\c` (stop output) was seen.
fn unescape(s: &str) -> (String, bool) {
    let mut out = String::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('a') => out.push('\x07'),
            Some('b') => out.push('\x08'),
            Some('e') => out.push('\x1b'),
            Some('\\') => out.push('\\'),
            Some('c') => return (out, true),
            Some('0') => {
                let mut n = 0u32;
                for _ in 0..3 {
                    match it.peek().and_then(|c| c.to_digit(8)) {
                        Some(d) => {
                            n = n * 8 + d;
                            it.next();
                        }
                        None => break,
                    }
                }
                out.push(char::from_u32(n).unwrap_or('?'));
            }
            Some(o) => {
                out.push('\\');
                out.push(o);
            }
            None => out.push('\\'),
        }
    }
    (out, false)
}

fn exit(sh: &mut Shell, args: &[String]) -> i32 {
    let code = match args.first() {
        None => sh.last_status,
        Some(a) => match a.parse::<i32>() {
            Ok(n) => n & 0xff,
            Err(_) => {
                err(&format!("exit: not a number: {a}"));
                2
            }
        },
    };
    sh.flow = Flow::Exit(code);
    code
}

fn valid_name(n: &str) -> bool {
    let mut c = n.chars();
    matches!(c.next(), Some(f) if f == '_' || f.is_ascii_alphabetic())
        && c.all(|x| x == '_' || x.is_ascii_alphanumeric())
}

fn export(sh: &mut Shell, args: &[String]) -> i32 {
    if args.is_empty() || args == ["-p"] {
        let mut names: Vec<(&String, &String)> =
            sh.vars.iter().filter(|(_, v)| v.exported).map(|(k, v)| (k, &v.value)).collect();
        names.sort();
        for (k, v) in names {
            out(&format!("export {k}={}\n", shell_quote(v)));
        }
        return 0;
    }
    let mut status = 0;
    for a in args {
        let (name, value) = match a.split_once('=') {
            Some((n, v)) => (n, Some(v)),
            None => (a.as_str(), None),
        };
        if !valid_name(name) {
            err(&format!("export: not a valid name: {name}"));
            status = 1;
            continue;
        }
        let value = value.map(str::to_string).or_else(|| sh.peek_var(name).map(str::to_string)).unwrap_or_default();
        sh.set_exported(name, &value);
    }
    status
}

fn unset(sh: &mut Shell, args: &[String]) -> i32 {
    let (functions, names) = match args.first().map(String::as_str) {
        Some("-f") => (true, &args[1..]),
        Some("-v") => (false, &args[1..]),
        _ => (false, args),
    };
    for n in names {
        if functions {
            sh.functions.remove(n);
        } else {
            sh.unset_var(n);
        }
    }
    0
}

fn set(sh: &mut Shell, args: &[String]) -> i32 {
    if args.is_empty() {
        let mut names: Vec<(&String, &String)> = sh.vars.iter().map(|(k, v)| (k, &v.value)).collect();
        names.sort();
        for (k, v) in names {
            out(&format!("{k}={}\n", shell_quote(v)));
        }
        return 0;
    }
    if args[0] == "--" {
        sh.params = args[1..].to_vec();
        return 0;
    }
    err("set: only 'set' and 'set -- args...' are supported");
    2
}

fn local(sh: &mut Shell, args: &[String]) -> i32 {
    if sh.locals.is_empty() {
        err("local: can only be used in a function");
        return 1;
    }
    for a in args {
        let (name, value) = match a.split_once('=') {
            Some((n, v)) => (n, v.to_string()),
            None => (a.as_str(), String::new()),
        };
        if !valid_name(name) {
            err(&format!("local: not a valid name: {name}"));
            return 1;
        }
        sh.make_local(name);
        sh.set_var(name, &value);
    }
    0
}

fn source(sh: &mut Shell, args: &[String]) -> i32 {
    let Some(path) = args.first() else {
        err("source: missing file name");
        return 2;
    };
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => {
            err(&format!("source: {path}: {e}"));
            return 1;
        }
    };
    let saved = if args.len() > 1 { Some(std::mem::replace(&mut sh.params, args[1..].to_vec())) } else { None };
    let status = sh.run_source(&text, path);
    if let Some(p) = saved {
        sh.params = p;
    }
    status
}

fn alias(sh: &mut Shell, args: &[String]) -> i32 {
    if args.is_empty() {
        for (k, v) in &sh.aliases {
            out(&format!("alias {k}={}\n", shell_quote(v)));
        }
        return 0;
    }
    let mut status = 0;
    for a in args {
        match a.split_once('=') {
            Some((name, value)) => {
                sh.aliases.insert(name.to_string(), value.to_string());
            }
            None => match sh.aliases.get(a) {
                Some(v) => out(&format!("alias {a}={}\n", shell_quote(v))),
                None => {
                    err(&format!("alias: no such alias: {a}"));
                    status = 1;
                }
            },
        }
    }
    status
}

fn unalias(sh: &mut Shell, args: &[String]) -> i32 {
    if args.first().map(String::as_str) == Some("-a") {
        sh.aliases.clear();
        return 0;
    }
    let mut status = 0;
    for a in args {
        if sh.aliases.remove(a).is_none() {
            err(&format!("unalias: no such alias: {a}"));
            status = 1;
        }
    }
    status
}

fn jobs(sh: &mut Shell) -> i32 {
    sh.reap_jobs();
    let n = sh.jobs.len();
    for (k, j) in sh.jobs.iter().enumerate() {
        let mark = if k + 1 == n {
            '+'
        } else if k + 2 == n {
            '-'
        } else {
            ' '
        };
        out(&format!("[{}]{mark}  {:<8} {}\n", j.id, j.state_name(), j.text));
    }
    0
}

fn fg_bg(sh: &mut Shell, args: &[String], fg: bool) -> i32 {
    let name = if fg { "fg" } else { "bg" };
    if !sh.job_control {
        err(&format!("{name}: no job control in this shell"));
        return 1;
    }
    sh.reap_jobs();
    match sh.find_job(args.first().map(String::as_str)) {
        Ok(idx) => {
            if fg {
                sh.foreground_job(idx)
            } else {
                sh.background_job(idx)
            }
        }
        Err(e) => {
            err(&format!("{name}: {e}"));
            1
        }
    }
}

fn wait(sh: &mut Shell, args: &[String]) -> i32 {
    let mut status = 0;
    if args.is_empty() {
        while let Some(job) = sh.jobs.iter().find(|j| !j.is_stopped()).cloned() {
            status = sh.wait_background(job);
        }
        return status;
    }
    for a in args {
        let idx = if a.starts_with('%') {
            sh.find_job(Some(a))
        } else {
            a.parse::<i32>()
                .ok()
                .and_then(|pid| sh.jobs.iter().position(|j| j.procs.iter().any(|p| p.0 == pid)))
                .ok_or(format!("no such job or process: {a}"))
        };
        match idx {
            Ok(i) => {
                let job = sh.jobs[i].clone();
                status = sh.wait_background(job);
            }
            Err(e) => {
                err(&format!("wait: {e}"));
                status = 127;
            }
        }
    }
    status
}

impl Shell {
    /// Waits for a background job without giving it the terminal.
    fn wait_background(&mut self, job: crate::jobs::Job) -> i32 {
        let jc = self.job_control;
        self.job_control = false;
        let status = self.wait_foreground(job);
        self.job_control = jc;
        status
    }
}

fn kill(sh: &mut Shell, args: &[String]) -> i32 {
    let mut sig = sys::SIGTERM;
    let mut rest = args;
    if let Some(first) = args.first() {
        if first == "-l" {
            for (n, name, desc) in sys::SIGNALS {
                out(&format!("{n:>2} {name:<6} {desc}\n"));
            }
            return 0;
        }
        if first == "-s" {
            let Some(s) = args.get(1).and_then(|s| sys::parse_signal(s)) else {
                err("kill: bad signal");
                return 2;
            };
            sig = s;
            rest = &args[2..];
        } else if let Some(s) = first.strip_prefix('-') {
            let Some(n) = sys::parse_signal(s) else {
                err(&format!("kill: unknown signal: {s}"));
                return 2;
            };
            sig = n;
            rest = &args[1..];
        }
    }
    if rest.is_empty() {
        err("usage: kill [-SIGNAL] pid|%job ...");
        return 2;
    }
    let mut status = 0;
    for t in rest {
        // a job: signal its process group, or (without job control, where jobs share the
        // shell's group) each of its processes
        let targets: Vec<i32> = if t.starts_with('%') {
            match sh.find_job(Some(t)) {
                Ok(i) if sh.job_control => vec![-sh.jobs[i].pgid],
                Ok(i) => sh.jobs[i].procs.iter().filter(|p| !matches!(p.1, ProcState::Done(_))).map(|p| p.0).collect(),
                Err(e) => {
                    err(&format!("kill: {e}"));
                    status = 1;
                    continue;
                }
            }
        } else {
            match t.parse::<i32>() {
                Ok(p) => vec![p],
                Err(_) => {
                    err(&format!("kill: not a pid or job: {t}"));
                    status = 1;
                    continue;
                }
            }
        };
        for target in targets {
            if let Err(e) = sys::kill(target, sig) {
                err(&format!("kill: {t}: {}", e.to_string().split(" (os error").next().unwrap_or("").to_lowercase()));
                status = 1;
            } else if t.starts_with('%') && sig != sys::SIGCONT && sig != sys::SIGSTOP {
                // wake a stopped job so it can act on the signal
                let _ = sys::kill(target, sys::SIGCONT);
            }
        }
    }
    status
}

/// `history`: the numbered commands as text (on a terminal or into a data command,
/// `history` is a table instead; see `data::run`). `-c` clears it, also on disk.
fn history(sh: &mut Shell, args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        Some("-c") => {
            sh.history.clear();
            crate::history::clear_file();
            return 0;
        }
        Some("--help") => {
            crate::help::print_page("history");
            return 0;
        }
        Some(a) => {
            err(&format!("history: unknown option: {a} (history shows the commands, history -c clears them)"));
            return 2;
        }
        None => {}
    }
    let width = sh.history.len().to_string().len();
    for (i, h) in sh.history.iter().enumerate() {
        out(&format!("{:>width$}  {}\n", i + 1, h.command.replace('\n', "\n        ")));
    }
    0
}

fn type_(sh: &mut Shell, args: &[String]) -> i32 {
    let mut status = 0;
    for name in args {
        match sh.command_kind(name) {
            Some("alias") => out(&format!("{name} is an alias for {}\n", shell_quote(&sh.aliases[name]))),
            Some("keyword") => out(&format!("{name} is a shell keyword\n")),
            Some("function") => out(&format!("{name} is a function\n")),
            Some("builtin") => out(&format!("{name} is a shell builtin\n")),
            Some("data") => match sh.find_command(name) {
                Some(p) => out(&format!("{name} is a data command (tables); ^{name} runs {p}\n")),
                None => out(&format!("{name} is a data command (tables)\n")),
            },
            Some(_) => out(&format!("{name} is {}\n", sh.find_command(name).unwrap_or_default())),
            None => {
                err(&format!("type: {name}: not found"));
                status = 1;
            }
        }
    }
    status
}

/// `command -v name`: prints how a name would be run (for scripts); `-V` is `type`.
fn command(sh: &mut Shell, args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        Some("-V") => type_(sh, &args[1..]),
        Some("-v") => {
            let mut status = 0;
            for name in &args[1..] {
                match sh.command_kind(name) {
                    Some("alias") => out(&format!("alias {name}={}\n", shell_quote(&sh.aliases[name]))),
                    Some("file") => {
                        out(&format!("{}\n", sh.find_command(name.trim_start_matches('^')).unwrap_or_default()))
                    }
                    Some("data") => out(&format!("{}\n", sh.find_command(name).unwrap_or_else(|| name.clone()))),
                    Some(_) => out(&format!("{name}\n")),
                    None => status = 1,
                }
            }
            status
        }
        Some(o) => {
            err(&format!("command: unknown option: {o}"));
            2
        }
        None => 0,
    }
}

fn flow(sh: &mut Shell, args: &[String], which: &str) -> i32 {
    let n: u32 = match args.first() {
        None => 1,
        Some(a) => match a.parse() {
            Ok(n) if n > 0 || which == "return" => n,
            _ => {
                err(&format!("{which}: bad number: {a}"));
                return 2;
            }
        },
    };
    match which {
        "return" => {
            if sh.func_depth == 0 {
                err("return: not in a function");
                return 1;
            }
            let status = if args.is_empty() { sh.last_status } else { n as i32 & 0xff };
            sh.last_status = status;
            sh.flow = Flow::Return;
            status
        }
        _ => {
            if sh.loop_depth == 0 {
                err(&format!("{which}: not in a loop"));
                return 1;
            }
            let n = n.min(sh.loop_depth);
            sh.flow = if which == "break" { Flow::Break(n) } else { Flow::Continue(n) };
            0
        }
    }
}

fn shift(sh: &mut Shell, args: &[String]) -> i32 {
    let n: usize = args.first().and_then(|a| a.parse().ok()).unwrap_or(1);
    if n > sh.params.len() {
        err("shift: not enough parameters");
        return 1;
    }
    sh.params.drain(..n);
    0
}

/// `read [-r] [-p prompt] [name...]`: reads one line from stdin. The line is split
/// on whitespace; the last name gets the rest. With no names, it goes to REPLY.
fn read(sh: &mut Shell, args: &[String]) -> i32 {
    let mut names = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-r" => {}
            "-p" => {
                i += 1;
                if let Some(p) = args.get(i) {
                    let _ = write!(std::io::stderr(), "{p}");
                    let _ = std::io::stderr().flush();
                }
            }
            n => names.push(n.to_string()),
        }
        i += 1;
    }
    let mut bytes = Vec::new();
    let mut eof = false;
    loop {
        match sys::read_byte(0) {
            Ok(Some(b'\n')) => break,
            Ok(Some(b)) => bytes.push(b),
            Ok(None) | Err(_) => {
                eof = true;
                break;
            }
        }
    }
    let line = String::from_utf8_lossy(&bytes).into_owned();
    if names.is_empty() {
        names.push("REPLY".into());
    }
    let mut rest = line.trim_start();
    for (k, name) in names.iter().enumerate() {
        if k + 1 == names.len() {
            sh.set_var(name, rest.trim_end());
        } else {
            let (w, r) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            sh.set_var(name, w);
            rest = r.trim_start();
        }
    }
    if eof && bytes.is_empty() { 1 } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting() {
        assert_eq!(shell_quote("abc"), "abc");
        assert_eq!(shell_quote("a b"), "'a b'");
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
        assert_eq!(shell_quote(""), "''");
    }

    #[test]
    fn echo_escapes() {
        assert_eq!(unescape(r"a\tb\n"), ("a\tb\n".into(), false));
        assert_eq!(unescape(r"x\cy"), ("x".into(), true));
        assert_eq!(unescape(r"\0101"), ("A".into(), false));
    }
}
