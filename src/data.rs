//! Structured data: nu-style tables that flow through pipelines.
//!
//! Data commands (`ls`, `ps`, `open`, `where`, `sort-by`, `get`, `to json`, ...) work
//! on [`Value`]s instead of text. Each pipeline stage is still its own process, so
//! values travel between data commands as bytes: a magic header followed by JSON
//! (with tags for file sizes and dates). What a data command prints depends on where
//! its output goes:
//!
//! * into another data command: the binary-safe data format above;
//! * to a terminal: a pretty table with borders and colors;
//! * anywhere else (a file, `grep`, `$(...)`): plain text that is easy to process.
//!
//! Text from normal programs (`cat file | where ...`) arrives as a string and is
//! split into lines when a command needs a list.

use crate::shell::Shell;
use crate::sys;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::io::{Read, Write};
use std::time::{SystemTime, UNIX_EPOCH};

/// Marks a pipe that carries data instead of text. Starts with an ASCII record
/// separator, which never begins normal text output.
pub const MAGIC: &[u8] = b"\x1eOXSH-DATA\n";

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Nothing,
    Bool(bool),
    Int(i64),
    Float(f64),
    /// A size in bytes, shown as "4.2 kB".
    Size(u64),
    /// Seconds since the Unix epoch, shown as "3 hours ago".
    Date(i64),
    /// A length of time in seconds, shown as "3m 20s".
    Duration(i64),
    Str(String),
    List(Vec<Value>),
    Record(Vec<(String, Value)>),
}

type Res<T> = Result<T, String>;

pub const DATA_COMMANDS: &[(&str, &str)] = &[
    ("ls", "list files as a table (^ls runs the normal ls)"),
    ("ps", "list processes as a table (^ps runs the normal ps)"),
    ("open", "read a file: .json/.csv/.tsv become tables, anything else text"),
    ("sys", "facts about this machine: os, kernel, uptime, cpus, load, memory"),
    ("du", "disk usage as a table: du, du ~/Downloads (^du runs the normal du)"),
    ("where", "keep rows that match: where size > 1mb, where name =~ .rs"),
    ("select", "keep only these columns: select name size"),
    ("reject", "drop these columns"),
    ("sort-by", "sort by a column: sort-by size -r"),
    ("reverse", "reverse the order"),
    ("first", "the first row, or the first n rows"),
    ("last", "the last row, or the last n rows (^last for the login history)"),
    ("skip", "skip the first n rows"),
    ("get", "one column as a list, or one field: get name, get 0.name"),
    ("length", "count rows (or lines of text)"),
    ("uniq", "remove duplicates (^uniq for the normal one)"),
    ("count-by", "count the rows per value of a column: ps | count-by user"),
    ("each", "run a command for every row: each rm {name}, each echo {}"),
    ("columns", "list the column names"),
    ("describe", "show what kind of data this is"),
    ("math", "math sum|avg|min|max over a list of numbers or sizes"),
    ("lines", "split text into a list of lines"),
    ("detect", "detect columns: turn aligned text (df, ps aux) into a table"),
    ("from", "parse text: from json|csv|tsv"),
    ("to", "turn data into text: to json|csv|tsv|md|text"),
];

pub fn is_data_command(name: &str) -> bool {
    DATA_COMMANDS.iter().any(|(n, _)| *n == name)
}

/// Commands that produce data from nothing (they don't read their input).
pub fn is_source(name: &str) -> bool {
    matches!(name, "ls" | "ps" | "open" | "sys" | "du" | "history")
}

/// Builtins that are also data sources. `history` is a table on the screen or piped
/// into a data command, and the builtin's numbered text everywhere else.
pub fn is_data_builtin(name: &str) -> bool {
    name == "history"
}

/// Whether the data version of `ls`/`ps`/`du` understands these arguments. If not, the
/// normal program runs instead (so `ls --color=never -1` still works as usual).
pub fn args_supported(name: &str, args: &[String]) -> bool {
    match name {
        "ls" => args.iter().all(|a| a == "-" || !a.starts_with('-') || a[1..].chars().all(|c| "alhtrSAd".contains(c))),
        "ps" => args.is_empty(),
        "du" => args.iter().all(|a| !a.starts_with('-')),
        "history" => args.is_empty(),
        _ => true,
    }
}

/// Where a command sits in its pipeline, for deciding data vs. normal program.
pub struct DataCtx {
    pub prev_data: bool,
    pub next_is_data_name: bool,
    /// The output goes straight to a terminal.
    pub tty_out: bool,
}

impl Shell {
    /// Should `argv` run as a data command here?
    ///
    /// Names that aren't also programs (`where`, `sort-by`, ...) always are. Names that
    /// are (`ls`, `ps`, `uniq`, `last`) only when that's clearly what you want: a source
    /// like `ls` when its output goes to the screen or into a data command, a filter
    /// like `uniq` when its input is data.
    pub fn wants_data(&self, argv: &[String], ctx: &DataCtx) -> bool {
        let name = argv[0].as_str();
        let builtin = is_data_builtin(name);
        if !(is_data_command(name) || builtin) || self.functions.contains_key(name) {
            return false;
        }
        // a builtin like history clashes with its own text output, the way ls does with ^ls
        if !builtin && self.find_command(name).is_none() {
            return true;
        }
        if is_source(name) {
            args_supported(name, &argv[1..]) && (ctx.next_is_data_name || ctx.tty_out)
        } else {
            ctx.prev_data
        }
    }
}

// ------------------------------------------------------------ running

/// Runs a data command. `has_input`: something is piped or redirected into it.
pub fn run(sh: &mut Shell, argv: &[String], has_input: bool) -> i32 {
    let name = argv[0].as_str();
    // `where --help` shows the help page; the ones that are also programs keep their own
    if argv.get(1).map(String::as_str) == Some("--help") && !ALSO_PROGRAMS.contains(&name) {
        crate::help::print_page(name);
        return 0;
    }
    let input = if is_source(name) || !has_input {
        Value::Nothing
    } else {
        match read_input() {
            Ok(v) => v,
            Err(e) => {
                eprintln!("oxsh: {name}: {e}");
                return 1;
            }
        }
    };
    if name == "each" {
        return each(sh, &argv[1..], input);
    }
    // Ctrl+C reaches the interactive shell itself while a command like `du /` runs in it
    let catch = sh.interactive && sys::catch_interrupts();
    let result = if name == "history" { Ok(crate::history::table(&sh.history)) } else { exec(name, &argv[1..], input) };
    if catch {
        sys::stop_catching_interrupts();
    }
    match result {
        Ok(v) => {
            emit(&v, sh.data_out);
            0
        }
        Err(e) => {
            eprintln!("oxsh: {name}: {}", with_hint(name, e));
            if catch && sys::interrupted() { 130 } else { 1 }
        }
    }
}

/// Data commands that are also normal programs: their `--help` is the program's.
const ALSO_PROGRAMS: &[&str] = &["ls", "ps", "du", "uniq", "last"];

/// Ends a usage error with where to learn more: `... (try: help where)`.
fn with_hint(name: &str, e: String) -> String {
    if e.contains("usage:") { format!("{e} (try: help {name})") } else { e }
}

/// "no column 'sise' - did you mean 'size'?", or the list of columns when nothing is close.
fn no_column(col: &str, names: &[String]) -> String {
    let first = col.split('.').next().unwrap_or(col);
    match crate::shell::closest(first, names.iter().map(String::as_str)) {
        Some(s) => format!("no column '{col}' - did you mean '{s}'?"),
        None if names.is_empty() => format!("no column '{col}': there are no columns here"),
        None => format!("no column '{col}' (columns: {})", names.join(", ")),
    }
}

/// An unknown sub-word like `from jsno`: says which ones exist, and which was meant.
fn unknown_word(what: &str, word: &str, valid: &[&str], usage: &str) -> String {
    match crate::shell::closest(word, valid.iter().copied()) {
        Some(s) => format!("unknown {what} '{word}' - did you mean '{s}'?\n{usage}"),
        None => format!("unknown {what} '{word}'\n{usage}"),
    }
}

/// Plain text (or a list of plain lines), not a table: it has no columns.
fn is_plain_text(v: &Value) -> bool {
    match v {
        Value::Str(_) => true,
        Value::List(l) => !l.is_empty() && l.iter().all(|x| matches!(x, Value::Str(_))),
        _ => false,
    }
}

/// The error for asking plain text for a column, with ways to make it a table.
fn plain_text_has_no(col: &str, input: &Value, tip: &str) -> String {
    let what = if matches!(input, Value::Str(_)) { "plain text (lines)" } else { "a plain list" };
    let tip = if tip.is_empty() { String::new() } else { format!("\n  {tip}") };
    format!(
        "no column '{col}': the input is {what}, not a table{tip}\n  to make it a table, use detect columns, from csv or from json first"
    )
}

/// Reads the command's input (something is piped or redirected in): data from a data
/// command, text from anything else.
fn read_input() -> Res<Value> {
    let mut bytes = Vec::new();
    std::io::stdin().lock().read_to_end(&mut bytes).map_err(|e| format!("reading input: {e}"))?;
    input_value(&bytes)
}

/// What a command's input bytes mean: data after the magic header, otherwise text.
/// Empty text is an empty list (no lines), so `printf '' | length` is 0.
fn input_value(bytes: &[u8]) -> Res<Value> {
    if let Some(rest) = bytes.strip_prefix(MAGIC) {
        let text = std::str::from_utf8(rest).map_err(|_| "corrupt data in pipe".to_string())?;
        return parse_json(text, true);
    }
    if bytes.is_empty() {
        return Ok(Value::List(vec![]));
    }
    Ok(Value::Str(String::from_utf8_lossy(bytes).into_owned()))
}

fn emit(v: &Value, data_out: bool) {
    let out = if data_out {
        let mut s = String::from_utf8(MAGIC.to_vec()).unwrap();
        write_json(v, &mut s, None, 0, true);
        s.push('\n');
        s
    } else if sys::isatty(1) {
        pretty(v, sys::term_width())
    } else {
        plain(v)
    };
    let mut so = std::io::stdout().lock();
    let _ = so.write_all(out.as_bytes());
    let _ = so.flush();
}

fn exec(name: &str, args: &[String], input: Value) -> Res<Value> {
    match name {
        "ls" => ls(args),
        "ps" => ps(),
        "open" => open(args),
        "sys" => Ok(sys_info()),
        "du" => du(args),
        "count-by" => count_by(args, input),
        "where" => where_(args, input),
        "select" => select(args, input, true),
        "reject" => select(args, input, false),
        "sort-by" => sort_by(args, input),
        "reverse" => {
            let mut l = as_list(input)?;
            l.reverse();
            Ok(Value::List(l))
        }
        "first" | "last" | "skip" => take(name, args, input),
        "get" => {
            let [path] = args else { return Err("usage: get <column or path>, e.g. get name or get 0.size".into()) };
            get(&input, path)
        }
        "length" => match input {
            Value::Record(r) => Ok(Value::Int(r.len() as i64)),
            v => Ok(Value::Int(as_list(v)?.len() as i64)),
        },
        "uniq" => {
            let mut seen = HashSet::new();
            let l = as_list(input)?.into_iter().filter(|v| seen.insert(to_json(v))).collect();
            Ok(Value::List(l))
        }
        "columns" => Ok(Value::List(column_names(&input).into_iter().map(Value::Str).collect())),
        "describe" => Ok(Value::Str(describe(&input))),
        "math" => math(args, input),
        "lines" => Ok(Value::List(lines(&text_of(input)?))),
        "detect" => {
            const USAGE: &str = "usage: detect columns";
            match args.first().map(String::as_str) {
                Some("columns") => Ok(detect_columns(&text_of(input)?)),
                Some(w) => Err(unknown_word("word", w, &["columns"], USAGE)),
                None => Err(USAGE.into()),
            }
        }
        "from" => {
            const USAGE: &str = "usage: from json|csv|tsv|lines";
            let format = args.first().map(String::as_str);
            match format {
                None => return Err(USAGE.into()),
                Some("json" | "csv" | "tsv" | "lines") => {}
                Some(f) => return Err(unknown_word("format", f, &["json", "csv", "tsv", "lines"], USAGE)),
            }
            let text = text_of(input)?;
            match format {
                Some("json") => parse_json(&text, false),
                Some("csv") => parse_csv(&text, ','),
                Some("tsv") => parse_csv(&text, '\t'),
                Some("lines") => Ok(Value::List(lines(&text))),
                _ => Err(USAGE.into()),
            }
        }
        "to" => Ok(Value::Str(match args.first().map(String::as_str) {
            Some("json") => {
                let mut s = String::new();
                let compact = args.iter().any(|a| a == "-r" || a == "--raw");
                write_json(&input, &mut s, if compact { None } else { Some(2) }, 0, false);
                s.push('\n');
                s
            }
            Some("csv") => to_csv(&input, ','),
            Some("tsv") => to_csv(&input, '\t'),
            Some("md") => to_md(&input),
            Some("text") => plain(&input),
            Some(f) => {
                let usage = "usage: to json|csv|tsv|md|text";
                return Err(unknown_word("format", f, &["json", "csv", "tsv", "md", "text"], usage));
            }
            None => return Err("usage: to json|csv|tsv|md|text".into()),
        })),
        _ => Err("not a data command".into()),
    }
}

