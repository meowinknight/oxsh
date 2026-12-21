//! Filename globbing (`*.rs`, `src/**/mod.rs`, `file?.[ch]`) and pattern matching for `case`.
//!
//! Patterns come from the expander with a backslash in front of every character that
//! was quoted, so `"*".txt` matches only a file literally named `*.txt`.

use std::fs;

/// True if the pattern has any unescaped glob characters.
pub fn has_magic(pat: &str) -> bool {
    let mut esc = false;
    for c in pat.chars() {
        if esc {
            esc = false;
        } else if c == '\\' {
            esc = true;
        } else if matches!(c, '*' | '?' | '[') {
            return true;
        }
    }
    false
}

/// Removes escaping backslashes.
pub fn unescape(pat: &str) -> String {
    let mut out = String::new();
    let mut esc = false;
    for c in pat.chars() {
        if esc {
            out.push(c);
            esc = false;
        } else if c == '\\' {
            esc = true;
        } else {
            out.push(c);
        }
    }
    out
}

/// Escapes every glob-special character (and backslash) in literal text.
pub fn escape(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if matches!(c, '*' | '?' | '[' | ']' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Matches `name` against a pattern: `*` (any run), `?` (any char), `[abc]`, `[a-z]`,
/// `[!x]` / `[^x]`, and `\x` for a literal x.
pub fn matches(pat: &str, name: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let n: Vec<char> = name.chars().collect();
    match_from(&p, &n)
}

fn match_from(p: &[char], n: &[char]) -> bool {
    // iterative matcher with backtracking to the last '*'
    let (mut pi, mut ni) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ni < n.len() {
        if pi < p.len() {
            match p[pi] {
                '*' => {
                    star = Some((pi, ni));
                    pi += 1;
                    continue;
                }
                '?' => {
                    pi += 1;
                    ni += 1;
                    continue;
                }
                '[' => {
                    if let Some((ok, len)) = match_class(&p[pi..], n[ni]) {
                        if ok {
                            pi += len;
                            ni += 1;
                            continue;
                        }
                    } else if n[ni] == '[' {
                        // no closing ']': a literal '['
                        pi += 1;
                        ni += 1;
                        continue;
                    }
                }
                '\\' if pi + 1 < p.len() => {
                    if p[pi + 1] == n[ni] {
                        pi += 2;
                        ni += 1;
                        continue;
                    }
                }
                c => {
                    if c == n[ni] {
                        pi += 1;
                        ni += 1;
                        continue;
                    }
                }
            }
        }
        // mismatch: retry from the last star, letting it eat one more char
        match star {
            Some((sp, sn)) => {
                pi = sp + 1;
                ni = sn + 1;
                star = Some((sp, sn + 1));
            }
            None => return false,
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Matches one char against a `[...]` class at the start of `p`.
/// Returns (matched, length of the class in the pattern), or None if unterminated.
fn match_class(p: &[char], c: char) -> Option<(bool, usize)> {
    let mut i = 1;
    let negate = matches!(p.get(1), Some('!' | '^'));
    if negate {
        i += 1;
    }
    let mut matched = false;
    let mut first = true;
    loop {
        let ch = *p.get(i)?;
        if ch == ']' && !first {
            return Some((matched != negate, i + 1));
        }
        first = false;
        let (lo, step) = if ch == '\\' { (*p.get(i + 1)?, 2) } else { (ch, 1) };
        i += step;
        if p.get(i) == Some(&'-') && p.get(i + 1).is_some_and(|&x| x != ']') {
            let hi_raw = *p.get(i + 1)?;
            let (hi, step2) = if hi_raw == '\\' { (*p.get(i + 2)?, 3) } else { (hi_raw, 2) };
            i += step2;
            if lo <= c && c <= hi {
                matched = true;
            }
        } else if lo == c {
            matched = true;
        }
    }
}

/// Expands a glob pattern to the sorted list of matching paths (empty if none match).
pub fn glob(pattern: &str) -> Vec<String> {
    let absolute = pattern.starts_with('/');
    let parts: Vec<&str> = pattern.split('/').filter(|s| !s.is_empty()).collect();
    let mut results = Vec::new();
    let base = if absolute { "/".to_string() } else { String::new() };
    walk(&base, &parts, &mut results);
    results.sort();
    results.dedup();
    results
}

fn join(base: &str, name: &str) -> String {
    if base.is_empty() {
        name.to_string()
    } else if base.ends_with('/') {
        format!("{base}{name}")
    } else {
        format!("{base}/{name}")
    }
}

fn list_dir(base: &str) -> Vec<String> {
    let dir = if base.is_empty() { "." } else { base };
    let Ok(rd) = fs::read_dir(dir) else { return vec![] };
    let mut names: Vec<String> =
        rd.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

fn is_dir(path: &str) -> bool {
    fs::metadata(if path.is_empty() { "." } else { path }).map(|m| m.is_dir()).unwrap_or(false)
}

fn walk(base: &str, parts: &[&str], out: &mut Vec<String>) {
    let Some((first, rest)) = parts.split_first() else {
        if !base.is_empty() {
            out.push(base.to_string());
        }
        return;
    };
    if *first == "**" {
        // zero directories...
        walk(base, rest, out);
        // ...or one more, recursively (skipping hidden directories)
        for name in list_dir(base) {
            if name.starts_with('.') {
                continue;
            }
            let path = join(base, &name);
            if is_dir(&path) && !fs::symlink_metadata(&path).map(|m| m.file_type().is_symlink()).unwrap_or(false) {
                walk(&path, parts, out);
            }
        }
        return;
    }
    if !has_magic(first) {
        let path = join(base, &unescape(first));
        if rest.is_empty() {
            if fs::symlink_metadata(&path).is_ok() {
                out.push(path);
            }
        } else if is_dir(&path) {
            walk(&path, rest, out);
        }
        return;
    }
    let show_hidden = first.starts_with('.') || first.starts_with("\\.");
    for name in list_dir(base) {
        if name.starts_with('.') && !show_hidden {
            continue;
        }
        if matches(first, &name) {
            let path = join(base, &name);
            if rest.is_empty() {
                out.push(path);
            } else if is_dir(&path) {
                walk(&path, rest, out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching() {
        assert!(matches("*.rs", "main.rs"));
        assert!(!matches("*.rs", "main.rc"));
        assert!(matches("a?c", "abc"));
        assert!(matches("[a-c]x", "bx"));
        assert!(!matches("[!a-c]x", "bx"));
        assert!(matches("[^a]", "b"));
        assert!(matches("*a*b*", "xxaxxbxx"));
        assert!(matches("\\*", "*"));
        assert!(!matches("\\*", "x"));
        assert!(matches("[]]", "]"));
        assert!(matches("[", "["));
        assert!(matches("", ""));
        assert!(matches("*", ""));
        assert!(!matches("?", ""));
    }

    #[test]
    fn escaping() {
        assert_eq!(escape("a*b"), "a\\*b");
        assert!(!has_magic(&escape("a*b?[c]")));
        assert_eq!(unescape(&escape("a*b\\")), "a*b\\");
        assert!(has_magic("src/*.rs"));
    }

    #[test]
    fn globbing_files() {
        let dir = std::env::temp_dir().join(format!("oxsh-glob-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("sub/deep")).unwrap();
        for f in ["a.rs", "b.rs", "c.txt", ".hidden.rs", "sub/d.rs", "sub/deep/e.rs"] {
            fs::write(dir.join(f), "").unwrap();
        }
        let d = dir.to_string_lossy();
        let rel = |v: Vec<String>| v.into_iter().map(|p| p[d.len() + 1..].to_string()).collect::<Vec<_>>();
        assert_eq!(rel(glob(&format!("{d}/*.rs"))), ["a.rs", "b.rs"]);
        assert_eq!(rel(glob(&format!("{d}/.*.rs"))), [".hidden.rs"]);
        assert_eq!(rel(glob(&format!("{d}/*/*.rs"))), ["sub/d.rs"]);
        assert_eq!(rel(glob(&format!("{d}/**/*.rs"))), ["a.rs", "b.rs", "sub/d.rs", "sub/deep/e.rs"]);
        assert!(glob(&format!("{d}/*.nope")).is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }
}
