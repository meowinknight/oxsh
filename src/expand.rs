//! Word expansion: turns parsed words into the final argument strings.
//!
//! Order: tilde, parameters (`$x`), command substitution (`$(...)`), arithmetic
//! (`$((...))`), field splitting, globbing.
//!
//! oxsh's splitting rule is deliberately simpler than POSIX:
//! * `$var` is **never** split, even unquoted (like zsh and fish). `rm $file` is safe
//!   when the name has spaces.
//! * Unquoted `$(cmd)` **is** split on whitespace, so `for f in $(ls)` works. Quote it
//!   (`"$(cmd)"`) to keep it as one argument.
//! * `$@` always gives one argument per positional parameter.
//! * Globs only come from text you typed: a `*` inside a variable's value is literal.

use crate::ast::{List, ParamOp, Seg, Word};
use crate::shell::Shell;
use crate::{arith, glob, sys};
use std::io::Read;
use std::os::fd::FromRawFd;

/// A field being built: its text, the same text as a glob pattern (quoted chars
/// escaped), whether it has unquoted glob characters, and whether it must be kept
/// even if empty (because part of it was quoted).
#[derive(Default)]
struct Field {
    text: String,
    pat: String,
    magic: bool,
    keep: bool,
}

impl Field {
    fn push_literal(&mut self, s: &str) {
        self.text.push_str(s);
        self.pat.push_str(&glob::escape(s));
    }
}

impl Shell {
    /// Expands a word into zero or more fields (arguments).
    pub fn expand_word(&mut self, word: &Word) -> Result<Vec<String>, String> {
        let mut fields: Vec<Field> = vec![Field::default()];
        for (idx, seg) in word.iter().enumerate() {
            match seg {
                Seg::Lit(s) => {
                    // a leading ~ becomes the home directory (literal); the rest may hold globs
                    let (home, rest) = if idx == 0 { self.split_tilde(s) } else { (String::new(), s.as_str()) };
                    let cur = fields.last_mut().unwrap();
                    cur.push_literal(&home);
                    cur.text.push_str(rest);
                    cur.pat.push_str(rest);
                    if glob::has_magic(rest) {
                        cur.magic = true;
                    }
                }
                Seg::Quoted(s) => {
                    let cur = fields.last_mut().unwrap();
                    cur.push_literal(s);
                    cur.keep = true;
                }
                Seg::Param { name, op, quoted } if name == "@" || name == "*" => {
                    let _ = op;
                    let params = self.params.clone();
                    for (k, p) in params.iter().enumerate() {
                        if k > 0 {
                            fields.push(Field::default());
                        }
                        let cur = fields.last_mut().unwrap();
                        cur.push_literal(p);
                        cur.keep = true;
                    }
                    if *quoted && params.is_empty() {
                        // "$@" with no parameters expands to nothing at all
                    }
                }
                Seg::Param { name, op, quoted } => {
                    let v = self.expand_param(name, op)?;
                    let cur = fields.last_mut().unwrap();
                    cur.push_literal(&v);
                    if *quoted {
                        cur.keep = true;
                    }
                }
                Seg::CmdSub { list, quoted } => {
                    let out = self.command_substitution(list);
                    if *quoted {
                        let cur = fields.last_mut().unwrap();
                        cur.push_literal(&out);
                        cur.keep = true;
                    } else {
                        split_into(&mut fields, &out);
                    }
                }
                Seg::Arith(w) => {
                    let v = self.expand_arith(w)?;
                    fields.last_mut().unwrap().push_literal(&v);
                }
            }
        }

        let mut out = Vec::new();
        for f in fields {
            if f.text.is_empty() && !f.keep {
                continue;
            }
            if f.magic {
                let matches = glob::glob(&f.pat);
                if !matches.is_empty() {
                    out.extend(matches);
                    continue;
                }
            }
            out.push(f.text);
        }
        Ok(out)
    }