// ------------------------------------------------------------ helpers

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

const NO_INPUT: &str = "no input: pipe something into it, e.g. ls | where size > 1kb";

/// Turns the input into a list of items: lists stay lists, text becomes lines.
fn as_list(v: Value) -> Res<Vec<Value>> {
    match v {
        Value::List(l) => Ok(l),
        Value::Str(s) => Ok(lines(&s)),
        Value::Nothing => Err(NO_INPUT.into()),
        other => Ok(vec![other]),
    }
}

fn text_of(v: Value) -> Res<String> {
    match v {
        Value::Str(s) => Ok(s),
        Value::Nothing => Err(NO_INPUT.into()),
        Value::List(l) if l.iter().all(|x| matches!(x, Value::Str(_))) => Ok(l
            .into_iter()
            .map(|x| if let Value::Str(s) = x { s } else { String::new() })
            .collect::<Vec<_>>()
            .join("\n")),
        _ => Err("this needs text as input, but got data (try `to text` first)".into()),
    }
}

fn lines(s: &str) -> Vec<Value> {
    s.lines().map(|l| Value::Str(l.to_string())).collect()
}

fn field<'a>(rec: &'a [(String, Value)], name: &str) -> Option<&'a Value> {
    rec.iter().find(|(k, _)| k == name).map(|(_, v)| v)
}

/// All column names of a table (in order of first appearance), or a record's fields.
fn column_names(v: &Value) -> Vec<String> {
    let mut cols: Vec<String> = Vec::new();
    let mut add = |r: &[(String, Value)]| {
        for (k, _) in r {
            if !cols.contains(k) {
                cols.push(k.clone());
            }
        }
    };
    match v {
        Value::Record(r) => add(r),
        Value::List(l) => {
            for item in l {
                if let Value::Record(r) = item {
                    add(r);
                }
            }
        }
        _ => {}
    }
    cols
}

fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Nothing => "nothing",
        Value::Bool(_) => "bool",
        Value::Int(_) => "int",
        Value::Float(_) => "float",
        Value::Size(_) => "filesize",
        Value::Date(_) => "date",
        Value::Duration(_) => "duration",
        Value::Str(_) => "string",
        Value::List(l) if !l.is_empty() && l.iter().all(|x| matches!(x, Value::Record(_))) => "table",
        Value::List(_) => "list",
        Value::Record(_) => "record",
    }
}

fn describe(v: &Value) -> String {
    match v {
        Value::List(l) if type_name(v) == "table" => {
            let cols: Vec<String> = column_names(v)
                .into_iter()
                .map(|c| {
                    let t = l.iter().find_map(|r| if let Value::Record(r) = r { field(r, &c) } else { None });
                    format!("{c}: {}", t.map(type_name).unwrap_or("nothing"))
                })
                .collect();
            format!("table<{}> ({} rows)", cols.join(", "), l.len())
        }
        Value::List(l) => {
            let mut kinds: Vec<&str> = l.iter().map(type_name).collect();
            kinds.dedup();
            let inner = if kinds.len() == 1 { kinds[0] } else { "any" };
            format!("list<{inner}> ({} items)", l.len())
        }
        Value::Record(r) => {
            let f: Vec<String> = r.iter().map(|(k, v)| format!("{k}: {}", type_name(v))).collect();
            format!("record<{}>", f.join(", "))
        }
        Value::Str(s) => format!("string ({} lines)", s.lines().count()),
        other => type_name(other).to_string(),
    }
}

// ------------------------------------------------------------ filters

fn where_(args: &[String], input: Value) -> Res<Value> {
    const USAGE: &str = "usage: where <column> <op> <value>   ops: == != < <= > >= =~ (contains) !~ starts-with ends-with\n  e.g. where size > 10mb, where name =~ .rs, where modified < 1day";
    let (path, op, lit) = match args {
        [p, op, rest @ ..] if !rest.is_empty() => (p.as_str(), op.as_str(), rest.join(" ")),
        _ => return Err(USAGE.into()),
    };
    if !matches!(op, "==" | "=" | "!=" | "<" | "<=" | ">" | ">=" | "=~" | "!~" | "starts-with" | "ends-with") {
        let ops = ["==", "!=", "<", "<=", ">", ">=", "=~", "!~", "starts-with", "ends-with"];
        return Err(unknown_word("operator", op, &ops, USAGE));
    }
    if path != "it" && path != "value" && is_plain_text(&input) {
        let tip = format!("use it for the whole line: where it {op} {lit}");
        return Err(plain_text_has_no(path, &input, &tip));
    }
    let rows = as_list(input)?;
    if rows.is_empty() {
        return Ok(Value::List(rows));
    }
    let now = now();
    let mut out = Vec::new();
    let mut found = false;
    for row in &rows {
        let cell = if path == "it" || !matches!(row, Value::Record(_)) && path == "value" {
            Some(row.clone())
        } else {
            get(row, path).ok()
        };
        let Some(cell) = cell else { continue };
        found = true;
        if compare(&cell, op, &lit, now)? {
            out.push(row.clone());
        }
    }
    if !found {
        let names = column_names(&Value::List(rows));
        if names.is_empty() {
            return Err(format!("no column '{path}': these are plain values, so use it: where it {op} {lit}"));
        }
        return Err(no_column(path, &names));
    }
    Ok(Value::List(out))
}

/// Compares a cell with a literal typed on the command line, reading the literal as
/// the cell's type: `1kb` for sizes, `2day` (an age) or `2024-01-31` for dates.
fn compare(v: &Value, op: &str, lit: &str, now: i64) -> Res<bool> {
    match op {
        "=~" | "!~" | "starts-with" | "ends-with" => {
            let text = cell_plain(v);
            let r = match op {
                "starts-with" => text.starts_with(lit),
                "ends-with" => text.ends_with(lit),
                _ => text.contains(lit),
            };
            return Ok(if op == "!~" { !r } else { r });
        }
        _ => {}
    }
    let bad = |what: &str| format!("can't compare {} with '{lit}' (expected {what})", type_name(v));
    let ord = match v {
        Value::Size(n) => n.cmp(&parse_size(lit).ok_or_else(|| bad("a size like 10kb or 2mb"))?),
        Value::Int(n) => match lit.parse::<i64>() {
            Ok(m) => n.cmp(&m),
            Err(_) => {
                let f: f64 = lit.parse().map_err(|_| bad("a number"))?;
                (*n as f64).partial_cmp(&f).unwrap_or(Ordering::Equal)
            }
        },
        Value::Float(x) => x.partial_cmp(&lit.parse::<f64>().map_err(|_| bad("a number"))?).unwrap_or(Ordering::Equal),
        Value::Date(t) => {
            if let Some(d) = parse_duration(lit) {
                // `modified < 1day`: compares the age
                (now - t).cmp(&d)
            } else if let Some(t2) = parse_date(lit) {
                t.cmp(&t2)
            } else {
                return Err(bad("an age like 2day or 3hr, or a date like 2024-01-31"));
            }
        }
        Value::Duration(d) => {
            let want = parse_duration(lit).or_else(|| lit.trim().parse().ok());
            d.cmp(&want.ok_or_else(|| bad("a duration like 30s, 5min, 2hr or 3day"))?)
        }
        Value::Bool(b) => b.cmp(&match lit {
            "true" => true,
            "false" => false,
            _ => return Err(bad("true or false")),
        }),
        Value::Str(s) => s.as_str().cmp(lit),
        Value::Nothing => return Ok(op == "!="),
        Value::List(_) | Value::Record(_) => {
            return Err(format!("can't compare a {} (use get to reach inside)", type_name(v)));
        }
    };
    Ok(match op {
        "==" | "=" => ord == Ordering::Equal,
        "!=" => ord != Ordering::Equal,
        "<" => ord == Ordering::Less,
        "<=" => ord != Ordering::Greater,
        ">" => ord == Ordering::Greater,
        _ => ord != Ordering::Less,
    })
}

/// `10`, `10b`, `1.5kb`, `2mib`, `3G` → bytes. kb/mb/gb are powers of 1000, kib/mib/gib of 1024.
pub fn parse_size(s: &str) -> Option<u64> {
    let s = s.trim().to_ascii_lowercase();
    let split = s.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(s.len());
    let (num, unit) = s.split_at(split);
    let n: f64 = num.parse().ok()?;
    let mult: f64 = match unit.trim() {
        "" | "b" => 1.0,
        "k" | "kb" => 1e3,
        "m" | "mb" => 1e6,
        "g" | "gb" => 1e9,
        "t" | "tb" => 1e12,
        "kib" => 1024.0,
        "mib" => 1024f64.powi(2),
        "gib" => 1024f64.powi(3),
        "tib" => 1024f64.powi(4),
        _ => return None,
    };
    Some((n * mult).round() as u64)
}

/// `30s`, `5min`, `2hr`, `3day`, `1wk`, `6month`, `1yr` → seconds.
pub fn parse_duration(s: &str) -> Option<i64> {
    // several parts add up, the way tables show durations: `3m 20s`, `1h30m`
    let s = s.trim().to_ascii_lowercase();
    let mut parts = Vec::new();
    let mut start = 0;
    for (i, c) in s.char_indices().skip(1) {
        let prev = s[..i].chars().next_back().unwrap_or(' ');
        if (c.is_ascii_digit() || c == '.') && !(prev.is_ascii_digit() || prev == '.') {
            parts.push(&s[start..i]);
            start = i;
        }
    }
    parts.push(&s[start..]);
    if parts.len() > 1 {
        return parts.iter().map(|p| parse_one_duration(p)).sum();
    }
    parse_one_duration(&s)
}

/// One number and unit: `30s`, `2.5hr`.
fn parse_one_duration(s: &str) -> Option<i64> {
    let s = s.trim();
    let split = s.find(|c: char| !(c.is_ascii_digit() || c == '.'))?;
    let (num, unit) = s.split_at(split);
    let n: f64 = num.parse().ok()?;
    let secs = match unit.trim() {
        "s" | "sec" | "secs" | "second" | "seconds" => 1.0,
        "m" | "min" | "mins" | "minute" | "minutes" => 60.0,
        "h" | "hr" | "hrs" | "hour" | "hours" => 3600.0,
        "d" | "day" | "days" => 86400.0,
        "w" | "wk" | "wks" | "week" | "weeks" => 7.0 * 86400.0,
        "mo" | "month" | "months" => 30.0 * 86400.0,
        "y" | "yr" | "yrs" | "year" | "years" => 365.0 * 86400.0,
        _ => return None,
    };
    Some((n * secs) as i64)
}

/// `2024-01-31` or `2024-01-31 14:30[:00]` (local time) → seconds since the epoch.
pub fn parse_date(s: &str) -> Option<i64> {
    let s = s.trim().replace('T', " ");
    let (d, t) = s.split_once(' ').unwrap_or((&s, "00:00:00"));
    let dp: Vec<i64> = d.split('-').map(|x| x.parse().ok()).collect::<Option<_>>()?;
    let tp: Vec<i64> = t.split(':').map(|x| x.parse().ok()).collect::<Option<_>>()?;
    if dp.len() != 3 || tp.is_empty() || tp.len() > 3 {
        return None;
    }
    let days = days_from_civil(dp[0], dp[1], dp[2]);
    let local = days * 86400 + tp[0] * 3600 + tp.get(1).unwrap_or(&0) * 60 + tp.get(2).unwrap_or(&0);
    Some(local - sys::utc_offset(local))
}

fn select(args: &[String], input: Value, keep: bool) -> Res<Value> {
    let name = if keep { "select" } else { "reject" };
    if args.is_empty() {
        return Err(format!("usage: {name} <column>..., e.g. {name} name size"));
    }
    if is_plain_text(&input) {
        return Err(plain_text_has_no(&args[0], &input, ""));
    }
    let cols = column_names(&input);
    // an empty table (nothing matched earlier) has no columns to check
    let empty = matches!(&input, Value::Nothing) || matches!(&input, Value::List(l) if l.is_empty());
    if let Some(a) = args.iter().find(|a| !cols.contains(a))
        && !empty
    {
        return Err(no_column(a, &cols));
    }
    let pick = |r: Vec<(String, Value)>| -> Vec<(String, Value)> {
        if keep {
            args.iter().map(|a| (a.clone(), field(&r, a).cloned().unwrap_or(Value::Nothing))).collect()
        } else {
            r.into_iter().filter(|(k, _)| !args.contains(k)).collect()
        }
    };
    match input {
        Value::Record(r) => Ok(Value::Record(pick(r))),
        v => Ok(Value::List(
            as_list(v)?
                .into_iter()
                .map(|row| if let Value::Record(r) = row { Value::Record(pick(r)) } else { row })
                .collect(),
        )),
    }
}

