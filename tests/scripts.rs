//! End-to-end tests: run the real `oxsh` binary with `-c` and check its output.

use std::io::Write;
use std::process::{Command, Stdio};

struct Out {
    stdout: String,
    stderr: String,
    status: i32,
}

fn oxsh_in(dir: &std::path::Path, script: &str, stdin: &str) -> Out {
    let mut child = Command::new(env!("CARGO_BIN_EXE_oxsh"))
        .arg("-c")
        .arg(script)
        .current_dir(dir)
        .env("HOME", dir)
        // never touch the real history file (history -c clears it)
        .env_remove("OXSH_HISTFILE")
        .env_remove("XDG_DATA_HOME")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run oxsh");
    child.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
    let o = child.wait_with_output().unwrap();
    Out {
        stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
        status: o.status.code().unwrap_or(-1),
    }
}

fn tempdir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("oxsh-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn run(script: &str) -> Out {
    oxsh_in(&std::env::temp_dir(), script, "")
}

/// Asserts stdout (and a zero exit status).
fn check(script: &str, expected: &str) {
    let o = run(script);
    assert_eq!(o.stdout, expected, "script: {script}\nstderr: {}", o.stderr);
}

#[test]
fn echo_and_quoting() {
    check("echo hello world", "hello world\n");
    check("echo 'single  $quotes' \"double  $((1+1))\" back\\ slash", "single  $quotes double  2 back slash\n");
    check("echo -n no newline; echo", "no newline\n");
    check(r"echo -e 'a\tb'", "a\tb\n");
    check("echo a\\\nb", "ab\n");
}

#[test]
fn variables() {
    check("X=1; Y=\"$X two\"; echo $Y", "1 two\n");
    check("F='a  b'; printf '[%s]' $F; echo", "[a  b]\n"); // no word splitting of variables
    check(
        "echo ${UNSET_VAR:-default} ${#HOME}x",
        &format!("default {}x\n", std::env::temp_dir().to_string_lossy().len()),
    );
    check("A=outer; f() { local A=inner; echo $A; }; f; echo $A", "inner\nouter\n");
    check("export E=exported; sh -c 'echo $E'", "exported\n");
    check("P=prefix sh -c 'echo $P'; echo \"[$P]\"", "prefix\n[]\n");
    check("unset HOME; echo \"[$HOME]\"", "[]\n");
}

#[test]
fn positional_parameters() {
    let o = Command::new(env!("CARGO_BIN_EXE_oxsh"))
        .args(["-c", "echo $0 $# $1 \"$@\"", "name", "a", "b c"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&o.stdout), "name 2 a a b c\n");
    check("set -- x y z; shift; echo $@ $#", "y z 2\n");
    check("f() { for a in \"$@\"; do echo \"<$a>\"; done; }; f 1 '2 3'", "<1>\n<2 3>\n");
}

#[test]
fn pipelines_and_status() {
    check("echo abc | tr a-z A-Z | rev", "CBA\n");
    check("false; echo $?; true; echo $?", "1\n0\n");
    check("false | true; echo $?", "0\n");
    check("! false; echo $?", "0\n");
    check("true && echo yes || echo no; false && echo yes || echo no", "yes\nno\n");
    check("echo hi | while read line; do echo got $line; done", "got hi\n");
    check("yes | head -n 2", "y\ny\n"); // SIGPIPE must reach `yes`
}

#[test]
fn exit_status_of_the_shell() {
    assert_eq!(run("exit 3").status, 3);
    assert_eq!(run("false").status, 1);
    assert_eq!(run("exit").status, 0);
    assert_eq!(run("(exit 4); echo $?").stdout, "4\n");
    assert_eq!(run("f() { exit 5; }; f; echo unreachable").status, 5);
}

#[test]
fn control_flow() {
    check("if false; then echo a; elif true; then echo b; else echo c; fi", "b\n");
    check("for i in 1 2 3; do echo $i; done", "1\n2\n3\n");
    check("i=0; while [ $i -lt 3 ]; do i=$((i + 1)); done; echo $i", "3\n");
    check("i=0; until [ $i -ge 2 ]; do i=$((i+1)); echo $i; done", "1\n2\n");
    check("for i in 1 2 3 4; do if [ $i = 3 ]; then break; fi; echo $i; done", "1\n2\n");
    check("for i in 1 2 3; do if [ $i = 2 ]; then continue; fi; echo $i; done", "1\n3\n");
    check("for i in a b; do for j in 1 2; do [ $j = 2 ] && continue 2; echo $i$j; done; done", "a1\nb1\n");
    check("for i in a b; do for j in 1 2; do break 2; done; echo no; done; echo out", "out\n");
    check("case hello.rs in *.txt) echo text;; *.rs|*.c) echo code;; esac", "code\n");
    check("case x in y) echo y;; esac; echo $?", "0\n");
    check("case 'a*' in 'a*') echo literal;; a*) echo glob;; esac", "literal\n");
}