    /// Expands a word to exactly one string, with no splitting or globbing: used for
    /// assignments, redirection targets, here-documents and `case` subjects.
    pub fn expand_single(&mut self, word: &Word) -> Result<String, String> {
        let mut s = String::new();
        for (idx, seg) in word.iter().enumerate() {
            match seg {
                Seg::Lit(t) => s.push_str(&if idx == 0 { self.expand_tilde(t) } else { t.clone() }),
                Seg::Quoted(t) => s.push_str(t),
                Seg::Param { name, op, .. } => s.push_str(&self.expand_param(name, op)?),
                Seg::CmdSub { list, .. } => s.push_str(&self.command_substitution(list)),
                Seg::Arith(w) => s.push_str(&self.expand_arith(w)?),
            }
        }
        Ok(s)
    }

    /// Expands a word into a glob pattern (for `case`): quoted parts match literally.
    pub fn expand_pattern(&mut self, word: &Word) -> Result<String, String> {
        let mut p = String::new();
        for seg in word {
            match seg {
                Seg::Lit(t) => p.push_str(t),
                other => p.push_str(&glob::escape(&self.expand_single(&vec![other.clone()])?)),
            }
        }
        Ok(p)
    }

    fn expand_tilde(&self, s: &str) -> String {
        let (home, rest) = self.split_tilde(s);
        home + rest
    }

    /// Splits a leading `~` or `~/` off a word: (home directory, rest of the word).
    fn split_tilde<'a>(&self, s: &'a str) -> (String, &'a str) {
        if s == "~" {
            return (self.home(), "");
        }
        if let Some(rest) = s.strip_prefix("~/") {
            return (format!("{}/", self.home().trim_end_matches('/')), rest);
        }
        (String::new(), s)
    }

    fn expand_param(&mut self, name: &str, op: &ParamOp) -> Result<String, String> {
        let v = self.get_var(name);
        Ok(match op {
            ParamOp::Plain => v.unwrap_or_default(),
            ParamOp::Length => v.unwrap_or_default().chars().count().to_string(),
            ParamOp::Default(w) => match v {
                Some(v) if !v.is_empty() => v,
                _ => self.expand_single(w)?,
            },
        })
    }

    fn expand_arith(&mut self, w: &Word) -> Result<String, String> {
        let text = self.expand_single(w)?;
        let vars = self.vars.clone();
        let params = self.params.clone();
        let lookup = move |n: &str| -> Option<String> {
            if let Ok(k) = n.parse::<usize>() {
                return params.get(k.checked_sub(1)?).cloned();
            }
            vars.get(n).map(|v| v.value.clone())
        };
        arith::eval(&text, &lookup).map(|n| n.to_string())
    }

    /// Runs `list` in a forked copy of the shell and returns its output, minus
    /// trailing newlines. Sets `$?` to its exit status.
    pub fn command_substitution(&mut self, list: &List) -> String {
        let (r, w) = match sys::pipe() {
            Ok(p) => p,
            Err(e) => {
                eprintln!("oxsh: pipe: {e}");
                return String::new();
            }
        };
        let pid = match sys::fork() {
            Ok(p) => p,
            Err(e) => {
                eprintln!("oxsh: fork: {e}");
                sys::close(r);
                sys::close(w);
                return String::new();
            }
        };
        if pid == 0 {
            self.become_subshell();
            sys::close(r);
            let _ = sys::dup2(w, 1);
            sys::close(w);
            let status = self.run_list(list);
            self.exit_child(status);
        }
        sys::close(w);
        let mut file = unsafe { std::fs::File::from_raw_fd(r) };
        let mut buf = Vec::new();
        let _ = file.read_to_end(&mut buf);
        drop(file);
        if let Ok(Some((_, st))) = sys::waitpid(pid, 0) {
            self.last_status = st.code();
            self.cmdsub_status = Some(st.code());
        }
        let mut s = String::from_utf8_lossy(&buf).into_owned();
        while s.ends_with('\n') {
            s.pop();
        }
        s
    }
}