/// Orders values: numbers and sizes numerically, text case-insensitively, empty last.
pub fn cmp_values(a: &Value, b: &Value) -> Ordering {
    use Value::*;
    match (a, b) {
        (Int(x), Int(y)) => x.cmp(y),
        (Float(x), Float(y)) => x.partial_cmp(y).unwrap_or(Ordering::Equal),
        (Int(x), Float(y)) => (*x as f64).partial_cmp(y).unwrap_or(Ordering::Equal),
        (Float(x), Int(y)) => x.partial_cmp(&(*y as f64)).unwrap_or(Ordering::Equal),
        (Size(x), Size(y)) => x.cmp(y),
        (Date(x), Date(y)) => x.cmp(y),
        (Duration(x), Duration(y)) => x.cmp(y),
        (Bool(x), Bool(y)) => x.cmp(y),
        (Str(x), Str(y)) => x.to_lowercase().cmp(&y.to_lowercase()).then_with(|| x.cmp(y)),
        (Nothing, Nothing) => Ordering::Equal,
        (Nothing, _) => Ordering::Greater,
        (_, Nothing) => Ordering::Less,
        _ => to_json(a).cmp(&to_json(b)),
    }
}

fn sort_by(args: &[String], input: Value) -> Res<Value> {
    let reverse = args.iter().any(|a| a == "-r" || a == "--reverse");
    let col = args.iter().find(|a| !a.starts_with('-') && *a != "it");
    if let Some(c) = col
        && is_plain_text(&input)
    {
        return Err(plain_text_has_no(c, &input, "use sort-by with no column to sort the lines"));
    }
    let mut rows = as_list(input)?;
    if let Some(c) = col {
        let names = column_names(&Value::List(rows.clone()));
        if !names.contains(c) && !rows.is_empty() {
            return Err(no_column(c, &names));
        }
        let key = |v: &Value| {
            if let Value::Record(r) = v { field(r, c).cloned().unwrap_or(Value::Nothing) } else { Value::Nothing }
        };
        rows.sort_by(|a, b| sort_order(&key(a), &key(b), reverse));
    } else {
        rows.sort_by(|a, b| sort_order(a, b, reverse));
    }
    Ok(Value::List(rows))
}

/// The order for sort-by: smallest first (largest with -r), and empty values last
/// either way, so `history | sort-by duration -r` starts with the slowest command.
fn sort_order(a: &Value, b: &Value, reverse: bool) -> Ordering {
    match (a, b) {
        (Value::Nothing, _) | (_, Value::Nothing) => cmp_values(a, b),
        _ if reverse => cmp_values(b, a),
        _ => cmp_values(a, b),
    }
}

fn take(name: &str, args: &[String], input: Value) -> Res<Value> {
    let n: Option<usize> = match args.first() {
        Some(a) => Some(a.parse().map_err(|_| format!("not a number: {a}\nusage: {name} [n], e.g. {name} 5"))?),
        None => None,
    };
    let mut l = as_list(input)?;
    Ok(match (name, n) {
        ("skip", n) => Value::List(l.into_iter().skip(n.unwrap_or(1)).collect()),
        ("first", None) => l.into_iter().next().unwrap_or(Value::Nothing),
        ("last", None) => l.pop().unwrap_or(Value::Nothing),
        ("first", Some(n)) => Value::List(l.into_iter().take(n).collect()),
        (_, Some(n)) => Value::List(l.split_off(l.len().saturating_sub(n))),
        _ => unreachable!(),
    })
}

/// `get name` (a column of a table), `get 0` (a row), `get user.name` (nested).
fn get(v: &Value, path: &str) -> Res<Value> {
    let mut cur = v.clone();
    for seg in path.split('.') {
        cur = match cur {
            Value::Record(r) => field(&r, seg).cloned().ok_or_else(|| {
                let names: Vec<String> = r.iter().map(|(k, _)| k.clone()).collect();
                no_column(seg, &names).replacen("column", "field", 1).replace("(columns:", "(fields:")
            })?,
            Value::List(l) => {
                if let Ok(i) = seg.parse::<usize>() {
                    l.get(i).cloned().ok_or_else(|| format!("row {i} doesn't exist (there are {})", l.len()))?
                } else {
                    let names = column_names(&Value::List(l.clone()));
                    if l.is_empty() {
                        // nothing matched earlier: no rows, so no values either
                        return Ok(Value::List(l));
                    }
                    if names.is_empty() {
                        return Err(format!("no column '{seg}': this is a plain list, so use a row number like get 0"));
                    }
                    if !names.contains(&seg.to_string()) {
                        return Err(no_column(seg, &names));
                    }
                    Value::List(
                        l.into_iter()
                            .map(|row| match row {
                                Value::Record(r) => field(&r, seg).cloned().unwrap_or(Value::Nothing),
                                _ => Value::Nothing,
                            })
                            .collect(),
                    )
                }
            }
            Value::Str(s) => return get(&Value::List(lines(&s)), path),
            Value::Nothing => return Err(NO_INPUT.into()),
            other => return Err(format!("can't get '{seg}' from a {}", type_name(&other))),
        };
    }
    Ok(cur)
}

fn math(args: &[String], input: Value) -> Res<Value> {
    const USAGE: &str = "usage: math sum|avg|min|max   e.g. ls | get size | math sum";
    let op = args.first().map(String::as_str).unwrap_or("");
    if op.is_empty() {
        return Err(USAGE.into());
    }
    if !matches!(op, "sum" | "avg" | "min" | "max") {
        return Err(unknown_word("operation", op, &["sum", "avg", "min", "max"], USAGE));
    }
    // empty cells (like the duration of a command that is still running) are skipped
    let items: Vec<Value> = as_list(input)?
        .into_iter()
        .filter(|v| *v != Value::Nothing)
        .map(|v| match v {
            Value::Str(s) => s
                .trim()
                .parse::<i64>()
                .map(Value::Int)
                .or_else(|_| s.trim().parse::<f64>().map(Value::Float))
                .map_err(|_| format!("not a number: '{s}'")),
            Value::Int(_) | Value::Float(_) | Value::Size(_) | Value::Duration(_) => Ok(v),
            Value::Record(_) => {
                Err("math needs a list of numbers; pick a column first, e.g. get size | math sum".to_string())
            }
            other => Err(format!("can't do math on a {}", type_name(&other))),
        })
        .collect::<Res<_>>()?;
    if items.is_empty() {
        // the sum of nothing is 0; the average, smallest or largest of nothing is empty
        return Ok(if op == "sum" { Value::Int(0) } else { Value::Nothing });
    }
    match op {
        "min" => return Ok(items.into_iter().min_by(cmp_values).unwrap()),
        "max" => return Ok(items.into_iter().max_by(cmp_values).unwrap()),
        _ => {}
    }
    let n = items.len() as f64;
    let all_sizes = items.iter().all(|v| matches!(v, Value::Size(_)));
    let all_ints = items.iter().all(|v| matches!(v, Value::Int(_)));
    let all_durations = items.iter().all(|v| matches!(v, Value::Duration(_)));
    let total: f64 = items
        .iter()
        .map(|v| match v {
            Value::Int(i) => *i as f64,
            Value::Float(f) => *f,
            Value::Size(s) => *s as f64,
            Value::Duration(d) => *d as f64,
            _ => 0.0,
        })
        .sum();
    if all_durations {
        return Ok(Value::Duration(if op == "sum" { total as i64 } else { (total / n).round() as i64 }));
    }
    Ok(match (op, all_sizes, all_ints) {
        ("sum", true, _) => Value::Size(total as u64),
        ("avg", true, _) => Value::Size((total / n) as u64),
        ("sum", _, true) => Value::Int(items.iter().map(|v| if let Value::Int(i) = v { *i } else { 0 }).sum()),
        ("sum", _, _) => Value::Float(total),
        _ => Value::Float(total / n),
    })
}

/// `count-by [column]`: each distinct value of a column (or of a plain list) and how
/// many rows had it, most common first.
fn count_by(args: &[String], input: Value) -> Res<Value> {
    let col = match args {
        [] => None,
        [c] if c == "it" => None,
        [c] => Some(c.as_str()),
        _ => return Err("usage: count-by [column]   e.g. ps | count-by user, or cat log | count-by".into()),
    };
    let rows = as_list(input)?;
    if let Some(c) = col
        && !rows.is_empty()
    {
        let names = column_names(&Value::List(rows.clone()));
        if names.is_empty() {
            return Err(format!("no column '{c}': this is a plain list, so use count-by with no column"));
        }
        let first = c.split('.').next().unwrap_or(c);
        if !names.iter().any(|n| n == first) {
            return Err(no_column(c, &names));
        }
    }
    // (value, count), in order of first appearance; the key is the value's JSON
    let mut counts: Vec<(Value, i64)> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for row in &rows {
        let v = match col {
            Some(c) => get(row, c).unwrap_or(Value::Nothing),
            None => row.clone(),
        };
        let key = to_json(&v);
        match index.get(&key) {
            Some(&i) => counts[i].1 += 1,
            None => {
                index.insert(key, counts.len());
                counts.push((v, 1));
            }
        }
    }
    counts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| cmp_values(&a.0, &b.0)));
    let name = col.unwrap_or("value").to_string();
    // `count-by count` would give two columns called count
    let count = if name == "count" { "rows" } else { "count" };
    Ok(Value::List(
        counts
            .into_iter()
            .map(|(v, n)| Value::Record(vec![(name.clone(), v), (count.into(), Value::Int(n))]))
            .collect(),
    ))
}

/// Turns aligned text such as `df` or `ps aux` output into a table: the first line
/// gives the column names, and the last column takes the rest of each line.
fn detect_columns(text: &str) -> Value {
    let mut ls = text.lines().filter(|l| !l.trim().is_empty());
    let Some(header) = ls.next() else { return Value::List(vec![]) };
    let cols: Vec<String> = header.split_whitespace().map(str::to_string).collect();
    let rows = ls
        .map(|line| {
            let mut rest = line.trim_start();
            let mut rec = Vec::new();
            for (i, c) in cols.iter().enumerate() {
                let cell = if i + 1 == cols.len() {
                    let all = rest.trim_end();
                    rest = "";
                    all
                } else {
                    let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
                    let (w, r) = rest.split_at(end);
                    rest = r.trim_start();
                    w
                };
                rec.push((c.clone(), auto_type(cell)));
            }
            Value::Record(rec)
        })
        .collect();
    Value::List(rows)
}

/// Text cell → number if it looks like one.
fn auto_type(s: &str) -> Value {
    if let Ok(i) = s.parse::<i64>() {
        return Value::Int(i);
    }
    if s.contains('.')
        && let Ok(f) = s.parse::<f64>()
        && f.is_finite()
    {
        return Value::Float(f);
    }
    match s {
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        _ => Value::Str(s.to_string()),
    }
}

// ------------------------------------------------------------ sources

fn read_id_names(path: &str) -> HashMap<u32, String> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let mut f = l.split(':');
            let name = f.next()?;
            let id = f.nth(1)?.parse().ok()?;
            Some((id, name.to_string()))
        })
        .collect()
}