#[test]
fn functions() {
    check("greet() { echo \"hi $1\"; }; greet you", "hi you\n");
    check("function two { echo 2; }; two", "2\n");
    check("f() { return 7; }; f; echo $?", "7\n");
    check("f() { echo early; return; echo late; }; f", "early\n");
    check("fact() { if [ $1 -le 1 ]; then echo 1; else echo $(( $1 * $(fact $(($1 - 1))) )); fi; }; fact 5", "120\n");
    check("f() { echo out; echo err >&2; }; f 2>/dev/null", "out\n");
}

#[test]
fn command_substitution() {
    check("echo \"[$(echo hi)]\" [`echo back`]", "[hi] [back]\n");
    check("for w in $(echo a b c); do echo $w; done", "a\nb\nc\n");
    check("echo \"$(printf 'x\\n\\n\\n')\"", "x\n");
    check("x=$(false); echo $?", "1\n");
    check("echo $(echo $(echo nested))", "nested\n");
}

#[test]
fn arithmetic() {
    check("echo $((2 + 3 * 4)) $(( (2 + 3) * 4 )) $((10 / 3)) $((10 % 3)) $((2 ** 10))", "14 20 3 1 1024\n");
    check("n=5; echo $((n * 2)) $(($n - 1)) $((n > 3 ? 1 : 0))", "10 4 1\n");
    let o = run("echo $((1 / 0)); echo after");
    assert!(o.stderr.contains("division by zero"));
    assert_eq!(o.stdout, "after\n");
}