/// Appends command output to the fields, splitting it on whitespace.
fn split_into(fields: &mut Vec<Field>, out: &str) {
    let starts_ws = out.starts_with(char::is_whitespace);
    let ends_ws = out.ends_with(char::is_whitespace);
    let pieces: Vec<&str> = out.split_whitespace().collect();
    if pieces.is_empty() {
        if starts_ws && !fields.last().unwrap().text.is_empty() {
            fields.push(Field::default());
        }
        return;
    }
    for (k, p) in pieces.iter().enumerate() {
        let cur = fields.last_mut().unwrap();
        if k > 0 || (starts_ws && (!cur.text.is_empty() || cur.keep)) {
            fields.push(Field::default());
        }
        let cur = fields.last_mut().unwrap();
        cur.push_literal(p);
        cur.keep = true;
    }
    if ends_ws {
        fields.push(Field::default());
    }
}

#[cfg(test)]
mod tests {
    use crate::parser::parse;
    use crate::shell::Shell;

    fn words(sh: &mut Shell, src: &str) -> Vec<String> {
        let list = parse(src).unwrap();
        let crate::ast::CmdKind::Simple(s) = &list[0].and_or.first.cmds[0].kind else { panic!() };
        let mut out = Vec::new();
        for w in &s.words {
            out.extend(sh.expand_word(w).unwrap());
        }
        out
    }

    #[test]
    fn variables_are_not_split_or_globbed() {
        let mut sh = Shell::new("oxsh".into(), vec![]);
        sh.set_var("F", "a b *");
        assert_eq!(words(&mut sh, "echo $F"), ["echo", "a b *"]);
        assert_eq!(words(&mut sh, "echo x${F}y"), ["echo", "xa b *y"]);
    }

    #[test]
    fn empty_unquoted_expansions_vanish() {
        let mut sh = Shell::new("oxsh".into(), vec![]);
        assert_eq!(words(&mut sh, "echo $NOPE_UNSET \"$NOPE_UNSET\" ''"), ["echo", "", ""]);
    }

    #[test]
    fn positional_parameters() {
        let mut sh = Shell::new("oxsh".into(), vec!["one".into(), "two words".into()]);
        assert_eq!(words(&mut sh, "echo \"$@\""), ["echo", "one", "two words"]);
        assert_eq!(words(&mut sh, "echo x\"$@\"y"), ["echo", "xone", "two wordsy"]);
        assert_eq!(words(&mut sh, "echo $# $1"), ["echo", "2", "one"]);
        let mut empty = Shell::new("oxsh".into(), vec![]);
        assert_eq!(words(&mut empty, "echo \"$@\""), ["echo"]);
    }

    #[test]
    fn defaults_lengths_arith_tilde() {
        let mut sh = Shell::new("oxsh".into(), vec![]);
        sh.set_var("HOME", "/home/me");
        sh.set_var("N", "4");
        assert_eq!(
            words(&mut sh, "echo ${NOPE:-fallback $N} ${#HOME} $((N * 2 + 1))"),
            ["echo", "fallback 4", "8", "9"]
        );
        assert_eq!(words(&mut sh, "echo ~ ~/x a~"), ["echo", "/home/me", "/home/me/x", "a~"]);
        assert_eq!(words(&mut sh, "echo '~'"), ["echo", "~"]);
    }

    #[test]
    fn command_substitution_splits_unless_quoted() {
        let mut sh = Shell::new("oxsh".into(), vec![]);
        assert_eq!(words(&mut sh, "echo $(echo a b) \"$(echo c d)\""), ["echo", "a", "b", "c d"]);
        assert_eq!(words(&mut sh, "echo x$(echo 1 2)y"), ["echo", "x1", "2y"]);
    }

    #[test]
    fn unmatched_globs_stay_literal() {
        let mut sh = Shell::new("oxsh".into(), vec![]);
        assert_eq!(words(&mut sh, "echo /nonexistent-dir-oxsh/*.zz"), ["echo", "/nonexistent-dir-oxsh/*.zz"]);
        assert_eq!(words(&mut sh, "echo '*'"), ["echo", "*"]);
    }
}