fn ls(args: &[String]) -> Res<Value> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let flags: String =
        args.iter().filter(|a| a.starts_with('-') && a.len() > 1).flat_map(|a| a[1..].chars()).collect();
    let all = flags.contains('a') || flags.contains('A');
    let long = flags.contains('l');
    let dir_itself = flags.contains('d');
    let mut paths: Vec<&str> =
        args.iter().filter(|a| !a.starts_with('-') || a.len() == 1).map(String::as_str).collect();
    if paths.is_empty() {
        paths.push(".");
    }
    let (users, groups) =
        if long { (read_id_names("/etc/passwd"), read_id_names("/etc/group")) } else { Default::default() };

    let entry = |name: String, path: &std::path::Path| -> Option<(Value, u64, i64)> {
        let md = std::fs::symlink_metadata(path).ok()?;
        let ft = md.file_type();
        let kind = if ft.is_dir() {
            "dir"
        } else if ft.is_symlink() {
            "symlink"
        } else if ft.is_fifo() {
            "pipe"
        } else if ft.is_socket() {
            "socket"
        } else if ft.is_block_device() || ft.is_char_device() {
            "device"
        } else {
            "file"
        };
        let mut rec = vec![
            ("name".to_string(), Value::Str(name)),
            ("type".to_string(), Value::Str(kind.into())),
            ("size".to_string(), Value::Size(md.len())),
            ("modified".to_string(), Value::Date(md.mtime())),
        ];
        if long {
            rec.push(("mode".into(), Value::Str(mode_string(md.mode()))));
            rec.push((
                "user".into(),
                Value::Str(users.get(&md.uid()).cloned().unwrap_or_else(|| md.uid().to_string())),
            ));
            rec.push((
                "group".into(),
                Value::Str(groups.get(&md.gid()).cloned().unwrap_or_else(|| md.gid().to_string())),
            ));
            if ft.is_symlink() {
                let t = std::fs::read_link(path).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
                rec.push(("target".into(), Value::Str(t)));
            }
        }
        Some((Value::Record(rec), md.len(), md.mtime()))
    };

    let mut rows: Vec<(Value, u64, i64, String)> = Vec::new();
    let mut errors = Vec::new();
    for p in &paths {
        let path = std::path::Path::new(p);
        let is_dir = std::fs::metadata(path).map(|m| m.is_dir()).unwrap_or(false);
        if is_dir && !dir_itself {
            let rd = match std::fs::read_dir(path) {
                Ok(rd) => rd,
                Err(e) => {
                    errors.push(format!("{p}: {}", e.kind().to_string().to_lowercase()));
                    continue;
                }
            };
            for e in rd.flatten() {
                let fname = e.file_name().to_string_lossy().into_owned();
                if !all && fname.starts_with('.') {
                    continue;
                }
                let shown =
                    if paths.len() == 1 { fname.clone() } else { format!("{}/{fname}", p.trim_end_matches('/')) };
                if let Some((v, size, t)) = entry(shown, &e.path()) {
                    rows.push((v, size, t, fname.to_lowercase()));
                }
            }
        } else {
            match entry(p.to_string(), path) {
                Some((v, size, t)) => rows.push((v, size, t, p.to_lowercase())),
                None => errors.push(format!("{p}: no such file or directory")),
            }
        }
    }
    if flags.contains('t') {
        rows.sort_by_key(|r| std::cmp::Reverse(r.2));
    } else if flags.contains('S') {
        rows.sort_by_key(|r| std::cmp::Reverse(r.1));
    } else {
        rows.sort_by(|a, b| a.3.cmp(&b.3));
    }
    if flags.contains('r') {
        rows.reverse();
    }
    for e in &errors {
        eprintln!("oxsh: ls: {e}");
    }
    if rows.is_empty() && !errors.is_empty() {
        return Err("nothing to list".into());
    }
    Ok(Value::List(rows.into_iter().map(|r| r.0).collect()))
}

fn mode_string(mode: u32) -> String {
    let mut s = String::new();
    for (i, c) in "rwxrwxrwx".chars().enumerate() {
        s.push(if mode & (1 << (8 - i)) != 0 { c } else { '-' });
    }
    s
}

/// The process ids in /proc.
fn pids() -> Res<Vec<i64>> {
    let rd = std::fs::read_dir("/proc").map_err(|e| format!("/proc: {e}"))?;
    Ok(rd.flatten().filter_map(|e| e.file_name().to_string_lossy().parse().ok()).collect())
}

/// The CPU time a process has used so far (user + system), in clock ticks.
fn cpu_ticks(stat_after_name: &[&str]) -> u64 {
    // fields 14 and 15 of /proc/[pid]/stat; the slice starts at field 3
    let f = |i: usize| stat_after_name.get(i).and_then(|x| x.parse::<u64>().ok()).unwrap_or(0);
    f(11) + f(12)
}

/// Reads /proc/[pid]/stat: the name and the fields after it.
fn read_stat(pid: i64) -> Option<(String, String)> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (open, close) = (stat.find('(')?, stat.rfind(')')?);
    Some((stat[open + 1..close].to_string(), stat[close + 1..].to_string()))
}

fn ps() -> Res<Value> {
    let users = read_id_names("/etc/passwd");
    let ticks = sys::clock_ticks() as f64;
    // cpu: sample every process's CPU time twice, a short while apart
    let first: HashMap<i64, u64> = pids()?
        .into_iter()
        .filter_map(|pid| {
            let (_, rest) = read_stat(pid)?;
            Some((pid, cpu_ticks(&rest.split_whitespace().collect::<Vec<_>>())))
        })
        .collect();
    let start = std::time::Instant::now();
    std::thread::sleep(std::time::Duration::from_millis(200));
    let mut rows: Vec<(i64, Value)> = Vec::new();
    for pid in pids()? {
        let elapsed = start.elapsed().as_secs_f64();
        let dir = std::path::PathBuf::from(format!("/proc/{pid}"));
        let Some((name, rest)) = read_stat(pid) else { continue };
        let rest: Vec<&str> = rest.split_whitespace().collect();
        let used = cpu_ticks(&rest);
        let busy = used.saturating_sub(first.get(&pid).copied().unwrap_or(0)) as f64 / ticks;
        let cpu = (busy / elapsed * 1000.0).round() / 10.0;
        let state = match rest.first().copied().unwrap_or("?") {
            "R" => "running",
            "S" => "sleeping",
            "D" => "waiting",
            "Z" => "zombie",
            "T" => "stopped",
            "t" => "traced",
            "I" => "idle",
            other => other,
        };
        let ppid: i64 = rest.get(1).and_then(|p| p.parse().ok()).unwrap_or(0);
        let status = std::fs::read_to_string(dir.join("status")).unwrap_or_default();
        let line_val = |key: &str| status.lines().find_map(|l| l.strip_prefix(key)).map(str::trim).unwrap_or("");
        let uid: u32 = line_val("Uid:").split_whitespace().next().and_then(|u| u.parse().ok()).unwrap_or(0);
        let rss_kb: u64 = line_val("VmRSS:").split_whitespace().next().and_then(|k| k.parse().ok()).unwrap_or(0);
        let cmdline = std::fs::read(dir.join("cmdline")).unwrap_or_default();
        let command = if cmdline.is_empty() {
            format!("[{name}]")
        } else {
            String::from_utf8_lossy(&cmdline).trim_end_matches('\0').replace('\0', " ")
        };
        rows.push((
            pid,
            Value::Record(vec![
                ("pid".into(), Value::Int(pid)),
                ("ppid".into(), Value::Int(ppid)),
                ("name".into(), Value::Str(name)),
                ("status".into(), Value::Str(state.into())),
                ("user".into(), Value::Str(users.get(&uid).cloned().unwrap_or_else(|| uid.to_string()))),
                ("cpu".into(), Value::Float(cpu)),
                ("mem".into(), Value::Size(rss_kb * 1024)),
                ("time".into(), Value::Duration((used as f64 / ticks) as i64)),
                ("command".into(), Value::Str(command)),
            ]),
        ));
    }
    rows.sort_by_key(|r| r.0);
    Ok(Value::List(rows.into_iter().map(|r| r.1).collect()))
}

fn open(args: &[String]) -> Res<Value> {
    let raw = args.iter().any(|a| a == "--raw" || a == "-r");
    let Some(path) = args.iter().find(|a| !a.starts_with('-')) else { return Err("usage: open <file> [--raw]".into()) };
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {}", e.kind().to_string().to_lowercase()))?;
    let text = String::from_utf8(bytes).map_err(|_| format!("{path}: not a text file"))?;
    let ext = std::path::Path::new(path).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if raw {
        return Ok(Value::Str(text));
    }
    match ext.as_str() {
        "json" => parse_json(&text, false).map_err(|e| format!("{path}: {e}")),
        "csv" => parse_csv(&text, ','),
        "tsv" => parse_csv(&text, '\t'),
        _ => Ok(Value::Str(text)),
    }
}

/// `sys`: a record about this machine, read from /proc and /etc. Fields that can't
/// be read are left out instead of failing.
fn sys_info() -> Value {
    let read = |p: &str| std::fs::read_to_string(p).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let mut rec: Vec<(String, Value)> = Vec::new();
    let mut add = |k: &str, v: Option<Value>| {
        if let Some(v) = v {
            rec.push((k.to_string(), v));
        }
    };
    add("host", read("/proc/sys/kernel/hostname").map(Value::Str));
    let os = read("/etc/os-release").or_else(|| read("/usr/lib/os-release")).and_then(|t| {
        t.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=")).map(|v| v.trim().trim_matches(['"', '\'']).to_string())
    });
    add("os", os.map(Value::Str));
    add("kernel", read("/proc/sys/kernel/osrelease").map(Value::Str));
    let first_number = |t: String| t.split_whitespace().next().and_then(|x| x.parse::<f64>().ok());
    add("uptime", read("/proc/uptime").and_then(first_number).map(|u| Value::Duration(u as i64)));
    let cpus = read("/proc/cpuinfo")
        .map(|t| t.lines().filter(|l| l.starts_with("processor")).count())
        .filter(|&n| n > 0)
        .or_else(|| std::thread::available_parallelism().ok().map(|n| n.get()));
    add("cpus", cpus.map(|n| Value::Int(n as i64)));
    add("load", read("/proc/loadavg").and_then(first_number).map(Value::Float));
    let meminfo = read("/proc/meminfo").unwrap_or_default();
    let kb = |key: &str| -> Option<u64> {
        meminfo.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix(':'))?.split_whitespace().next()?.parse().ok()
    };
    let size = |n: Option<u64>| n.map(|k| Value::Size(k * 1024));
    let (total, avail) = (kb("MemTotal"), kb("MemAvailable"));
    add("memory", size(total));
    add("memory_used", size(total.zip(avail).map(|(t, a)| t.saturating_sub(a))));
    add("memory_free", size(avail));
    if let Some(swap) = kb("SwapTotal").filter(|&s| s > 0) {
        add("swap", size(Some(swap)));
        add("swap_used", size(kb("SwapFree").map(|f| swap.saturating_sub(f))));
    }
    Value::Record(rec)
}

/// `du [paths...]`: how much space each path takes, counting everything inside.
/// With no paths: every entry of the current directory, hidden ones too.
fn du(args: &[String]) -> Res<Value> {
    let mut targets: Vec<(String, std::path::PathBuf)> = Vec::new();
    let mut skipped = 0u64;
    if args.is_empty() {
        let rd = std::fs::read_dir(".").map_err(|e| format!("can't read this folder: {}", describe_err(&e)))?;
        for e in rd {
            match e {
                Ok(e) => targets.push((e.file_name().to_string_lossy().into_owned(), e.path())),
                Err(_) => skipped += 1,
            }
        }
        targets.sort_by_key(|t| t.0.to_lowercase());
    } else {
        targets = args.iter().map(|a| (a.clone(), std::path::PathBuf::from(a))).collect();
    }
    let mut rows = Vec::new();
    let mut missing = 0;
    for (name, path) in targets {
        let size = match std::fs::symlink_metadata(&path) {
            Ok(md) => tree_size(&path, &md, &mut skipped)?,
            Err(e) => {
                eprintln!("oxsh: du: {name}: {}", describe_err(&e));
                missing += 1;
                continue;
            }
        };
        rows.push(Value::Record(vec![("name".into(), Value::Str(name)), ("size".into(), Value::Size(size))]));
    }
    if skipped > 0 {
        let s = if skipped == 1 { "entry" } else { "entries" };
        eprintln!("oxsh: du: skipped {skipped} unreadable {s} (try sudo to include them)");
    }
    if rows.is_empty() && missing > 0 {
        return Err("nothing to measure".into());
    }
    Ok(Value::List(rows))
}

/// The total length of all files under `path` (or of `path` itself). Symlinks are
/// counted as links, never followed; a file with several hard links counts once.
/// Directories themselves count as 0, so totals don't depend on the file system.
fn tree_size(path: &std::path::Path, md: &std::fs::Metadata, skipped: &mut u64) -> Res<u64> {
    use std::os::unix::fs::MetadataExt;
    if !md.is_dir() {
        return Ok(md.len());
    }
    let mut seen = HashSet::new();
    let mut total = 0u64;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if sys::interrupted() {
            return Err("interrupted".into());
        }
        let Ok(rd) = std::fs::read_dir(&dir) else {
            *skipped += 1;
            continue;
        };
        for e in rd {
            // DirEntry::metadata doesn't follow symlinks
            let Ok(md) = e.as_ref().map_err(|_| ()).and_then(|e| e.metadata().map_err(|_| ())) else {
                *skipped += 1;
                continue;
            };
            if md.is_dir() {
                stack.push(e.map(|e| e.path()).unwrap_or_default());
            } else if md.nlink() < 2 || seen.insert((md.dev(), md.ino())) {
                total += md.len();
            }
        }
    }
    Ok(total)
}

/// An I/O error in plain words: "no such file or directory", "permission denied".
fn describe_err(e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::NotFound => "no such file or directory".into(),
        std::io::ErrorKind::PermissionDenied => "permission denied".into(),
        k => k.to_string().to_lowercase(),
    }
}

// ------------------------------------------------------------ columns, for completion