#[test]
fn redirections() {
    let d = tempdir("redir");
    let o = oxsh_in(&d, "echo one > f; echo two >> f; cat < f; cat f | wc -l", "");
    assert_eq!(o.stdout, "one\ntwo\n2\n");
    let o = oxsh_in(&d, "ls /nonexistent-oxsh 2> err; wc -l < err; echo ok 2>&1 >/dev/null", "");
    assert_eq!(o.stdout, "1\n");
    let o = oxsh_in(&d, "{ echo out; echo err >&2; } &> both; cat both", "");
    assert_eq!(o.stdout, "out\nerr\n");
    let o = oxsh_in(&d, "echo builtin > b.txt; cat b.txt; echo still on terminal", "");
    assert_eq!(o.stdout, "builtin\nstill on terminal\n");
    let o = oxsh_in(&d, "for i in 1 2; do echo $i; done > loop.txt; cat loop.txt", "");
    assert_eq!(o.stdout, "1\n2\n");
    let o = oxsh_in(&d, "cat < /nonexistent-oxsh; echo $?", "");
    assert!(o.stderr.contains("no such file"));
    assert_eq!(o.stdout, "1\n");
    let o = oxsh_in(&d, "exec > exec.txt; echo redirected; exec >&2; cat exec.txt >&2", "");
    assert_eq!(o.stdout, "");
    assert_eq!(o.stderr, "redirected\n");
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn here_documents() {
    check("cat <<EOF\nhello $((1+1))\n  indented\nEOF", "hello 2\n  indented\n");
    check("cat <<'EOF'\nno $expansion here\nEOF", "no $expansion here\n");
    check("cat <<-EOF\n\t\ttabs stripped\n\tEOF", "tabs stripped\n");
    check("read a b <<EOF\nfirst second third\nEOF\necho \"$a|$b\"", "first|second third\n");
}

#[test]
fn globbing() {
    let d = tempdir("glob");
    for f in ["a.rs", "b.rs", "c.txt", ".hidden.rs"] {
        std::fs::write(d.join(f), "").unwrap();
    }
    std::fs::create_dir_all(d.join("sub")).unwrap();
    std::fs::write(d.join("sub/d.rs"), "").unwrap();
    assert_eq!(oxsh_in(&d, "echo *.rs", "").stdout, "a.rs b.rs\n");
    assert_eq!(oxsh_in(&d, "echo **/*.rs", "").stdout, "a.rs b.rs sub/d.rs\n");
    assert_eq!(oxsh_in(&d, "echo ?.txt '*.rs' *.none", "").stdout, "c.txt *.rs *.none\n");
    assert_eq!(oxsh_in(&d, "echo ~/*.txt", "").stdout, format!("{}/c.txt\n", d.to_string_lossy()));
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn builtins() {
    check("cd /tmp && pwd; cd / ; cd - >/dev/null; pwd", "/tmp\n/tmp\n");
    check("alias hi='echo hello'; hi there", "hello there\n");
    check("alias ls='ls -d'; ls /", "/\n");
    check("type cd; type if", "cd is a shell builtin\nif is a shell keyword\n");
    check("eval 'X=5; echo $X'", "5\n");
    check(
        "echo 'echo sourced $1' > /tmp/oxsh-src-test; source /tmp/oxsh-src-test arg; rm /tmp/oxsh-src-test",
        "sourced arg\n",
    );
    check("command echo via-command", "via-command\n");
    let o = oxsh_in(
        &std::env::temp_dir(),
        "read -r line; echo \"<$line>\"; read rest; echo \"<$rest>\"",
        "first line\nsecond\n",
    );
    assert_eq!(o.stdout, "<first line>\n<second>\n");
}

#[test]
fn background_jobs() {
    check("sleep 0.2 & wait; echo done", "done\n");
    check("echo bg & wait $!; echo after", "bg\nafter\n");
    check("(sleep 0.1; echo late) & echo early; wait", "early\nlate\n");
}

#[test]
fn errors() {
    let o = run("nosuchcommand_oxsh");
    assert_eq!(o.status, 127);
    assert!(o.stderr.contains("unknown command: nosuchcommand_oxsh"));
    let o = run("ecoh hi");
    assert!(o.stderr.contains("did you mean 'echo'?"), "{}", o.stderr);
    let o = run("echo 'unclosed");
    assert_eq!(o.status, 2);
    assert!(o.stderr.contains("unclosed single quote"));
    let o = run("if true; then echo x; fi; fi");
    assert!(o.stderr.contains("unexpected 'fi'"));
    assert_eq!(o.stdout, "", "nothing runs when the script has a syntax error");
    let o = run("break");
    assert!(o.stderr.contains("not in a loop"));
}

#[test]
fn syntax_check_flag() {
    let o = Command::new(env!("CARGO_BIN_EXE_oxsh")).args(["-n", "-c", "if true; then"]).output().unwrap();
    assert_eq!(o.status.code(), Some(2));
    let o = Command::new(env!("CARGO_BIN_EXE_oxsh")).args(["-n", "-c", "echo fine"]).output().unwrap();
    assert_eq!(o.status.code(), Some(0));
    assert!(o.stdout.is_empty());
}

#[test]
fn scripts_from_files_and_stdin() {
    let d = tempdir("files");
    let script = d.join("s.oxsh");
    std::fs::write(&script, "#!/usr/bin/env oxsh\necho script $1\nexit 9\n").unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_oxsh")).arg(&script).arg("arg").output().unwrap();
    assert_eq!(String::from_utf8_lossy(&o.stdout), "script arg\n");
    assert_eq!(o.status.code(), Some(9));
    let mut child =
        Command::new(env!("CARGO_BIN_EXE_oxsh")).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(b"echo from stdin\n").unwrap();
    let o = child.wait_with_output().unwrap();
    assert_eq!(String::from_utf8_lossy(&o.stdout), "from stdin\n");
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn command_lookup() {
    check("command -v echo; command -v nosuch_oxsh || echo missing", "echo\nmissing\n");
    let o = run("command -v sh");
    assert!(o.stdout.trim_end().ends_with("/sh"), "{}", o.stdout);
}

#[test]
fn killing_jobs_in_scripts() {
    check("sleep 5 & kill %1; wait; echo $?", "143\n");
    check("sleep 5 & kill -s KILL $!; wait $!; echo $?", "137\n");
    let o = run("echo $((2 ** 63))");
    assert!(o.stderr.contains("too large"), "{}", o.stderr);
}

#[test]
fn data_tables() {
    let d = tempdir("data");
    std::fs::write(d.join("big.bin"), vec![0u8; 5000]).unwrap();
    std::fs::write(d.join("small.txt"), "hi").unwrap();
    std::fs::create_dir(d.join("sub")).unwrap();
    std::fs::write(d.join("people.csv"), "name,age,city\nann,31,Oslo\nbob,45,\"Paris, France\"\ncat,27,Oslo\n")
        .unwrap();
    let ox = |s: &str| oxsh_in(&d, s, "");
    // a data source piped into data commands, printed as text (stdout isn't a terminal)
    assert_eq!(ox("ls | where type == file | where size > 1kb | get name").stdout, "big.bin\n");
    assert_eq!(ox("ls | where type == dir | get name").stdout, "sub\n");
    assert_eq!(ox("ls | where type == file | sort-by size -r | first 2 | get name").stdout, "big.bin\npeople.csv\n");
    assert_eq!(ox("ls | where name =~ .txt | length").stdout, "1\n");
    assert_eq!(ox("ls | where modified < 1hr | length").stdout, "4\n");
    // ls straight into a normal program is the normal ls
    assert_eq!(ox("ls | grep -c .").stdout, "4\n");
    assert_eq!(ox("^ls sub | wc -l").stdout, "0\n");
    // open, select, sort, to
    assert_eq!(ox("open people.csv | where city == Oslo | get name").stdout, "ann\ncat\n");
    assert_eq!(ox("open people.csv | sort-by age | get 0.name").stdout, "cat\n");
    assert_eq!(ox("open people.csv | get age | math sum").stdout, "103\n");
    assert_eq!(
        ox("open people.csv | select name city | last | to json -r").stdout,
        "{\"name\":\"cat\",\"city\":\"Oslo\"}\n"
    );
    assert_eq!(
        ox("open people.csv | where age > 30 | to csv").stdout,
        "name,age,city\nann,31,Oslo\nbob,45,\"Paris, France\"\n"
    );
    assert_eq!(ox("open people.csv | to json | from json | get 1.city").stdout, "Paris, France\n");
    assert_eq!(ox("open people.csv | columns").stdout, "name\nage\ncity\n");
    // text from normal programs becomes lines
    assert_eq!(ox("printf '3\\n1\\n2\\n' | sort-by | first").stdout, "1\n");
    assert_eq!(ox("echo '{\"a\": {\"b\": [10, 20]}}' | from json | get a.b.1").stdout, "20\n");
    assert_eq!(ox("printf 'x y\\n1 2\\n' | detect columns | get 0.y").stdout, "2\n");
    // a > inside `where` compares; a later one still redirects
    assert_eq!(ox("ls | where size > 4500 > out.txt; cat out.txt | grep -c big").stdout, "1\n");
    // errors
    let o = ox("ls | where nope > 1");
    assert!(o.stderr.contains("no column 'nope'"), "{}", o.stderr);
    let o = ox("where size > 1");
    assert!(o.stderr.contains("no input"), "{}", o.stderr);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn ps_lists_this_process() {
    let o = run("ps | where pid == $$ | get name");
    assert_eq!(o.stdout, "oxsh\n", "{}", o.stderr);
}

#[test]
fn each_runs_a_command_per_row() {
    let d = tempdir("each");
    std::fs::write(d.join("people.csv"), "name,age\nann,31\nbob,45\n").unwrap();
    for name in ["it's here.txt", "x; touch pwned", "$HOME.txt", "plain.txt"] {
        std::fs::write(d.join(name), "").unwrap();
    }
    let ox = |s: &str| oxsh_in(&d, s, "");
    assert_eq!(ox("open people.csv | each echo {name} is {age}").stdout, "ann is 31\nbob is 45\n");
    assert_eq!(ox("open people.csv | get name | each echo hi {}").stdout, "hi ann\nhi bob\n");
    // one quoted argument is shell code, with the values quoted
    assert_eq!(ox("open people.csv | each 'echo {name} | tr a-z A-Z'").stdout, "ANN\nBOB\n");
    // odd file names stay one argument and never run as code
    let o = ox("ls | where name ends-with .txt | each printf '<%s>\\n' {name}");
    assert_eq!(o.stdout, "<$HOME.txt>\n<it's here.txt>\n<plain.txt>\n", "{}", o.stderr);
    let o = ox("ls | where name =~ touch | each 'echo {name}'");
    assert_eq!(o.stdout, "x; touch pwned\n", "{}", o.stderr);
    assert!(!d.join("pwned").exists());
    // the files can be acted on
    assert_eq!(ox("ls | where name =~ \"'\" | each rm {name}; ls | length").stdout, "4\n");
    // status: 1 if any run failed
    assert_eq!(ox("open people.csv | each test {name} = ann; echo $?").stdout, "1\n");
    assert_eq!(ox("open people.csv | each test {age} -gt 1; echo $?").stdout, "0\n");
    // in the shell process too (no pipe), with input from a file
    assert_eq!(ox("printf 'a\\nb\\n' > l.txt; each echo [{}] < l.txt").stdout, "[a]\n[b]\n");
    // mistakes are caught before anything runs
    let o = ox("open people.csv | each echo {nmae}");
    assert!(o.stderr.contains("no column 'nmae' - did you mean 'name'?"), "{}", o.stderr);
    assert_eq!(o.stdout, "");
    let o = ox("open people.csv | each echo hi");
    assert!(o.stderr.contains("no {column}"), "{}", o.stderr);
    // a path into nested data that doesn't exist is caught too
    let o = ox("open people.csv | each echo {name.first}");
    assert!(o.stderr.contains("can't find {name.first}"), "{}", o.stderr);
    assert_eq!(o.stdout, "");
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn each_quotes_values_inside_quotes_too() {
    let d = tempdir("each-quotes");
    for name in ["a$(touch pwned1)b", "c`touch pwned2`d", "e'f\"g"] {
        std::fs::write(d.join(name), "").unwrap();
    }
    let ox = |s: &str| oxsh_in(&d, s, "");
    let want = "<a$(touch pwned1)b>\n<c`touch pwned2`d>\n<e'f\"g>\n";
    // placeholders inside "…", inside '…', and inside "$(…)"
    let o = ox(r#"ls | each 'echo "<{name}>"'"#);
    assert_eq!(o.stdout, want, "{}", o.stderr);
    let o = ox(r#"ls | each "echo '<{name}>'""#);
    assert_eq!(o.stdout, want, "{}", o.stderr);
    let o = ox(r#"ls | each 'echo "$(printf "<%s>" {name})"'"#);
    assert_eq!(o.stdout, want, "{}", o.stderr);
    assert!(!d.join("pwned1").exists() && !d.join("pwned2").exists());
    // a whole row is plain JSON, without the internal type tags
    let o = ox("ls | first | select name size | each echo {}");
    assert_eq!(o.stdout, "{\"name\":\"a$(touch pwned1)b\",\"size\":0}\n", "{}", o.stderr);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn count_by_counts() {
    let d = tempdir("countby");
    std::fs::write(d.join("people.csv"), "name,city\nann,Oslo\nbob,Paris\ncat,Oslo\ndan,Rome\n").unwrap();
    let ox = |s: &str| oxsh_in(&d, s, "");
    assert_eq!(ox("open people.csv | count-by city").stdout, "city   count\nOslo   2\nParis  1\nRome   1\n");
    assert_eq!(ox("printf 'b\\na\\nb\\n' | count-by | get value").stdout, "b\na\n");
    assert_eq!(ox("open people.csv | count-by city | first | get count").stdout, "2\n");
    let o = ox("open people.csv | count-by town");
    assert!(o.stderr.contains("no column 'town'"), "{}", o.stderr);
    // counting a column called count doesn't give two columns with the same name
    assert_eq!(ox("open people.csv | count-by city | count-by count | columns").stdout, "count\nrows\n");
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn du_sizes() {
    let d = tempdir("du");
    std::fs::create_dir_all(d.join("dir/sub")).unwrap();
    std::fs::write(d.join("dir/sub/a"), vec![0u8; 3000]).unwrap();
    std::fs::write(d.join("dir/b"), vec![0u8; 500]).unwrap();
    std::fs::write(d.join(".hidden"), vec![0u8; 7]).unwrap();
    let ox = |s: &str| oxsh_in(&d, s, "");
    // with no paths: every entry here, hidden ones too
    assert_eq!(ox("du | to csv").stdout, "name,size\n.hidden,7\ndir,3500\n");
    assert_eq!(ox("du dir dir/b | get size").stdout, "3500\n500\n");
    assert_eq!(ox("du | where size > 1kb | get name").stdout, "dir\n");
    let o = ox("du nope dir | get name");
    assert_eq!(o.stdout, "dir\n");
    assert!(o.stderr.contains("nope: no such file or directory"), "{}", o.stderr);
    // options mean the normal du
    assert!(ox("du -s dir | to text").stdout.contains("dir"));
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn sys_and_ps_columns() {
    assert_eq!(run("sys | get kernel | describe").stdout, "string (1 lines)\n");
    assert_eq!(run("sys | get uptime | describe").stdout, "duration\n");
    assert_eq!(run("sys | where uptime > 0s | length").stdout, "1\n");
    // durations can be written the way tables show them
    assert_eq!(run("sys | where uptime > '0m 1s' | length").stdout, "1\n");
    assert_eq!(run("sys | where uptime > 1h1000d | length").stdout, "0\n");
    assert_eq!(run("ps | where pid == $$ | get 0.cpu | describe").stdout, "float\n");
    assert_eq!(run("ps | where pid == $$ | get 0.time | describe").stdout, "duration\n");
    assert_eq!(run("ps | where pid == $$ | where time < 1hr | length").stdout, "1\n");
}

#[test]
fn help_pages() {
    // the overview: groups, then the hint line
    let o = run("help");
    assert_eq!(o.status, 0);
    for group in ["Files", "Programs", "Tables: filter and shape", "Text and files", "Shell"] {
        assert!(o.stdout.contains(&format!("\n{group}\n")), "{group}: {}", o.stdout);
    }
    assert!(o.stdout.ends_with("help <command> shows examples, help keys shows keyboard shortcuts\n"));
    // a page: summary, usage, explanation, examples, see also; no colors without a terminal
    let o = run("help where");
    assert!(o.stdout.starts_with("where - keep the rows that match\n"), "{}", o.stdout);
    assert!(o.stdout.contains("Usage: where <column> <operator> <value>"));
    assert!(o.stdout.contains("ls | where size > 1mb"));
    assert!(o.stdout.contains("See also: select"));
    assert!(!o.stdout.contains('\x1b'));
    // builtins, keywords and topics
    assert!(run("help cd").stdout.starts_with("cd - "));
    assert!(run("help until").stdout.starts_with("while - "));
    assert!(run("help keys").stdout.contains("Ctrl+R"));
    assert!(run("help tables").stdout.contains("sort-by mem -r"));
    let o = run("XDG_CONFIG_HOME=/nowhere; help config");
    assert!(o.stdout.contains("alias ll="), "{}", o.stdout);
    assert!(o.stdout.contains("Your config file: /nowhere/oxsh/config.oxsh (it doesn't exist yet)"), "{}", o.stdout);
    // unknown names
    let o = run("help wher");
    assert_eq!(o.status, 1);
    assert!(o.stderr.contains("no help for 'wher' - did you mean 'where'?"), "{}", o.stderr);
    let o = run("help sh");
    assert!(o.stderr.contains("it's a program, not part of oxsh (try: sh --help or man sh)"), "{}", o.stderr);
}

#[test]
fn dash_dash_help_on_data_commands() {
    assert_eq!(run("where --help").stdout, run("help where").stdout);
    assert_eq!(run("sort-by --help").stdout, run("help sort-by").stdout);
    assert_eq!(run("echo x | get --help").stdout, run("help get").stdout);
    // ls is also a normal program: its --help is the program's own
    let o = run("ls --help");
    assert!(!o.stdout.starts_with("ls - list files as a table"), "{}", o.stdout);
}

#[test]
fn errors_that_teach() {
    let d = tempdir("teach");
    std::fs::write(d.join("people.csv"), "name,size\nann,31\nbob,45\n").unwrap();
    let ox = |s: &str| oxsh_in(&d, s, "").stderr;
    // usage errors point at the help page
    assert!(ox("open people.csv | where size").ends_with("(try: help where)\n"), "{}", ox("where"));
    assert!(ox("open people.csv | select").contains("(try: help select)"));
    assert!(ox("open people.csv | first x").contains("(try: help first)"));
    // misspelled columns
    for cmd in ["where sise > 1", "select sise", "reject sise", "sort-by sise", "get sise", "count-by sise"] {
        let e = ox(&format!("open people.csv | {cmd}"));
        assert!(e.contains("no column 'sise' - did you mean 'size'?"), "{cmd}: {e}");
    }
    assert!(ox("open people.csv | each echo {sise}").contains("did you mean 'size'?"));
    assert!(ox("open people.csv | get 0.nmae").contains("no field 'nmae' - did you mean 'name'?"));
    // nothing close: the list of columns
    assert!(ox("open people.csv | where xyz == 1").contains("(columns: name, size)"));
    // misspelled sub-words
    assert!(ox("open people.csv | to jsno").contains("unknown format 'jsno' - did you mean 'json'?"));
    assert!(ox("echo 1 | from jsno").contains("unknown format 'jsno' - did you mean 'json'?"));
    assert!(ox("echo 1 | math summ").contains("unknown operation 'summ' - did you mean 'sum'?"));
    assert!(ox("echo a | detect colums").contains("did you mean 'columns'?"));
    assert!(ox("open people.csv | where size =! 1").contains("unknown operator '=!'"));
    // plain text has no columns
    for cmd in ["where name == ann", "sort-by name", "select name"] {
        let e = ox(&format!("cat people.csv | {cmd}"));
        assert!(e.contains("the input is plain text"), "{cmd}: {e}");
        assert!(e.contains("detect columns, from csv or from json"), "{cmd}: {e}");
    }
    assert_eq!(oxsh_in(&d, "cat people.csv | where it =~ ann", "").stdout, "ann,31\n");
    // an empty table is fine to select, sort and get from
    assert_eq!(
        oxsh_in(&d, "open people.csv | where size > 100 | select name | sort-by name | get name", "").stdout,
        ""
    );
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn no_welcome_in_scripts() {
    let d = tempdir("welcome");
    let o = Command::new(env!("CARGO_BIN_EXE_oxsh"))
        .args(["-c", "echo hi"])
        .env("HOME", &d)
        .env("XDG_DATA_HOME", d.join("data"))
        .env_remove("OXSH_HISTFILE")
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&o.stdout), "hi\n");
    assert!(!d.join("data/oxsh/welcomed").exists());
    std::fs::remove_dir_all(&d).unwrap();
}

/// Starts an interactive oxsh (-i, commands on stdin) with its home in `home`.
fn interactive_in(home: &std::path::Path, stdin: &str) -> String {
    let mut child = Command::new(env!("CARGO_BIN_EXE_oxsh"))
        .arg("-i")
        .current_dir(home)
        .env("HOME", home)
        .env_remove("OXSH_HISTFILE")
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run oxsh");
    child.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
    String::from_utf8_lossy(&child.wait_with_output().unwrap().stdout).into_owned()
}

#[test]
fn welcome_only_the_first_time() {
    let d = tempdir("welcome-once");
    assert!(interactive_in(&d, "exit\n").contains("Welcome to oxsh!"));
    assert!(d.join(".local/share/oxsh/welcomed").exists());
    assert!(!interactive_in(&d, "exit\n").contains("Welcome to oxsh!"));
    // the marker follows OXSH_HISTFILE's folder; a history of /dev/null means "save nothing"
    let o = Command::new(env!("CARGO_BIN_EXE_oxsh"))
        .arg("-i")
        .env("HOME", &d)
        .env("OXSH_HISTFILE", "/dev/null")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!String::from_utf8_lossy(&o.stdout).contains("Welcome to oxsh!"));
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn plain_lists_are_not_called_text() {
    let e = run("echo '[\"a\", \"b\"]' | from json | where name == a").stderr;
    assert!(e.contains("no column 'name': the input is a plain list, not a table"), "{e}");
    let e = run("printf 'a\\nb\\n' | where name == a").stderr;
    assert!(e.contains("the input is plain text (lines), not a table"), "{e}");
}

#[test]
fn history_is_data() {
    let d = tempdir("history-data");
    let file = d.join(".local/share/oxsh/history");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    // two lines from before v0.5.0 and one with timestamps from long ago
    std::fs::write(&file, "old one\necho a\\nb\n\\@1000000000 5 3 slow thing\n").unwrap();
    let script = "echo hi\nfalse\nhistory | get command > commands.txt\nhistory | where status == 1 | get command > failed.txt\nhistory | where duration > 2s | select command duration status | to csv > slow.csv\nhistory > plain.txt\nhistory | where when < 1day | count-by status | to csv > counts.csv\nhistory | last 2 | get command > last.txt\nhistory | sort-by duration -r | first | get command > slowest.txt\nhistory | get duration | math sum > total.txt\nexit\n";
    interactive_in(&d, script);
    let read = |name: &str| std::fs::read_to_string(d.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
    assert_eq!(
        read("commands.txt"),
        "old one\necho a\nb\nslow thing\necho hi\nfalse\nhistory | get command > commands.txt\n"
    );
    assert_eq!(read("failed.txt"), "false\n");
    assert_eq!(read("slow.csv"), "command,duration,status\nslow thing,5,3\n");
    // into a file, history is the numbered text it always was
    assert!(read("plain.txt").starts_with("1  old one\n2  echo a\n        b\n3  slow thing\n4  echo hi\n"));
    // today's commands by status: the one running now has none yet
    assert_eq!(read("counts.csv"), "status,count\n0,5\n1,1\n,1\n");
    assert_eq!(
        read("last.txt"),
        "history | where when < 1day | count-by status | to csv > counts.csv\nhistory | last 2 | get command > last.txt\n"
    );
    // empty durations (old entries, the command running now) sort last and add nothing
    assert_eq!(read("slowest.txt"), "slow thing\n");
    assert_eq!(read("total.txt"), "5\n");
    // the file keeps the old lines as they were and adds when, how long and the status
    let saved = read(".local/share/oxsh/history");
    assert!(saved.starts_with("old one\necho a\\nb\n\\@1000000000 5 3 slow thing\n\\@"), "{saved}");
    assert!(saved.contains(" 0 1 false\n"), "{saved}");
    assert!(saved.ends_with(" exit\n"), "{saved}");
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn history_keeps_commands_that_never_finish() {
    let d = tempdir("history-exec");
    // `exec true` replaces the shell, so it never comes back to finish the entry
    interactive_in(&d, "echo one\nexec true\n");
    let saved = std::fs::read_to_string(d.join(".local/share/oxsh/history")).unwrap();
    assert!(saved.contains(" - - echo one\n") && saved.contains(" 0 0 echo one\n"), "{saved}");
    assert!(saved.ends_with(" - - exec true\n"), "{saved}");
    // the next shell has both, each once, and exec true has no duration or status
    let script = "history | first 2 | select command duration status | to csv > h.csv\nexit\n";
    interactive_in(&d, script);
    let h = std::fs::read_to_string(d.join("h.csv")).unwrap();
    assert_eq!(h, "command,duration,status\necho one,0,0\nexec true,,\n");
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn history_in_scripts() {
    // scripts have no history, but history still is data into data commands and text elsewhere
    check("history | length", "0\n");
    check("history | wc -l", "0\n");
    let o = run("history -x");
    assert_eq!(o.status, 2);
    assert!(o.stderr.contains("history: unknown option: -x"), "{}", o.stderr);
    assert_eq!(run("history --help").stdout, run("help history").stdout);
    // -c empties the history file (here one in a test folder)
    let d = tempdir("history-clear");
    let file = d.join(".local/share/oxsh/history");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "secret\n").unwrap();
    assert_eq!(oxsh_in(&d, "history -c; echo $?", "").stdout, "0\n");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "");
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn assignments_before_builtins_and_data_commands() {
    check("X=1 eval 'echo $X'; echo \"[$X]\"", "1\n[]\n");
    check("Y=old; Y=new eval 'echo $Y'; echo $Y", "new\nold\n");
    // exported for the programs the builtin starts, then gone again
    check("Z=1 eval 'sh -c \"echo \\$Z\"'; sh -c 'echo \"[$Z]\"'", "1\n[]\n");
    check("printf 'a\\nb\\n' | G=hi each 'echo $G {}'", "hi a\nhi b\n");
    let d = tempdir("temp-env");
    std::fs::write(d.join("l.txt"), "x\n").unwrap();
    assert_eq!(oxsh_in(&d, "G=hey each 'echo $G {}' < l.txt; echo \"[$G]\"", "").stdout, "hey x\n[]\n");
    std::fs::remove_dir_all(&d).unwrap();
    let o = run("XDG_CONFIG_HOME=/elsewhere help config");
    assert!(o.stdout.contains("Your config file: /elsewhere/oxsh/config.oxsh"), "{}", o.stdout);
}

#[test]
fn empty_text_input() {
    check("printf '' | length", "0\n");
    check("printf '' | lines", "");
    check("printf '' | count-by", "");
    check("true | length", "0\n");
    check("printf '' | math sum", "0\n");
    check("grep nothing-matches /dev/null | where it =~ x | length", "0\n");
    // nothing piped in at all is still a mistake
    let o = run("length");
    assert!(o.stderr.contains("no input"), "{}", o.stderr);
}

/// Runs `oxsh -i` in `dir` with `keys` as the typed input (stdin is a pipe, so the
/// terminal setup is skipped but the line editor still decodes every key). Returns
/// stdout with the prompts and escape sequences taken out: just the commands' output.
fn interactive(dir: &std::path::Path, keys: &str, env: &[(&str, &str)]) -> String {
    // a fresh history every time, and no welcome message
    let _ = std::fs::remove_file(dir.join("history"));
    std::fs::write(dir.join("welcomed"), "").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_oxsh"))
        .arg("-i")
        .current_dir(dir)
        .env("HOME", dir)
        .env("OXSH_HISTFILE", dir.join("history"))
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("VISUAL")
        .env_remove("EDITOR")
        .envs(env.iter().copied())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run oxsh");
    child.stdin.take().unwrap().write_all(keys.as_bytes()).unwrap();
    let o = child.wait_with_output().unwrap();
    let text = String::from_utf8_lossy(&o.stdout);
    // drop escape sequences, then every line that holds the prompt or the ⏎ marker
    let mut plain = String::new();
    let mut esc = false;
    for c in text.chars() {
        if esc {
            esc = !c.is_ascii_alphabetic();
        } else if c == '\x1b' {
            esc = true;
        } else {
            plain.push(c);
        }
    }
    plain
        .split(['\r', '\n'])
        .filter(|l| !l.trim().is_empty() && !l.contains('❯') && !l.contains('⏎'))
        .map(|l| format!("{l}\n"))
        .collect()
}

#[test]
fn keys_in_the_line_editor() {
    let d = tempdir("keys");
    // sudo is a function here, so nothing really runs as root
    let run = |keys: &str| interactive(&d, &format!("sudo() {{ echo \"SUDO $*\"; }}\r{keys}"), &[]);
    // Alt+S adds sudo, and on an empty line uses the previous command
    assert_eq!(run("echo hi\x1bs\r"), "SUDO echo hi\n");
    assert_eq!(run("echo hi\r\x1bs\r"), "hi\nSUDO echo hi\n");
    // pressed twice it takes sudo away again
    assert_eq!(run("echo hi\x1bs\x1bs\r"), "hi\n");
    // Alt+. inserts the last argument; again, the one before
    assert_eq!(run("echo a b\recho c\recho \x1b.\r"), "a b\nc\nc\n");
    assert_eq!(run("echo a b\recho c\recho \x1b.\x1b.\r"), "a b\nc\nb\n");
    // Ctrl+Z and Ctrl+_ undo; typed letters are undone together
    assert_eq!(run("echo one\x17\x1a\r"), "one\n");
    assert_eq!(run("echo one two\x1f\recho x\r"), "x\n");
    // Alt+← and Alt+→ move by words
    assert_eq!(run("echo abc def\x1b[1;3D\x1b[1;3DX\x1b[1;3CY\r"), "XabcY def\n");
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn bracketed_paste_waits_for_enter() {
    let d = tempdir("paste");
    // a pasted script with a newline and a tab runs only on Enter, as a whole
    let out = interactive(&d, "\x1b[200~echo p1\r\necho\tp2\x1b[201~\r", &[]);
    assert_eq!(out, "p1\np2\n");
    // a tab in a paste is inserted, not completed
    let out = interactive(&d, "\x1b[200~printf '[%s]\\n' 'a\tb'\x1b[201~\r", &[]);
    assert_eq!(out, "[a\tb]\n");
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn editing_the_line_in_an_editor() {
    let d = tempdir("editor");
    let editor = d.join("ed.sh");
    std::fs::write(&editor, "#!/bin/sh\nsed 's/one/two/' \"$1\" > \"$1.new\" && mv \"$1.new\" \"$1\"\n").unwrap();
    std::process::Command::new("chmod").arg("+x").arg(&editor).status().unwrap();
    let ed = editor.to_string_lossy().into_owned();
    // Alt+E and Ctrl+X Ctrl+E: the edited line comes back, and runs on Enter
    assert_eq!(interactive(&d, "echo one\x1be\r", &[("EDITOR", &ed)]), "two\n");
    assert_eq!(interactive(&d, "echo one\x18\x05 more\r", &[("VISUAL", &ed)]), "two more\n");
    // a missing editor is an error, and the line stays
    let out = interactive(&d, "echo one\x1be\r", &[("EDITOR", "/nonexistent/zz-editor")]);
    let msg = "oxsh: the editor '/nonexistent/zz-editor' (from $EDITOR) wasn't found: set EDITOR to an editor you have";
    assert_eq!(out, format!("{msg}\none\n"));
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn duration_of_the_last_command() {
    let d = tempdir("duration");
    let out = interactive(&d, "echo [$OXSH_DURATION]\rtrue\recho [$OXSH_DURATION]\r", &[]);
    assert_eq!(out, "[]\n[0]\n");
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn help_keys_lists_the_new_keys() {
    let o = run("help keys").stdout;
    for key in ["Alt+S", "Alt+E", "Ctrl+X Ctrl+E", "Alt+.", "Ctrl+Z", "Ctrl+_", "Alt+← Alt+→", "paste"] {
        assert!(o.contains(key), "help keys has no {key}");
    }
}

#[test]
fn input_ending_mid_line_exits() {
    // the input ends while a line is half typed: oxsh exits instead of waiting forever,
    // and the unfinished line is not run
    let d = tempdir("eof");
    assert_eq!(interactive(&d, "echo hi\recho partial", &[]), "hi\n");
    // also inside Ctrl+R search
    let out = interactive(&d, "echo hi\r\x12ec", &[]);
    assert_eq!(out.lines().filter(|l| *l == "hi").count(), 1, "{out}");
    std::fs::remove_dir_all(&d).unwrap();
}