/// The columns of `ls`, and the ones `ls -l` adds (`target` only for symlinks).
const LS_COLUMNS: &[&str] = &["name", "type", "size", "modified"];
const LS_LONG_COLUMNS: &[&str] = &["mode", "user", "group", "target"];
const PS_COLUMNS: &[&str] = &["pid", "ppid", "name", "status", "user", "cpu", "mem", "time", "command"];

/// The columns that come out of a pipeline, worked out without running it (for Tab
/// completion). `stages` holds the words of each stage. None when that can't be known:
/// it doesn't start with a data source, or a stage like `get` or a normal program
/// changes the data in a way only running it would show.
pub fn columns_of(stages: &[Vec<String>]) -> Option<Vec<String>> {
    let (first, rest) = stages.split_first()?;
    let mut cols = source_columns(first)?;
    for stage in rest {
        cols = columns_after(stage, cols)?;
    }
    Some(cols)
}

/// The columns a data source gives: `ls`, `ls -l`, `ps`, `du`, `sys`, `history`, and
/// `open` on a CSV, TSV or JSON file (read from the file itself).
fn source_columns(argv: &[String]) -> Option<Vec<String>> {
    let (name, args) = argv.split_first()?;
    if !is_source(name) || !args_supported(name, args) {
        return None;
    }
    let owned = |l: &[&str]| l.iter().map(|c| c.to_string()).collect::<Vec<_>>();
    match name.as_str() {
        "ls" => {
            let long = args.iter().any(|a| a.starts_with('-') && a.contains('l'));
            Some(if long { owned(&[LS_COLUMNS, LS_LONG_COLUMNS].concat()) } else { owned(LS_COLUMNS) })
        }
        "ps" => Some(owned(PS_COLUMNS)),
        "du" => Some(owned(&["name", "size"])),
        "sys" => Some(column_names(&sys_info())),
        "history" => Some(owned(crate::history::COLUMNS)),
        "open" => file_columns(args),
        _ => None,
    }
}

/// The columns after one more data command, given the columns coming in.
fn columns_after(argv: &[String], cols: Vec<String>) -> Option<Vec<String>> {
    let (name, args) = argv.split_first()?;
    match name.as_str() {
        "where" | "sort-by" | "reverse" | "first" | "last" | "skip" | "uniq" => Some(cols),
        "select" => Some(args.to_vec()),
        "reject" => Some(cols.into_iter().filter(|c| !args.contains(c)).collect()),
        "count-by" => {
            let col = match args {
                [] => "value",
                [c] if c == "it" => "value",
                [c] => c.as_str(),
                _ => return None,
            };
            let count = if col == "count" { "rows" } else { "count" };
            Some(vec![col.to_string(), count.to_string()])
        }
        _ => None,
    }
}

/// `open file.csv`: the column names in the file's first line, or a JSON file's
/// top-level keys (of the object, or of the objects in its list).
fn file_columns(args: &[String]) -> Option<Vec<String>> {
    if args.iter().any(|a| a == "--raw" || a == "-r") {
        return None;
    }
    let path = std::path::Path::new(args.iter().find(|a| !a.starts_with('-'))?);
    let ext = path.extension()?.to_string_lossy().to_lowercase();
    // only regular files: reading a named pipe would wait forever
    let meta = std::fs::metadata(path).ok().filter(|m| m.is_file())?;
    let cols = match ext.as_str() {
        "csv" | "tsv" => {
            // the header is near the start: don't read a huge file to find it
            let mut head = Vec::new();
            std::fs::File::open(path).ok()?.take(64 * 1024).read_to_end(&mut head).ok()?;
            csv_header(&String::from_utf8_lossy(&head), if ext == "csv" { ',' } else { '\t' })
        }
        "json" if meta.len() <= 16 * 1024 * 1024 => {
            column_names(&parse_json(&std::fs::read_to_string(path).ok()?, false).ok()?)
        }
        _ => return None,
    };
    (!cols.is_empty()).then_some(cols)
}

/// The column names in the first line of CSV or TSV text (a quoted name may go on over
/// several lines).
fn csv_header(text: &str, delim: char) -> Vec<String> {
    let mut header = String::new();
    for line in text.lines() {
        if header.is_empty() && line.trim().is_empty() {
            continue;
        }
        header.push_str(line);
        header.push('\n');
        if header.matches('"').count().is_multiple_of(2) {
            break;
        }
    }
    // the header twice: the second copy becomes a row, so the table has every column
    parse_csv(&header.repeat(2), delim).map(|v| column_names(&v)).unwrap_or_default()
}

// ------------------------------------------------------------ each

/// `each <command>`: runs a command once per row. `{column}` becomes that row's value
/// and `{}` the whole item. Several words are used as they are (values can't turn into
/// shell syntax); one quoted argument with spaces is shell code, with every value
/// quoted, so `each 'echo {name} | wc -c'` works too.
fn each(sh: &mut Shell, args: &[String], input: Value) -> i32 {
    match each_run(sh, args, input) {
        Ok(status) => status,
        Err(e) => {
            eprintln!("oxsh: each: {}", with_hint("each", e));
            1
        }
    }
}

fn each_run(sh: &mut Shell, args: &[String], input: Value) -> Res<i32> {
    const USAGE: &str = "usage: each <command>, with {column} where each row's value goes (or {} for plain lists)\n  e.g. ls | where size > 1gb | each rm {name}, or ls | get name | each echo {}";
    if args.is_empty() {
        return Err(USAGE.into());
    }
    let items = as_list(input)?;
    let wanted: Vec<String> = args.iter().flat_map(|a| placeholders(a)).collect();
    if wanted.is_empty() {
        return Err(format!("no {{column}} in the command, so every run would be the same\n{USAGE}"));
    }
    check_placeholders(&wanted, &items)?;
    let code = args.len() == 1 && args[0].contains(char::is_whitespace);
    let saved = (sh.data_out, sh.pipe_input);
    // the commands write to the screen (or wherever each's output goes), not to a data pipe
    (sh.data_out, sh.pipe_input) = (false, false);
    let catch = sh.interactive && sys::catch_interrupts();
    let mut failed = false;
    let mut status = 0;
    for item in &items {
        let src = if code {
            fill_code(&args[0], item)
        } else {
            args.iter().map(|a| shell_quote(&fill(a, item))).collect::<Vec<_>>().join(" ")
        };
        status = sh.run_source(&src, "each");
        failed |= status != 0;
        if status == 130 || sys::interrupted() || sh.flow != crate::shell::Flow::None {
            break;
        }
    }
    if catch {
        sys::stop_catching_interrupts();
    }
    (sh.data_out, sh.pipe_input) = saved;
    Ok(if status == 130 || sys::interrupted() { 130 } else { failed as i32 })
}

/// The placeholder names in a word: `rm {name}` → ["name"], `echo {}` → [""].
/// Braces around anything else (`{a,b}`, `{ x; }`) are left alone.
fn placeholders(word: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = word;
    while let Some((_, name, end)) = next_placeholder(rest) {
        out.push(name.to_string());
        rest = &rest[end..];
    }
    out
}

/// Finds the next `{name}` in `s`: where it starts, the name, and where it ends.
/// `${var}` is a shell variable, not a placeholder.
fn next_placeholder(s: &str) -> Option<(usize, &str, usize)> {
    let mut from = 0;
    while let Some(i) = s[from..].find('{').map(|i| i + from) {
        let close = s[i..].find('}').map(|c| c + i);
        if let Some(c) = close
            && !s[..i].ends_with('$')
            && s[i + 1..c].chars().all(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.'))
        {
            return Some((i, &s[i + 1..c], c + 1));
        }
        from = i + 1;
    }
    None
}

/// Fails, before anything runs, if a placeholder names a column that isn't there.
fn check_placeholders(wanted: &[String], items: &[Value]) -> Res<()> {
    let names = column_names(&Value::List(items.to_vec()));
    for w in wanted.iter().filter(|w| !w.is_empty() && *w != "it") {
        let first = w.split('.').next().unwrap_or(w);
        if names.is_empty() && !items.is_empty() {
            return Err(format!("no column '{w}': these are plain values, so use {{}} for each one"));
        }
        if !items.is_empty() && !names.iter().any(|n| n == first) {
            return Err(no_column(w, &names));
        }
        // a path into nested data (`{user.name}`) must at least work for the first row
        if w.contains('.')
            && let Some(row) = items.first()
            && get(row, w).is_err()
        {
            return Err(format!("can't find {{{w}}} in the first row (try {{{first}}} to see what's there)"));
        }
    }
    Ok(())
}

/// Replaces the placeholders in `word` with the item's values, as plain text (sizes in
/// bytes, durations in seconds).
fn fill(word: &str, item: &Value) -> String {
    let mut out = String::new();
    let mut rest = word;
    while let Some((start, name, end)) = next_placeholder(rest) {
        out.push_str(&rest[..start]);
        out.push_str(&placeholder_text(name, item));
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// Like [`fill`], for shell code: every value is quoted so that it stays one plain
/// word, whether the placeholder is bare, inside '…' or inside "…".
fn fill_code(code: &str, item: &Value) -> String {
    let mut out = String::new();
    let mut done = 0;
    while let Some((start, name, end)) = next_placeholder(&code[done..]) {
        let (start, end) = (done + start, done + end);
        out.push_str(&code[done..start]);
        let q = shell_quote(&placeholder_text(name, item));
        // close the surrounding quotes, add the quoted value, and open them again
        out.push_str(&match quote_context(&code[..start]) {
            Quoting::Single => format!("'{q}'"),
            Quoting::Double => format!("\"{q}\""),
            Quoting::None => q,
        });
        done = end;
    }
    out.push_str(&code[done..]);
    out
}

/// The value a placeholder stands for, as text: `{}` and `{it}` are the whole item.
fn placeholder_text(name: &str, item: &Value) -> String {
    let v = if name.is_empty() || name == "it" { item.clone() } else { get(item, name).unwrap_or(Value::Nothing) };
    cell_plain(&v)
}

/// What kind of quotes are open at the end of a piece of shell code.
#[derive(Debug, PartialEq)]
enum Quoting {
    None,
    Single,
    Double,
}

/// Follows the quotes, `$(…)` and backticks in `code` to see which quotes are still
/// open at its end (`echo "a $(b '` → single quotes).
fn quote_context(code: &str) -> Quoting {
    // open things, innermost last: '"' for double quotes, '(' for $(…), '`' for backticks
    let mut open: Vec<char> = Vec::new();
    let mut chars = code.chars().peekable();
    while let Some(c) = chars.next() {
        let in_double = open.last() == Some(&'"');
        match c {
            '\\' => {
                chars.next();
            }
            '\'' if !in_double => {
                if !chars.by_ref().any(|c| c == '\'') {
                    return Quoting::Single;
                }
            }
            '"' if in_double => {
                open.pop();
            }
            '"' => open.push('"'),
            '`' if open.last() == Some(&'`') => {
                open.pop();
            }
            '`' => open.push('`'),
            '$' if chars.peek() == Some(&'(') => {
                chars.next();
                open.push('(');
            }
            '(' if !in_double => open.push('('),
            ')' if open.last() == Some(&'(') => {
                open.pop();
            }
            _ => {}
        }
    }
    if open.last() == Some(&'"') { Quoting::Double } else { Quoting::None }
}

/// Quotes text so the shell reads it back as exactly one word: `it's` → `'it'\''s'`.
pub fn shell_quote(s: &str) -> String {
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "_-+:,./@%".contains(c)) {
        return s.to_string();
    }
    format!("'{}'", s.replace('\'', "'\\''"))
}

// ------------------------------------------------------------ JSON

pub fn to_json(v: &Value) -> String {
    let mut s = String::new();
    write_json(v, &mut s, None, 0, true);
    s
}

fn json_str(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Writes JSON. `typed` keeps sizes and dates as tagged objects (for pipes between
/// data commands); otherwise sizes become byte counts and dates ISO strings.
fn write_json(v: &Value, out: &mut String, indent: Option<usize>, depth: usize, typed: bool) {
    let nl = |out: &mut String, d: usize| {
        if let Some(n) = indent {
            out.push('\n');
            out.push_str(&" ".repeat(n * d));
        }
    };
    match v {
        Value::Nothing => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Int(i) => {
            let _ = write!(out, "{i}");
        }
        Value::Float(f) if f.is_finite() => {
            let _ = if f.fract() == 0.0 && f.abs() < 1e15 { write!(out, "{f:.1}") } else { write!(out, "{f}") };
        }
        Value::Float(_) => out.push_str("null"),
        Value::Size(n) if typed => {
            let _ = write!(out, "{{\"$size\":{n}}}");
        }
        Value::Size(n) => {
            let _ = write!(out, "{n}");
        }
        Value::Date(t) if typed => {
            let _ = write!(out, "{{\"$date\":{t}}}");
        }
        Value::Date(t) => json_str(&format_date(*t), out),
        Value::Duration(d) if typed => {
            let _ = write!(out, "{{\"$dur\":{d}}}");
        }
        Value::Duration(d) => {
            let _ = write!(out, "{d}");
        }
        Value::Str(s) => json_str(s, out),
        Value::List(l) => {
            if l.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push('[');
            for (i, x) in l.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                nl(out, depth + 1);
                write_json(x, out, indent, depth + 1, typed);
            }
            nl(out, depth);
            out.push(']');
        }
        Value::Record(r) => {
            if r.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push('{');
            for (i, (k, x)) in r.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                nl(out, depth + 1);
                json_str(k, out);
                out.push(':');
                if indent.is_some() {
                    out.push(' ');
                }
                write_json(x, out, indent, depth + 1, typed);
            }
            nl(out, depth);
            out.push('}');
        }
    }
}

struct Json<'a> {
    s: &'a [u8],
    i: usize,
    typed: bool,
}

pub fn parse_json(text: &str, typed: bool) -> Res<Value> {
    let mut p = Json { s: text.as_bytes(), i: 0, typed };
    p.ws();
    if p.i == p.s.len() {
        return Ok(Value::Nothing);
    }
    let v = p.value(0)?;
    p.ws();
    if p.i != p.s.len() {
        return Err(p.err("unexpected text after the JSON value"));
    }
    Ok(v)
}

impl Json<'_> {
    fn err(&self, msg: &str) -> String {
        let line = self.s[..self.i.min(self.s.len())].iter().filter(|&&b| b == b'\n').count() + 1;
        format!("invalid JSON (line {line}): {msg}")
    }

    fn ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }

    fn eat(&mut self, b: u8) -> Res<()> {
        self.ws();
        if self.s.get(self.i) == Some(&b) {
            self.i += 1;
            Ok(())
        } else {
            Err(self.err(&format!("expected '{}'", b as char)))
        }
    }

    fn value(&mut self, depth: usize) -> Res<Value> {
        if depth > 512 {
            return Err(self.err("nested too deeply"));
        }
        self.ws();
        match self.s.get(self.i) {
            None => Err(self.err("unexpected end")),
            Some(b'{') => {
                self.i += 1;
                let mut rec = Vec::new();
                self.ws();
                if self.s.get(self.i) == Some(&b'}') {
                    self.i += 1;
                    return Ok(Value::Record(rec));
                }
                loop {
                    self.ws();
                    let k = self.string()?;
                    self.eat(b':')?;
                    let v = self.value(depth + 1)?;
                    rec.push((k, v));
                    self.ws();
                    match self.s.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b'}') => {
                            self.i += 1;
                            break;
                        }
                        _ => return Err(self.err("expected ',' or '}'")),
                    }
                }
                if self.typed
                    && let [(k, Value::Int(n))] = rec.as_slice()
                {
                    match k.as_str() {
                        "$size" => return Ok(Value::Size(*n as u64)),
                        "$date" => return Ok(Value::Date(*n)),
                        "$dur" => return Ok(Value::Duration(*n)),
                        _ => {}
                    }
                }
                Ok(Value::Record(rec))
            }
            Some(b'[') => {
                self.i += 1;
                let mut l = Vec::new();
                self.ws();
                if self.s.get(self.i) == Some(&b']') {
                    self.i += 1;
                    return Ok(Value::List(l));
                }
                loop {
                    l.push(self.value(depth + 1)?);
                    self.ws();
                    match self.s.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b']') => {
                            self.i += 1;
                            break;
                        }
                        _ => return Err(self.err("expected ',' or ']'")),
                    }
                }
                Ok(Value::List(l))
            }
            Some(b'"') => Ok(Value::Str(self.string()?)),
            Some(b't') if self.s[self.i..].starts_with(b"true") => {
                self.i += 4;
                Ok(Value::Bool(true))
            }
            Some(b'f') if self.s[self.i..].starts_with(b"false") => {
                self.i += 5;
                Ok(Value::Bool(false))
            }
            Some(b'n') if self.s[self.i..].starts_with(b"null") => {
                self.i += 4;
                Ok(Value::Nothing)
            }
            Some(b'-' | b'0'..=b'9') => {
                let start = self.i;
                while self.i < self.s.len() && matches!(self.s[self.i], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')
                {
                    self.i += 1;
                }
                let t = std::str::from_utf8(&self.s[start..self.i]).unwrap();
                if let Ok(n) = t.parse::<i64>() {
                    Ok(Value::Int(n))
                } else {
                    t.parse::<f64>().map(Value::Float).map_err(|_| self.err(&format!("bad number '{t}'")))
                }
            }
            Some(_) => Err(self.err("unexpected character")),
        }
    }

    fn string(&mut self) -> Res<String> {
        if self.s.get(self.i) != Some(&b'"') {
            return Err(self.err("expected a string"));
        }
        self.i += 1;
        let mut out: Vec<u8> = Vec::new();
        loop {
            let Some(&b) = self.s.get(self.i) else { return Err(self.err("unclosed string")) };
            self.i += 1;
            match b {
                b'"' => break,
                b'\\' => {
                    let Some(&e) = self.s.get(self.i) else { return Err(self.err("unclosed string")) };
                    self.i += 1;
                    let c = match e {
                        b'n' => '\n',
                        b't' => '\t',
                        b'r' => '\r',
                        b'b' => '\x08',
                        b'f' => '\x0c',
                        b'/' => '/',
                        b'\\' => '\\',
                        b'"' => '"',
                        b'u' => {
                            let mut cp = self.hex4()?;
                            if (0xD800..0xDC00).contains(&cp) && self.s[self.i..].starts_with(b"\\u") {
                                self.i += 2;
                                let lo = self.hex4()?;
                                cp = 0x10000 + ((cp - 0xD800) << 10) + (lo.wrapping_sub(0xDC00) & 0x3ff);
                            }
                            char::from_u32(cp).unwrap_or('\u{fffd}')
                        }
                        _ => return Err(self.err("bad escape")),
                    };
                    let mut buf = [0; 4];
                    out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                }
                _ => out.push(b),
            }
        }
        String::from_utf8(out).map_err(|_| self.err("invalid UTF-8"))
    }

    fn hex4(&mut self) -> Res<u32> {
        let h = self.s.get(self.i..self.i + 4).ok_or_else(|| self.err("bad \\u escape"))?;
        self.i += 4;
        u32::from_str_radix(std::str::from_utf8(h).unwrap_or(""), 16).map_err(|_| self.err("bad \\u escape"))
    }
}

// ------------------------------------------------------------ CSV, TSV, Markdown

fn parse_csv(text: &str, delim: char) -> Res<Value> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut it = text.chars().peekable();
    let mut any = false;
    while let Some(c) = it.next() {
        any = true;
        if quoted {
            if c == '"' {
                if it.peek() == Some(&'"') {
                    it.next();
                    cell.push('"');
                } else {
                    quoted = false;
                }
            } else {
                cell.push(c);
            }
        } else if c == '"' && cell.is_empty() {
            quoted = true;
        } else if c == delim {
            row.push(std::mem::take(&mut cell));
        } else if c == '\n' || c == '\r' {
            if c == '\r' && it.peek() == Some(&'\n') {
                it.next();
            }
            row.push(std::mem::take(&mut cell));
            rows.push(std::mem::take(&mut row));
            any = false;
        } else {
            cell.push(c);
        }
    }
    if quoted {
        return Err("unclosed quote in CSV".into());
    }
    if any {
        row.push(cell);
        rows.push(row);
    }
    rows.retain(|r| !(r.len() == 1 && r[0].is_empty()));
    let mut it = rows.into_iter();
    let Some(header) = it.next() else { return Ok(Value::List(vec![])) };
    Ok(Value::List(
        it.map(|r| {
            Value::Record(
                header
                    .iter()
                    .enumerate()
                    .map(|(i, h)| (h.clone(), r.get(i).map(|c| auto_type(c)).unwrap_or(Value::Nothing)))
                    .collect(),
            )
        })
        .collect(),
    ))
}

/// Rows and columns of anything: a table, a list (one `value` column), a record (one row).
fn grid(v: &Value) -> (Vec<String>, Vec<Vec<Value>>) {
    match v {
        Value::List(l) if type_name(v) == "table" => {
            let cols = column_names(v);
            let rows = l
                .iter()
                .map(|r| {
                    let Value::Record(r) = r else { return vec![] };
                    cols.iter().map(|c| field(r, c).cloned().unwrap_or(Value::Nothing)).collect()
                })
                .collect();
            (cols, rows)
        }
        // no rows (nothing matched, or empty input): no columns either
        Value::List(l) if l.is_empty() => (vec![], vec![]),
        Value::List(l) => (vec!["value".into()], l.iter().map(|x| vec![x.clone()]).collect()),
        Value::Record(r) => {
            (r.iter().map(|(k, _)| k.clone()).collect(), vec![r.iter().map(|(_, x)| x.clone()).collect()])
        }
        Value::Nothing => (vec![], vec![]),
        other => (vec!["value".into()], vec![vec![other.clone()]]),
    }
}

fn to_csv(v: &Value, delim: char) -> String {
    let (cols, rows) = grid(v);
    let q = |s: &str| -> String {
        if delim == '\t' {
            s.replace(['\t', '\n'], " ")
        } else if s.contains([delim, '"', '\n', '\r']) {
            format!("\"{}\"", s.replace('"', "\"\""))
        } else {
            s.to_string()
        }
    };
    if cols.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    out.push_str(&cols.iter().map(|c| q(c)).collect::<Vec<_>>().join(&delim.to_string()));
    out.push('\n');
    for r in rows {
        out.push_str(&r.iter().map(|c| q(&cell_plain(c))).collect::<Vec<_>>().join(&delim.to_string()));
        out.push('\n');
    }
    out
}

fn to_md(v: &Value) -> String {
    let (cols, rows) = grid(v);
    if cols.is_empty() {
        return String::new();
    }
    let esc = |s: String| s.replace('|', "\\|").replace('\n', " ");
    let mut out = format!(
        "| {} |\n|{}|\n",
        cols.iter().map(|c| esc(c.clone())).collect::<Vec<_>>().join(" | "),
        vec!["---"; cols.len()].join("|")
    );
    for r in rows {
        let _ = writeln!(out, "| {} |", r.iter().map(|c| esc(cell_pretty(c))).collect::<Vec<_>>().join(" | "));
    }
    out
}

// ------------------------------------------------------------ dates

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// `2026-12-21 14:03:09` in local time.
pub fn format_date(t: i64) -> String {
    let local = t + sys::utc_offset(t);
    let (y, m, d) = civil_from_days(local.div_euclid(86400));
    let s = local.rem_euclid(86400);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

/// "3 hours ago", "in 2 days".
fn relative_date(t: i64, now: i64) -> String {
    let d = now - t;
    let a = d.abs();
    if a < 10 {
        return "now".into();
    }
    let (n, unit) = match a {
        a if a < 60 => (a, "sec"),
        a if a < 3600 => (a / 60, "min"),
        a if a < 86400 => (a / 3600, "hour"),
        a if a < 86400 * 7 => (a / 86400, "day"),
        a if a < 86400 * 30 => (a / (86400 * 7), "week"),
        a if a < 86400 * 365 => (a / (86400 * 30), "month"),
        a => (a / (86400 * 365), "year"),
    };
    let s = if n == 1 { "" } else { "s" };
    if d >= 0 { format!("{n} {unit}{s} ago") } else { format!("in {n} {unit}{s}") }
}

// ------------------------------------------------------------ display

/// "4.2 kB" (powers of 1000, like nu and most file managers).
pub fn human_size(n: u64) -> String {
    if n < 1000 {
        return format!("{n} B");
    }
    let mut x = n as f64;
    for unit in ["kB", "MB", "GB", "TB", "PB"] {
        x /= 1000.0;
        if x < 1000.0 {
            return format!("{x:.1} {unit}");
        }
    }
    format!("{x:.1} EB")
}

/// "45s", "3m 20s", "2h 5m", "3d 4h": the two biggest units, the second left out when 0.
pub fn human_duration(secs: i64) -> String {
    let sign = if secs < 0 { "-" } else { "" };
    let a = secs.unsigned_abs();
    let (big, big_unit, small, small_unit) = match a {
        a if a < 60 => return format!("{sign}{a}s"),
        a if a < 3600 => (a / 60, "m", a % 60, "s"),
        a if a < 86400 => (a / 3600, "h", a / 60 % 60, "m"),
        a => (a / 86400, "d", a / 3600 % 24, "h"),
    };
    if small == 0 { format!("{sign}{big}{big_unit}") } else { format!("{sign}{big}{big_unit} {small}{small_unit}") }
}

fn fmt_float(f: f64) -> String {
    if f.fract() == 0.0 && f.abs() < 1e15 {
        format!("{f:.1}")
    } else {
        let s = format!("{f:.4}");
        s.trim_end_matches('0').to_string()
    }
}

/// A value as plain text: sizes in bytes, dates as `YYYY-MM-DD HH:MM:SS`.
fn cell_plain(v: &Value) -> String {
    match v {
        Value::Nothing => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Int(i) => i.to_string(),
        Value::Float(f) => fmt_float(*f),
        Value::Size(n) => n.to_string(),
        Value::Date(t) => format_date(*t),
        Value::Duration(d) => d.to_string(),
        Value::Str(s) => s.clone(),
        // nested data as JSON, the way `to json` writes it (sizes in bytes, no tags)
        other => {
            let mut s = String::new();
            write_json(other, &mut s, None, 0, false);
            s
        }
    }
}

/// A value for humans: "4.2 kB", "3 hours ago", "[list 3 items]".
fn cell_pretty(v: &Value) -> String {
    match v {
        Value::Size(n) => human_size(*n),
        Value::Date(t) => relative_date(*t, now()),
        Value::Duration(d) => human_duration(*d),
        Value::List(l) => format!("[list {} item{}]", l.len(), if l.len() == 1 { "" } else { "s" }),
        Value::Record(r) => format!("{{record {} field{}}}", r.len(), if r.len() == 1 { "" } else { "s" }),
        Value::Str(s) => s.replace('\n', "↵").replace('\t', " "),
        other => cell_plain(other),
    }
}

/// Plain-text output, for files, pipes into normal programs and `$(...)`.
pub fn plain(v: &Value) -> String {
    let mut out = match v {
        Value::Nothing => return String::new(),
        Value::Str(s) => s.clone(),
        Value::List(l) if type_name(v) != "table" => l.iter().map(cell_plain).collect::<Vec<_>>().join("\n"),
        Value::List(_) | Value::Record(_) => {
            let (cols, rows) = grid(v);
            let rows: Vec<Vec<String>> =
                rows.iter().map(|r| r.iter().map(|c| cell_plain(c).replace('\n', " ")).collect()).collect();
            let is_record = matches!(v, Value::Record(_));
            if is_record {
                let w = cols.iter().map(|c| c.chars().count()).max().unwrap_or(0);
                cols.iter().zip(&rows[0]).map(|(k, x)| format!("{k:<w$}  {x}")).collect::<Vec<_>>().join("\n")
            } else {
                let mut widths: Vec<usize> = cols.iter().map(|c| c.chars().count()).collect();
                for r in &rows {
                    for (i, c) in r.iter().enumerate() {
                        widths[i] = widths[i].max(c.chars().count());
                    }
                }
                let line = |cells: &[String]| {
                    let mut s = String::new();
                    for (i, c) in cells.iter().enumerate() {
                        if i + 1 == cells.len() {
                            s.push_str(c);
                        } else {
                            let _ = write!(s, "{c:<w$}  ", w = widths[i]);
                        }
                    }
                    s.trim_end().to_string()
                };
                let mut lines = vec![line(&cols)];
                lines.extend(rows.iter().map(|r| line(r)));
                lines.join("\n")
            }
        }
        other => cell_plain(other),
    };
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

const BORDER: &str = "\x1b[90m";
const HEADER: &str = "\x1b[1;32m";
const RESET: &str = "\x1b[0m";

struct Cell {
    text: String,
    color: &'static str,
    right: bool,
}

fn cell_for(v: &Value, col: &str, row: Option<&[(String, Value)]>) -> Cell {
    let text = cell_pretty(v);
    let (color, right) = match v {
        Value::Size(_) => ("\x1b[36m", true),
        Value::Int(_) | Value::Float(_) => ("", true),
        Value::Date(_) => ("\x1b[35m", false),
        Value::Duration(_) => ("\x1b[33m", true),
        Value::Bool(_) => ("\x1b[96m", false),
        Value::List(_) | Value::Record(_) | Value::Nothing => ("\x1b[2m", false),
        Value::Str(_) if col == "name" => match row.and_then(|r| field(r, "type")) {
            Some(Value::Str(t)) if t == "dir" => ("\x1b[1;34m", false),
            Some(Value::Str(t)) if t == "symlink" => ("\x1b[36m", false),
            _ => ("", false),
        },
        _ => ("", false),
    };
    Cell { text, color, right }
}

fn truncate(s: &str, w: usize) -> String {
    if s.chars().count() <= w {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(w.saturating_sub(1)).collect();
        t.push('…');
        t
    }
}

/// Draws a table with rounded borders that fits in `width` columns: long columns are
/// shortened with "…" first, then columns that still don't fit are left out.
fn draw_table(header: Option<Vec<String>>, mut rows: Vec<Vec<Cell>>, width: usize) -> String {
    let ncols = header.as_ref().map(|h| h.len()).or_else(|| rows.first().map(|r| r.len())).unwrap_or(0);
    let mut header = header;
    let mut widths: Vec<usize> = (0..ncols)
        .map(|i| {
            let h = header.as_ref().map(|h| h[i].chars().count()).unwrap_or(0);
            rows.iter().map(|r| r[i].text.chars().count()).max().unwrap_or(0).max(h)
        })
        .collect();
    let total = |w: &[usize]| w.iter().map(|x| x + 3).sum::<usize>() + 1;
    // shrink the widest column (never the index) until it fits
    while total(&widths) > width {
        let (i, &w) = widths.iter().enumerate().skip(1).max_by_key(|(_, w)| **w).unwrap_or((0, &0));
        if w <= 12 {
            break;
        }
        widths[i] = w.saturating_sub(total(&widths) - width).max(12);
    }
    // still too wide: drop trailing columns and mark that with a … column
    let mut dropped = false;
    while widths.len() > 2 && total(&widths) > width {
        widths.pop();
        dropped = true;
    }
    if dropped {
        let keep = widths.len().saturating_sub(1).max(1);
        widths.truncate(keep);
        widths.push(1);
        for r in &mut rows {
            r.truncate(keep);
            r.push(Cell { text: "…".into(), color: "\x1b[2m", right: false });
        }
        if let Some(h) = &mut header {
            h.truncate(keep);
            h.push("…".into());
        }
    }
    let border = |l: &str, m: &str, r: &str| -> String {
        let segs: Vec<String> = widths.iter().map(|w| "─".repeat(w + 2)).collect();
        format!("{BORDER}{l}{}{r}{RESET}\n", segs.join(m))
    };
    let mut out = border("╭", "┬", "╮");
    if let Some(h) = &header {
        out.push_str(BORDER);
        out.push('│');
        for (i, t) in h.iter().enumerate() {
            let _ = write!(out, " {HEADER}{:<w$}{RESET} {BORDER}│", truncate(t, widths[i]), w = widths[i]);
        }
        out.push_str(RESET);
        out.push('\n');
        out.push_str(&border("├", "┼", "┤"));
    }
    for r in &rows {
        out.push_str(BORDER);
        out.push('│');
        out.push_str(RESET);
        for (i, c) in r.iter().enumerate() {
            let t = truncate(&c.text, widths[i]);
            let pad = widths[i] - t.chars().count();
            let (lp, rp) = if c.right { (pad, 0) } else { (0, pad) };
            let _ = write!(out, " {}{}{t}{RESET}{} {BORDER}│{RESET}", " ".repeat(lp), c.color, " ".repeat(rp));
        }
        out.push('\n');
    }
    out.push_str(&border("╰", "┴", "╯"));
    out
}

/// Output for a terminal: boxed tables like nu.
pub fn pretty(v: &Value, width: usize) -> String {
    let index = |i: usize| Cell { text: i.to_string(), color: HEADER, right: true };
    match v {
        Value::Nothing => String::new(),
        Value::Str(s) => {
            let mut s = s.clone();
            if !s.is_empty() && !s.ends_with('\n') {
                s.push('\n');
            }
            s
        }
        Value::List(l) if l.is_empty() => {
            format!("{BORDER}╭────────────╮\n│{RESET} empty list {BORDER}│\n╰────────────╯{RESET}\n")
        }
        Value::List(l) if type_name(v) == "table" => {
            let cols = column_names(v);
            let rows = l
                .iter()
                .enumerate()
                .map(|(i, r)| {
                    let Value::Record(r) = r else { unreachable!() };
                    let mut cells = vec![index(i)];
                    cells.extend(cols.iter().map(|c| cell_for(field(r, c).unwrap_or(&Value::Nothing), c, Some(r))));
                    cells
                })
                .collect();
            let mut header = vec!["#".to_string()];
            header.extend(cols);
            draw_table(Some(header), rows, width)
        }
        Value::List(l) => {
            let rows = l.iter().enumerate().map(|(i, x)| vec![index(i), cell_for(x, "", None)]).collect();
            draw_table(None, rows, width)
        }
        Value::Record(r) => {
            let rows = r
                .iter()
                .map(|(k, x)| vec![Cell { text: k.clone(), color: HEADER, right: false }, cell_for(x, k, Some(r))])
                .collect();
            draw_table(None, rows, width)
        }
        other => format!("{}\n", cell_pretty(other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(x: &str) -> Value {
        Value::Str(x.into())
    }

    fn table() -> Value {
        let row = |n: &str, size: u64, age: i64| {
            Value::Record(vec![
                ("name".into(), s(n)),
                ("size".into(), Value::Size(size)),
                ("modified".into(), Value::Date(now() - age)),
            ])
        };
        Value::List(vec![
            row("big.iso", 4_000_000_000, 86400 * 30),
            row("notes.txt", 1200, 60),
            row("a.rs", 300, 3600 * 5),
        ])
    }

    fn names(v: &Value) -> Vec<String> {
        match get(v, "name").unwrap() {
            Value::List(l) => l.iter().map(cell_plain).collect(),
            _ => panic!(),
        }
    }

    #[test]
    fn json_roundtrip() {
        let v = table();
        assert_eq!(parse_json(&to_json(&v), true).unwrap(), v);
        let text = r#"{"a": [1, 2.5, "x\n\u00e9\ud83d\ude00", true, null], "b": {}}"#;
        let v = parse_json(text, false).unwrap();
        assert_eq!(get(&v, "a.2").unwrap(), s("x\né😀"));
        assert_eq!(get(&v, "a.1").unwrap(), Value::Float(2.5));
        assert!(parse_json("{\"a\": }", false).is_err());
        assert!(parse_json("[1, 2", false).is_err());
    }

    #[test]
    fn where_filters() {
        let t = table();
        let w =
            |args: &[&str]| names(&where_(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>(), t.clone()).unwrap());
        assert_eq!(w(&["size", ">", "1kb"]), ["big.iso", "notes.txt"]);
        assert_eq!(w(&["size", "<=", "300"]), ["a.rs"]);
        assert_eq!(w(&["name", "=~", ".rs"]), ["a.rs"]);
        assert_eq!(w(&["name", "==", "notes.txt"]), ["notes.txt"]);
        assert_eq!(w(&["modified", "<", "1day"]), ["notes.txt", "a.rs"]);
        assert_eq!(w(&["modified", ">", "1wk"]), ["big.iso"]);
        assert!(where_(&["nope".into(), ">".into(), "1".into()], t.clone()).is_err());
        assert!(where_(&["size".into(), ">".into(), "huge".into()], t).is_err());
    }

    #[test]
    fn sorting_and_taking() {
        let t = table();
        assert_eq!(names(&sort_by(&["size".into()], t.clone()).unwrap()), ["a.rs", "notes.txt", "big.iso"]);
        assert_eq!(
            names(&sort_by(&["name".into(), "-r".into()], t.clone()).unwrap()),
            ["notes.txt", "big.iso", "a.rs"]
        );
        assert_eq!(names(&take("first", &["2".into()], t.clone()).unwrap()), ["big.iso", "notes.txt"]);
        assert_eq!(get(&take("last", &[], t.clone()).unwrap(), "name").unwrap(), s("a.rs"));
        assert_eq!(names(&take("skip", &["2".into()], t).unwrap()), ["a.rs"]);
    }

    #[test]
    fn text_becomes_lines() {
        assert_eq!(exec("length", &[], s("a\nb\nc\n")).unwrap(), Value::Int(3));
        assert_eq!(exec("uniq", &[], s("a\nb\na\n")).unwrap(), Value::List(vec![s("a"), s("b")]));
        assert_eq!(exec("math", &["sum".into()], s("1\n2\n3.5\n")).unwrap(), Value::Float(6.5));
        assert_eq!(exec("math", &["sum".into()], s("1\n2\n")).unwrap(), Value::Int(3));
    }

    #[test]
    fn math_skips_empty_cells() {
        let math = |op: &str, l: Vec<Value>| exec("math", &[op.into()], Value::List(l)).unwrap();
        // the duration of a command that is still running is empty
        let durations = vec![Value::Duration(3), Value::Nothing, Value::Duration(5)];
        assert_eq!(math("sum", durations.clone()), Value::Duration(8));
        assert_eq!(math("max", durations), Value::Duration(5));
        assert_eq!(math("sum", vec![]), Value::Int(0));
        assert_eq!(math("avg", vec![Value::Nothing]), Value::Nothing);
        assert_eq!(exec("math", &["sum".into()], input_value(b"").unwrap()).unwrap(), Value::Int(0));
    }

    #[test]
    fn csv_and_columns() {
        let v = parse_csv("name,age,note\nann,31,\"likes, commas\"\nbob,40,\"say \"\"hi\"\"\"\n", ',').unwrap();
        assert_eq!(get(&v, "0.age").unwrap(), Value::Int(31));
        assert_eq!(get(&v, "0.note").unwrap(), s("likes, commas"));
        assert_eq!(get(&v, "1.note").unwrap(), s("say \"hi\""));
        assert_eq!(parse_csv(&to_csv(&v, ','), ',').unwrap(), v);
        let d = detect_columns("Filesystem Size Used Mounted on\n/dev/sda1  100G 20G  /  \n");
        assert_eq!(get(&d, "0.Mounted").unwrap(), s("/"));
    }

    #[test]
    fn literals() {
        assert_eq!(parse_size("1.5kb"), Some(1500));
        assert_eq!(parse_size("2MiB"), Some(2 * 1024 * 1024));
        assert_eq!(parse_size("10"), Some(10));
        assert_eq!(parse_size("big"), None);
        assert_eq!(parse_duration("2day"), Some(172800));
        assert_eq!(parse_duration("90min"), Some(5400));
        assert_eq!(parse_duration("1h30m"), Some(5400));
        assert_eq!(parse_duration("3m 20s"), Some(200));
        assert_eq!(parse_duration("3d 4h"), Some(3 * 86400 + 4 * 3600));
        assert_eq!(parse_duration("3m x"), None);
        assert_eq!(human_size(999), "999 B");
        assert_eq!(human_size(4200), "4.2 kB");
        assert_eq!(civil_from_days(days_from_civil(2024, 2, 29)), (2024, 2, 29));
        assert_eq!(relative_date(1000, 1000 + 7200), "2 hours ago");
    }

    #[test]
    fn durations() {
        assert_eq!(human_duration(45), "45s");
        assert_eq!(human_duration(200), "3m 20s");
        assert_eq!(human_duration(120), "2m");
        assert_eq!(human_duration(7500), "2h 5m");
        assert_eq!(human_duration(86400 * 3 + 3600 * 4 + 59), "3d 4h");
        assert_eq!(human_duration(-90), "-1m 30s");
        let rec = Value::Record(vec![("name".into(), s("a")), ("up".into(), Value::Duration(5400))]);
        let t = Value::List(vec![rec.clone(), Value::Record(vec![("up".into(), Value::Duration(30))])]);
        assert_eq!(parse_json(&to_json(&t), true).unwrap(), t);
        assert_eq!(exec("to", &["json".into(), "-r".into()], rec).unwrap(), s("{\"name\":\"a\",\"up\":5400}\n"));
        let up = |op: &str, lit: &str| where_(&["up".into(), op.into(), lit.into()], t.clone()).unwrap();
        assert_eq!(up(">", "1hr"), Value::List(vec![t_row(&t, 0)]));
        assert_eq!(up("<", "60"), Value::List(vec![t_row(&t, 1)]));
        assert!(where_(&["up".into(), ">".into(), "soon".into()], t.clone()).is_err());
        let ups = get(&t, "up").unwrap();
        assert_eq!(math(&["sum".into()], ups.clone()).unwrap(), Value::Duration(5430));
        assert_eq!(math(&["avg".into()], ups.clone()).unwrap(), Value::Duration(2715));
        assert_eq!(math(&["max".into()], ups).unwrap(), Value::Duration(5400));
        assert_eq!(get(&sort_by(&["up".into()], t.clone()).unwrap(), "0.up").unwrap(), Value::Duration(30));
        assert_eq!(cell_plain(&Value::Duration(90)), "90");
    }

    fn t_row(t: &Value, i: usize) -> Value {
        get(t, &i.to_string()).unwrap()
    }

    #[test]
    fn counting() {
        let t = Value::List(
            ["ann", "bob", "ann", "cat", "bob", "ann"]
                .iter()
                .map(|u| Value::Record(vec![("user".into(), s(u)), ("n".into(), Value::Int(1))]))
                .collect(),
        );
        let c = count_by(&["user".into()], t.clone()).unwrap();
        assert_eq!(get(&c, "user").unwrap(), Value::List(vec![s("ann"), s("bob"), s("cat")]));
        assert_eq!(get(&c, "count").unwrap(), Value::List(vec![Value::Int(3), Value::Int(2), Value::Int(1)]));
        assert!(count_by(&["nope".into()], t).unwrap_err().contains("columns: user, n"));
        // ties are sorted by value; text counts its lines
        let c = count_by(&[], s("b\na\nb\na\nc\n")).unwrap();
        assert_eq!(get(&c, "value").unwrap(), Value::List(vec![s("a"), s("b"), s("c")]));
        assert_eq!(count_by(&["it".into()], s("x\n")).unwrap(), count_by(&[], s("x\n")).unwrap());
        assert!(count_by(&["user".into()], s("x\n")).unwrap_err().contains("plain list"));
        let c = count_by(&["count".into()], count_by(&[], s("a\nb\n")).unwrap()).unwrap();
        assert_eq!(column_names(&c), ["count", "rows"]);
    }

    #[test]
    fn each_templates() {
        assert_eq!(placeholders("{name}-{age}.txt"), ["name", "age"]);
        assert_eq!(placeholders("{}"), [""]);
        assert!(placeholders("{a,b} { x; } ${HOME}x").is_empty());
        let row = Value::Record(vec![("name".into(), s("it's a $x; y")), ("size".into(), Value::Size(5))]);
        assert_eq!(fill("{name}:{size}", &row), "it's a $x; y:5");
        assert_eq!(fill_code("echo {name} {a,b}", &row), "echo 'it'\\''s a $x; y' {a,b}");
        assert_eq!(fill_code("${HOME}/{size}", &row), "${HOME}/5");
        // quotes around a placeholder are closed and reopened around the quoted value
        assert_eq!(fill_code("echo \"<{name}>\"", &row), "echo \"<\"'it'\\''s a $x; y'\">\"");
        assert_eq!(fill_code("echo '<{name}>'", &row), "echo '<''it'\\''s a $x; y''>'");
        assert_eq!(quote_context("echo \"$(basename "), Quoting::None);
        assert_eq!(quote_context("echo \"$(basename '"), Quoting::Single);
        assert_eq!(quote_context("echo \"a\\\" `x` "), Quoting::Double);
        assert_eq!(quote_context("echo 'a\"' \"b'"), Quoting::Double);
        assert_eq!(shell_quote("plain.txt"), "plain.txt");
        assert_eq!(shell_quote(""), "''");
        assert_eq!(shell_quote("a=b"), "'a=b'");
        assert!(check_placeholders(&["name".into()], std::slice::from_ref(&row)).is_ok());
        assert!(
            check_placeholders(&["nope".into()], std::slice::from_ref(&row)).unwrap_err().contains("columns: name")
        );
        assert!(check_placeholders(&["name".into()], &[s("x")]).unwrap_err().contains("use {}"));
        assert!(check_placeholders(&["".into()], &[s("x")]).is_ok());
    }

    #[test]
    fn du_counts_file_lengths() {
        let d = std::env::temp_dir().join(format!("oxsh-du-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("a/b")).unwrap();
        std::fs::write(d.join("a/b/f"), vec![0u8; 3000]).unwrap();
        std::fs::write(d.join("a/g"), "hello").unwrap();
        std::os::unix::fs::symlink("/usr", d.join("a/link")).unwrap();
        std::fs::hard_link(d.join("a/g"), d.join("a/g2")).unwrap();
        let mut skipped = 0;
        let md = std::fs::symlink_metadata(d.join("a")).unwrap();
        // 3000 + 5 (hard links count once) + 4 (the symlink itself, "/usr")
        assert_eq!(tree_size(&d.join("a"), &md, &mut skipped).unwrap(), 3009);
        assert_eq!(skipped, 0);
        assert!(args_supported("du", &["a".into(), "b c".into()]));
        assert!(!args_supported("du", &["-sh".into()]));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn sort_by_puts_empty_values_last() {
        let row = |n: &str, d: Value| Value::Record(vec![("name".into(), s(n)), ("duration".into(), d)]);
        let rows = Value::List(vec![
            row("old", Value::Nothing),
            row("quick", Value::Duration(1)),
            row("slow", Value::Duration(9)),
            row("running", Value::Nothing),
        ]);
        let sorted = |args: &[&str]| {
            names(&exec("sort-by", &args.iter().map(|a| a.to_string()).collect::<Vec<_>>(), rows.clone()).unwrap())
        };
        assert_eq!(sorted(&["duration"]), ["quick", "slow", "old", "running"]);
        assert_eq!(sorted(&["duration", "-r"]), ["slow", "quick", "old", "running"]);
    }

    #[test]
    fn empty_text_is_no_lines() {
        let empty = input_value(b"").unwrap();
        assert_eq!(exec("length", &[], empty.clone()).unwrap(), Value::Int(0));
        assert_eq!(exec("lines", &[], empty.clone()).unwrap(), Value::List(vec![]));
        assert_eq!(exec("count-by", &[], empty.clone()).unwrap(), Value::List(vec![]));
        assert_eq!(exec("where", &["a".into(), "==".into(), "b".into()], empty.clone()).unwrap(), Value::List(vec![]));
        assert_eq!(exec("to", &["csv".into()], empty).unwrap(), s(""));
        assert_eq!(input_value(b"a\n").unwrap(), s("a\n"));
        // nothing piped in at all is still an error
        assert!(exec("length", &[], Value::Nothing).unwrap_err().contains("no input"));
    }

    #[test]
    fn known_columns_match_the_real_ones() {
        let d = std::env::temp_dir().join(format!("oxsh-cols-test-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("f"), "").unwrap();
        let _ = std::os::unix::fs::symlink("f", d.join("l"));
        let dir = d.to_string_lossy().to_string();
        let words = |w: &[&str]| w.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        for args in [vec![dir.clone()], vec!["-l".to_string(), dir.clone()]] {
            let real = column_names(&ls(&args).unwrap());
            let mut argv = vec!["ls".to_string()];
            argv.extend(args);
            assert_eq!(columns_of(&[argv]).unwrap(), real);
        }
        assert_eq!(columns_of(&[words(&["ps"])]).unwrap(), column_names(&ps().unwrap()));
        assert_eq!(columns_of(&[words(&["du"])]).unwrap(), ["name", "size"]);
        // the commands after the source
        let after = |rest: &[&str]| columns_of(&[words(&["du"]), words(rest)]);
        assert_eq!(after(&["select", "size"]).unwrap(), ["size"]);
        assert_eq!(after(&["reject", "size"]).unwrap(), ["name"]);
        assert_eq!(after(&["count-by", "count"]).unwrap(), ["count", "rows"]);
        assert_eq!(after(&["count-by"]).unwrap(), ["value", "count"]);
        assert_eq!(after(&["sort-by", "size", "-r"]).unwrap(), ["name", "size"]);
        assert_eq!(after(&["get", "name"]), None);
        assert_eq!(columns_of(&[words(&["ps", "aux"])]), None);
        assert_eq!(columns_of(&[words(&["cat", "x"])]), None);
        // a CSV header, with a quoted name over two lines
        assert_eq!(csv_header("\nname,\"a\nb\",c\n1,2,3\n", ','), ["name", "a\nb", "c"]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn sys_has_the_basics() {
        let v = sys_info();
        assert!(matches!(get(&v, "kernel"), Ok(Value::Str(_))));
        assert!(matches!(get(&v, "uptime"), Ok(Value::Duration(_))));
        assert!(matches!(get(&v, "memory"), Ok(Value::Size(_))));
    }

    #[test]
    fn tables_fit_the_terminal() {
        let out = pretty(&table(), 40);
        for line in out.lines() {
            assert!(crate::editor::visible_width(line) <= 40, "{line}");
        }
        assert!(out.contains("big.iso"));
        let p = plain(&table());
        assert!(p.starts_with("name"));
        assert!(p.contains("4000000000"));
    }

    #[test]
    fn narrow_tables_with_many_columns_dont_panic() {
        // the widest column is shorter than the amount that doesn't fit
        let long = "x".repeat(20);
        let row = Value::Record((0..9).map(|i| (format!("column{i}"), s(&long))).collect());
        for width in [20, 40, 70, 100] {
            let out = pretty(&Value::List(vec![row.clone(), row.clone()]), width);
            assert!(out.lines().all(|l| crate::editor::visible_width(l) <= width.max(30)), "{out}");
        }
    }
}
