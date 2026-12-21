//! Help that teaches: `help`, `help <command>`, `help keys|tables|config`, `--help`
//! on data commands, and the one-time welcome.
//!
//! All help text lives in this file, in [`ENTRIES`] (one page per command or keyword),
//! [`GROUPS`] (the overview that plain `help` prints) and [`TOPICS`]. Pages are drawn
//! with colors on a terminal and as plain text anywhere else.

use crate::shell::Shell;
use crate::sys;
use std::io::Write;

/// One help page.
pub struct Entry {
    pub name: &'static str,
    /// One line: what it does.
    pub summary: &'static str,
    pub usage: &'static str,
    /// A few sentences in plain words. A blank line starts a new paragraph.
    pub about: &'static str,
    /// (command, what it does)
    pub examples: &'static [(&'static str, &'static str)],
    pub see: &'static [&'static str],
}

/// Shorthand for building [`ENTRIES`].
const fn e(
    name: &'static str,
    summary: &'static str,
    usage: &'static str,
    about: &'static str,
    examples: &'static [(&'static str, &'static str)],
    see: &'static [&'static str],
) -> Entry {
    Entry { name, summary, usage, about, examples, see }
}

/// Names that share another name's page.
const SAME_PAGE: &[(&str, &str)] = &[("until", "while"), ("[", "if"), ("test", "if"), ("^", "ls")];

pub const ENTRIES: &[Entry] = &[
    // ------------------------------------------------------------ files
    e(
        "ls",
        "list files as a table",
        "ls [-a] [-l] [-t] [-S] [-r] [-d] [paths...]",
        "Shows the files in a folder as a table with name, type, size and modified. -l adds mode, user and group, -a shows hidden files, -t sorts by time, -S by size and -r reverses.\n\nOn the screen or piped into a data command, ls is a table. Piped into a normal program (ls | grep x), sent to a file, or with options the table version doesn't know (ls -1, ls --help), it is the normal ls. ^ls always runs the normal ls.",
        &[
            ("ls", "the files here, as a table"),
            ("ls -la ~/Downloads", "everything in Downloads, with owners"),
            ("ls | where size > 1mb", "only files bigger than 1 MB"),
            ("ls | sort-by modified -r | first 5", "the 5 newest files"),
            ("ls | grep .txt", "the normal ls, because grep wants text"),
        ],
        &["du", "where", "sort-by", "cd"],
    ),
    e(
        "du",
        "disk usage as a table",
        "du [paths...]",
        "Shows how much space each path takes, counting everything inside folders. With no paths it measures every entry of the current folder, hidden ones too. Symlinks are not followed and hard-linked files count once. Unreadable folders are skipped, with a note saying how many.\n\nWith options (du -sh *) it is the normal du; ^du always is.",
        &[
            ("du", "every entry here and its size"),
            ("du | sort-by size -r", "the biggest first"),
            ("du ~/* | sort-by size -r | first 5", "the 5 biggest things in your home"),
            ("du | where size > 1gb", "only what takes more than 1 GB"),
        ],
        &["ls", "sort-by", "math"],
    ),
    e(
        "cd",
        "change the current folder",
        "cd [folder]",
        "Moves you to another folder. With no folder it goes to your home, and cd - goes back to the folder you were in before (and prints it). It updates PWD and OLDPWD. Tab after cd only offers folders.",
        &[
            ("cd ~/projects", "go to the projects folder in your home"),
            ("cd ..", "go up one folder"),
            ("cd -", "go back to the previous folder"),
            ("cd", "go home"),
        ],
        &["pwd", "ls"],
    ),
    e(
        "pwd",
        "print the current folder",
        "pwd",
        "Prints the full path of the folder you are in.",
        &[("pwd", "where am I?"), ("echo \"I am in $(pwd)\"", "use it inside other text")],
        &["cd"],
    ),
    // ------------------------------------------------------------ programs
    e(
        "ps",
        "list running programs as a table",
        "ps",
        "Shows every process: pid, ppid, name, status, user, cpu, mem, time and command, read from /proc. cpu is the percent of one CPU used right now (measured over 0.2 seconds) and time is the CPU time used so far.\n\nWith options (ps aux) it is the normal ps; ^ps always is.",
        &[
            ("ps | sort-by mem -r | first 5", "the 5 programs using the most memory"),
            ("ps | sort-by cpu -r | first 5 | select name cpu", "what is using the CPU right now"),
            ("ps | where name == firefox | get pid", "the pids of firefox"),
            ("ps | count-by user", "how many processes each user runs"),
        ],
        &["kill", "sys", "where", "count-by"],
    ),
    e(
        "sys",
        "facts about this machine",
        "sys",
        "Shows one record about this computer: host, os, kernel, uptime, cpus, load (the 1-minute average), memory, memory_used, memory_free, and swap if you have it. Anything that can't be read is left out.",
        &[
            ("sys", "everything at once"),
            ("sys | get memory_free", "just the free memory"),
            ("sys | select memory memory_free load uptime", "is this machine short on memory?"),
        ],
        &["ps", "get", "select"],
    ),
    e(
        "jobs",
        "list background and stopped jobs",
        "jobs",
        "Lists the commands you started with & or stopped with Ctrl+Z, with their job numbers. The newest is marked + and the one before it -.",
        &[("sleep 100 &", "start a job in the background"), ("jobs", "see it in the list")],
        &["fg", "bg", "kill", "wait"],
    ),
    e(
        "fg",
        "bring a job back to the foreground",
        "fg [%job]",
        "Continues a stopped or background job in the foreground, with the terminal settings it had, so editors like vim come back exactly where they were. With no job it uses the newest one. A job can be %1 (its number), %vim (starts with vim) or %?notes (contains notes).",
        &[
            ("fg", "back to the job you stopped last"),
            ("fg %2", "job number 2"),
            ("fg %vim", "the job whose command starts with vim"),
        ],
        &["bg", "jobs"],
    ),
    e(
        "bg",
        "continue a stopped job in the background",
        "bg [%job]",
        "Lets a job you stopped with Ctrl+Z keep running in the background, so you can use the shell meanwhile. With no job it uses the newest one.",
        &[("bg", "continue the job you stopped last"), ("bg %1", "continue job 1")],
        &["fg", "jobs"],
    ),
    e(
        "kill",
        "send a signal to a process or job",
        "kill [-SIGNAL] pid|%job...",
        "Asks a process to stop (the TERM signal) or sends another signal. -9, -KILL, -SIGKILL and -s KILL all mean the same. kill -l lists the signals.",
        &[
            ("kill 1234", "ask process 1234 to quit"),
            ("kill %1", "stop job 1"),
            ("kill -9 1234", "force it to quit"),
            ("ps | where name == firefox | get pid | each kill {}", "stop every firefox process"),
            ("kill -l", "list the signals"),
        ],
        &["ps", "jobs", "wait"],
    ),
    e(
        "wait",
        "wait for background jobs to finish",
        "wait [pid|%job...]",
        "Waits until background jobs finish. With no arguments it waits for all of them. Its status is the status of the last job waited for.",
        &[
            ("sleep 2 & wait", "wait for the sleep"),
            ("make & wait $!; echo done", "wait for the last background command"),
        ],
        &["jobs", "kill"],
    ),
    e(
        "type",
        "say what a name is",
        "type name...",
        "Tells you whether a name is an alias, a keyword, a function, a builtin, a data command or a program (with its path).",
        &[("type ls", "a data command, and which program ^ls runs"), ("type cd if", "several at once")],
        &["command", "alias", "help"],
    ),
    e(
        "command",
        "run a program, skipping functions and aliases",
        "command name [args...]  |  command -v name",
        "Runs a builtin or program even when a function or alias has the same name. command -v prints how a name would run (the path, for programs) and fails if it doesn't exist, which is handy in scripts. command -V is like type.",
        &[
            ("command ls", "the real ls, even if you aliased ls"),
            ("command -v git", "where git is"),
            ("command -v nvim > /dev/null && echo yes", "is nvim installed?"),
        ],
        &["type", "exec"],
    ),
    e(
        "exec",
        "replace the shell with a program, or redirect the shell",
        "exec command [args...]  |  exec > file",
        "With a command, the shell turns into that program and never comes back. With only redirections, they apply to the shell itself from then on, which is useful in scripts.",
        &[
            ("exec zsh", "switch to another shell"),
            ("exec > log.txt 2>&1", "send everything this script prints to log.txt"),
        ],
        &["command"],
    ),
    // ------------------------------------------------------------ tables
    e(
        "where",
        "keep the rows that match",
        "where <column> <operator> <value>",
        "Keeps the rows of a table whose column matches the value. Operators: == != < <= > >= (compare), =~ and !~ (contains or not), starts-with and ends-with.\n\nThe value is read as the same kind of thing as the column: sizes like 10kb or 2mb, ages like 2day or 3hr for dates (or a date like 2026-01-31), durations like 30s or 1h30m, numbers, true/false or text. The > and < need no quotes here. For a plain list of lines, use it as the column.",
        &[
            ("ls | where size > 1mb", "files bigger than 1 MB"),
            ("ls | where modified < 1day", "changed in the last day"),
            ("ls | where name ends-with .rs", "Rust files"),
            ("ps | where mem > 500mb", "programs using more than 500 MB"),
            ("cat app.log | where it =~ error", "lines that contain error"),
        ],
        &["select", "sort-by", "each", "help tables"],
    ),
    e(
        "select",
        "keep only some columns",
        "select <column>...",
        "Keeps only the columns you name, in that order. Use columns to see which there are.",
        &[
            ("ls | select name size", "just names and sizes"),
            ("ps | select name mem cpu", "name first, then memory and CPU"),
            ("sys | select memory memory_free", "two fields of a record"),
        ],
        &["reject", "columns", "get"],
    ),
    e(
        "reject",
        "drop some columns",
        "reject <column>...",
        "Removes the columns you name and keeps all the others.",
        &[
            ("ls -l | reject mode group", "the long listing without mode and group"),
            ("ps | reject command ppid", "a shorter process table"),
        ],
        &["select", "columns"],
    ),
    e(
        "sort-by",
        "sort rows by a column",
        "sort-by [column] [-r]",
        "Sorts the rows by one column. Numbers, sizes, dates and durations sort as numbers, text alphabetically (ignoring case), and empty values go last (also with -r). -r reverses, so the biggest or newest comes first. With no column it sorts the values of a plain list, such as lines of text.",
        &[
            ("ls | sort-by size -r", "the biggest files first"),
            ("ls | sort-by modified", "the oldest files first"),
            ("ps | sort-by mem -r | first 5", "the 5 programs using the most memory"),
            ("cat names.txt | sort-by", "sort lines of text"),
        ],
        &["reverse", "first", "where"],
    ),
    e(
        "reverse",
        "reverse the order of the rows",
        "reverse",
        "Turns the list upside down: the last row comes first.",
        &[
            ("ls | reverse", "the files from z to a"),
            ("history | lines | reverse | first 3", "the 3 newest history lines"),
        ],
        &["sort-by"],
    ),
    e(
        "first",
        "the first row, or the first n rows",
        "first [n]",
        "Without a number it gives the first row itself (shown as a record). With a number it gives a table of the first n rows.",
        &[
            ("ls | first", "the first file, as a record"),
            ("ls | sort-by size -r | first 3", "the 3 biggest files"),
            ("cat log.txt | first 10", "the first 10 lines"),
        ],
        &["last", "skip", "sort-by"],
    ),
    e(
        "last",
        "the last row, or the last n rows",
        "last [n]",
        "Without a number it gives the last row itself. With a number it gives a table of the last n rows. Only when data is piped into it; last on its own is the normal last program (the login history).",
        &[("ls | last", "the last file, as a record"), ("ls | sort-by modified | last 3", "the 3 newest files")],
        &["first", "skip"],
    ),
    e(
        "skip",
        "skip the first n rows",
        "skip [n]",
        "Drops the first n rows (1 if you don't say) and keeps the rest.",
        &[
            ("cat data.txt | skip", "everything but the first line"),
            ("ls | sort-by size -r | skip 3", "all but the 3 biggest files"),
        ],
        &["first", "last"],
    ),
    e(
        "get",
        "one column, one row or one field",
        "get <column or path>",
        "get name gives the name column as a list, get 0 the first row, and a path with dots digs into nested data: get users.0.email. The result goes on to the next command, or prints one value per line.",
        &[
            ("ls | get name", "just the file names"),
            ("ls | get 0", "the first row"),
            ("open package.json | get dependencies", "one part of a JSON file"),
            ("open data.json | get users.0.name", "the name of the first user"),
        ],
        &["select", "columns", "each"],
    ),
    e(
        "length",
        "count the rows",
        "length",
        "Counts the rows of a table, the items of a list, the fields of a record or the lines of text. Empty text has 0 lines.",
        &[
            ("ls | length", "how many files are here"),
            ("ls | where size > 1mb | length", "how many are bigger than 1 MB"),
            ("cat file.txt | length", "how many lines a file has"),
        ],
        &["count-by", "math"],
    ),
    e(
        "uniq",
        "remove duplicates",
        "uniq",
        "Removes repeated rows or lines and keeps the first of each. Only when data is piped into it; sort file | uniq is the normal uniq program.",
        &[
            ("ls | get type | uniq", "which kinds of files are here"),
            ("git log --format=%an | sort-by | uniq | length", "how many people committed"),
        ],
        &["count-by", "sort-by"],
    ),
    e(
        "count-by",
        "count the rows per value",
        "count-by [column]",
        "Counts how many rows have each value of a column, most common first. Without a column it counts the values of a plain list, or the lines of text.",
        &[
            ("ps | count-by user", "how many processes each user runs"),
            ("ls | count-by type", "how many files and folders"),
            ("cat app.log | count-by | first 10", "the 10 most common lines"),
        ],
        &["uniq", "length", "sort-by"],
    ),
    e(
        "each",
        "run a command for every row",
        "each <command with {column}>",
        "Runs a normal command once per row. {name} is replaced by that row's name, and {} by the whole item, which is what you want for plain lists. Every value goes in as exactly one argument, so file names with spaces, quotes or ; are safe. Put the command in quotes to use pipes or > inside it. Mistakes in the {columns} are caught before anything runs.",
        &[
            ("ls | where size > 1gb | each rm {name}", "delete every file over 1 GB"),
            ("open people.csv | each echo {name} is {age}", "use two columns"),
            ("ls | get name | each echo found {}", "{} for plain lists"),
            ("ls | each 'wc -l {name} >> counts.txt'", "quotes for pipes and redirections"),
        ],
        &["where", "get", "help tables"],
    ),
    e(
        "columns",
        "list the column names",
        "columns",
        "Shows the names of a table's columns, or a record's fields. Use it to see what you can write after where, select or sort-by.",
        &[("ls | columns", "name, type, size, modified"), ("ps | columns", "what ps knows about processes")],
        &["describe", "select"],
    ),
    e(
        "describe",
        "show what kind of data this is",
        "describe",
        "Tells you what came out of a command: a table (with its columns and their types), a list, a record, text, a size, a date and so on.",
        &[
            ("ls | describe", "table<name: string, type: string, ...> (9 rows)"),
            ("sys | get uptime | describe", "duration"),
        ],
        &["columns"],
    ),
    e(
        "math",
        "sum, average, smallest or biggest",
        "math sum|avg|min|max",
        "Works on a list of numbers, sizes or durations. Use get to pick a column first. Lines of text that are numbers work too. Empty values are skipped, and the sum of nothing is 0.",
        &[
            ("ls | get size | math sum", "how much space these files take"),
            ("ps | get mem | math max", "the most memory one process uses"),
            ("seq 1 100 | math sum", "5050"),
            ("open sales.csv | get amount | math avg", "the average amount"),
        ],
        &["get", "length"],
    ),
    // ------------------------------------------------------------ text and files
    e(
        "open",
        "read a file as data or text",
        "open <file> [--raw]",
        "Reads a file. .json, .csv and .tsv files become tables or records you can filter right away; anything else is text. --raw always gives the text.",
        &[
            ("open people.csv", "a CSV file as a table"),
            ("open package.json | get scripts", "one part of a JSON file"),
            ("open people.csv | where age > 30 | to json", "filter, then convert to JSON"),
            ("open notes.txt | length", "how many lines"),
        ],
        &["from", "to", "get"],
    ),
    e(
        "lines",
        "split text into a list of lines",
        "lines",
        "Turns the text coming in into a list with one item per line, so data commands can work on it. Most data commands already do this by themselves.",
        &[
            ("cat todo.txt | lines | first 3", "the first 3 lines"),
            ("cat log | lines | where it =~ error", "lines with error"),
        ],
        &["detect", "from"],
    ),
    e(
        "detect",
        "turn column-aligned text into a table",
        "detect columns",
        "Reads text whose columns are lined up, like the output of df or ps aux. The words of the first line become the column names and the last column gets the rest of each line. Numbers become numbers.",
        &[
            ("df -h | detect columns", "disk space as a table"),
            ("ps aux | detect columns | sort-by %CPU -r | first 5", "the busiest processes, from ps aux"),
        ],
        &["from", "lines", "help tables"],
    ),
    e(
        "from",
        "parse text into data",
        "from json|csv|tsv|lines",
        "Reads text in a format and turns it into a table, record or list, so you can filter it. Use open for files with the right extension.",
        &[
            ("curl -s https://api.github.com/users/octocat | from json | get name", "a field from a web API"),
            ("cat data.txt | from csv", "CSV text without a .csv name"),
            ("echo '[1, 2, 3]' | from json | math sum", "6"),
        ],
        &["to", "open", "detect"],
    ),
    e(
        "to",
        "turn data into text",
        "to json [-r]|csv|tsv|md|text",
        "Writes data as text in a format. JSON is indented unless you use -r; md makes a Markdown table; text is what you get when you pipe a table into a normal program.",
        &[
            ("ls | to json", "the file list as JSON"),
            ("open data.csv | to json > data.json", "convert a CSV file to JSON"),
            ("ps | first 5 | select name mem | to md", "a Markdown table"),
        ],
        &["from", "open"],
    ),
    e(
        "echo",
        "print text",
        "echo [-n] [-e] [text...]",
        "Prints its arguments with spaces between them and a newline at the end. -n leaves out the newline; -e understands escapes like \\n (newline), \\t (tab) and \\e (escape).",
        &[
            ("echo hello world", "prints hello world"),
            ("echo \"home is $HOME\"", "with a variable"),
            ("echo -e 'one\\ntwo'", "two lines"),
            ("echo -n 'no newline'", "without the newline"),
        ],
        &["read"],
    ),
    e(
        "read",
        "read a line into variables",
        "read [-r] [-p prompt] [name...]",
        "Reads one line from the input. The line is split on spaces: each name gets one word and the last name gets the rest. With no names the line goes into REPLY. -p shows a prompt first. The status is 1 at the end of the input, so it works in while loops.",
        &[
            ("read -p 'Your name? ' name", "ask a question"),
            ("while read -r line; do echo \"got $line\"; done < file.txt", "go through a file line by line"),
            ("echo 'a b c' | { read first rest; echo $rest; }", "prints b c"),
        ],
        &["echo", "while"],
    ),
    // ------------------------------------------------------------ shell
    e(
        "alias",
        "make a short name for a command",
        "alias [name='command'...]",
        "An alias replaces the first word of a command. alias with no arguments lists them all, and alias name shows one. Put aliases in your config file to keep them (see help config). For anything with ; or | or arguments in the middle, use a function instead.",
        &[
            ("alias ll='ls -lah'", "ll now means ls -lah"),
            ("alias gs='git status'", "a shortcut for git"),
            ("alias", "list all aliases"),
        ],
        &["unalias", "function", "help config"],
    ),
    e(
        "unalias",
        "remove aliases",
        "unalias name... | unalias -a",
        "Removes the aliases you name, or all of them with -a.",
        &[("unalias ll", "forget the ll alias"), ("unalias -a", "remove every alias")],
        &["alias"],
    ),
    e(
        "export",
        "pass variables to programs you start",
        "export [NAME[=value]...]",
        "Marks variables so that programs started from the shell see them. With no arguments it lists the exported variables.",
        &[
            ("export EDITOR=nvim", "programs like git will use nvim"),
            ("export PATH=\"$HOME/bin:$PATH\"", "find programs in ~/bin too"),
            ("export", "list exported variables"),
        ],
        &["unset", "set", "local"],
    ),
    e(
        "unset",
        "remove variables or functions",
        "unset [-f] name...",
        "Removes variables, or functions with -f.",
        &[("unset TMPDIR", "remove a variable"), ("unset -f mkcd", "remove a function")],
        &["export", "set"],
    ),
    e(
        "set",
        "list variables, or set $1 $2 ...",
        "set  |  set -- args...",
        "With no arguments it lists every variable. set -- a b c replaces the positional parameters, so $1 becomes a.",
        &[("set", "list all variables"), ("set -- x y z; echo $2", "prints y")],
        &["shift", "export", "unset"],
    ),
    e(
        "local",
        "make variables that belong to a function",
        "local NAME[=value]...",
        "Inside a function, local makes a variable that disappears when the function returns; the old value comes back. Variables are global otherwise.",
        &[
            ("greet() { local name=${1:-world}; echo hello $name; }", "name only exists inside greet"),
            ("count() { local n=0; for f in *; do n=$((n + 1)); done; echo $n; }", "n doesn't change any other n"),
        ],
        &["function", "export"],
    ),
    e(
        "source",
        "run a file in the current shell",
        "source file [args...]   (or: . file)",
        "Runs the commands in a file as if you had typed them, so variables, aliases and functions it sets stay. Arguments become $1, $2 ... while it runs.",
        &[
            ("source ~/.config/oxsh/config.oxsh", "reload your config after editing it"),
            (". ./env.sh", "the same, with the short name"),
        ],
        &[".", "eval", "help config"],
    ),
    e(
        ".",
        "run a file in the current shell (same as source)",
        ". file [args...]",
        "The short name of source: runs the commands in a file in the current shell, so the variables and functions it sets stay.",
        &[
            (". ./env.sh", "load the variables in env.sh"),
            (". ~/.config/oxsh/config.oxsh", "reload your config after editing it"),
        ],
        &["source"],
    ),
    e(
        "eval",
        "run text as shell code",
        "eval text...",
        "Joins its arguments into one line and runs it as shell code.",
        &[
            ("cmd='ls | length'; eval $cmd", "run a command stored in a variable"),
            ("eval echo '$HOME'", "expand $HOME a second time: prints your home"),
        ],
        &["source"],
    ),
    e(
        "history",
        "the commands you ran, as a table",
        "history [-c]",
        "Shows the commands you ran, oldest first, as a table with command, when (the time it started), duration and status (0 means it worked). Commands saved by oxsh before 0.5.0 have only the command, and the one running right now has no duration or status yet.\n\nOn the screen or piped into a data command, history is a table. Piped into a normal program (history | grep git) or sent to a file, it is the numbered text, one command per line. -c clears the history, also on disk. Commands that start with a space aren't saved. Press Ctrl+R to search it (see help keys).",
        &[
            ("history | where command =~ git", "only the git commands"),
            ("history | where status > 0 | last 5", "the last 5 commands that failed"),
            ("history | where when < 1day | count-by status", "how today's commands went"),
            ("history | sort-by duration -r | first 5", "the 5 slowest commands"),
            ("history -c", "forget it all"),
        ],
        &["where", "count-by", "help keys"],
    ),
    e(
        "exit",
        "leave the shell",
        "exit [n]",
        "Leaves the shell (or ends a script) with status n, or with the last command's status. If jobs are stopped, the first exit warns you and the second one really leaves.",
        &[("exit", "leave"), ("exit 1", "end a script with status 1 (failure)")],
        &["return", "jobs"],
    ),
    e(
        "help",
        "show help",
        "help [command or topic]",
        "With no argument, a short overview of every command. help <command> shows what a command does, with examples. Topics: help keys (keyboard shortcuts), help tables (a crash course on data commands) and help config (your config file). Data commands also take --help.",
        &[
            ("help where", "how to filter tables"),
            ("help keys", "every keyboard shortcut"),
            ("help tables", "tables in one minute"),
            ("sort-by --help", "the same page as help sort-by"),
        ],
        &["type"],
    ),
    // ------------------------------------------------------------ scripting
    e(
        "if",
        "run commands only when a test succeeds",
        "if commands; then ...; [elif commands; then ...;] [else ...;] fi",
        "Runs the first commands, and if they succeed (status 0), the then part; otherwise the elif or else part. Tests are often done with [ ... ] or test: [ -f file ] (is it a file?), [ $a = $b ] (same text?), [ $n -lt 5 ] (number smaller?).",
        &[
            ("if [ -f ~/.vimrc ]; then echo vim user; fi", "check that a file exists"),
            ("if git diff --quiet; then echo clean; else echo changed; fi", "any command can be the test"),
            ("if [ $# -eq 0 ]; then echo 'no arguments'; fi", "compare numbers"),
        ],
        &["case", "while", "test"],
    ),
    e(
        "for",
        "repeat commands for each word",
        "for name in words...; do ...; done",
        "Sets the variable to each word in turn and runs the body. Globs like *.png and $(...) work in the list. Without in, it loops over the script's arguments.",
        &[
            ("for f in *.txt; do wc -l $f; done", "count lines in every .txt file"),
            ("for i in $(seq 1 5); do echo $i; done", "count to 5"),
            ("for f in $(ls | where size > 1mb | get name); do echo $f; done", "loop over a table column"),
        ],
        &["while", "each", "break"],
    ),
    e(
        "while",
        "repeat commands while a test succeeds",
        "while commands; do ...; done   (until: while it fails)",
        "Runs the test, and while it succeeds runs the body again and again. until is the opposite: it repeats while the test fails. break leaves the loop and continue skips to the next round.",
        &[
            ("while read -r line; do echo \"got $line\"; done < file.txt", "read a file line by line"),
            ("n=0; while [ $n -lt 3 ]; do n=$((n + 1)); done", "count to 3"),
            ("until ping -c1 example.com; do sleep 1; done", "wait until the network is up"),
        ],
        &["for", "break", "continue"],
    ),
    e(
        "case",
        "pick commands by matching a pattern",
        "case word in pattern) ...;; ... esac",
        "Compares a word with glob patterns, one arm after another, and runs the first arm that matches. | separates several patterns, and * matches anything, so it works as the default arm.",
        &[
            ("case $file in *.zip) unzip $file;; *.tar.gz) tar xzf $file;; esac", "unpack by file type"),
            ("case $answer in y|yes) echo ok;; *) echo no;; esac", "yes or anything else"),
        ],
        &["if"],
    ),
    e(
        "function",
        "define your own command",
        "name() { commands; }   (or: function name { commands; })",
        "Gives a name to some commands. Inside, $1, $2 ... and $@ are the function's arguments; use local for variables that should stay inside. Put functions in your config file to keep them (see help config).",
        &[
            ("mkcd() { mkdir -p $1 && cd $1; }", "make a folder and go into it"),
            ("big() { ls | where size > ${1:-10mb}; }", "big, or big 1gb"),
            ("greet() { echo hello ${1:-world}; }", "greet prints hello world"),
        ],
        &["local", "return", "alias", "help config"],
    ),
    e(
        "return",
        "leave a function",
        "return [n]",
        "Leaves the current function with status n, or with the last command's status.",
        &[
            ("check() { [ -f $1 ] || return 1; echo found; }", "stop early when a file is missing"),
            ("is_dir() { [ -d $1 ]; return; }", "returns the status of the test: is_dir src"),
        ],
        &["function", "exit"],
    ),
    e(
        "break",
        "leave a loop",
        "break [n]",
        "Leaves the for, while or until loop it's in. break 2 leaves two loops at once.",
        &[
            ("for f in *; do [ -d $f ] && break; done; echo $f", "stop at the first folder"),
            ("while true; do read -r line || break; echo $line; done", "leave a loop that runs forever"),
        ],
        &["continue", "for", "while"],
    ),
    e(
        "continue",
        "skip to the next round of a loop",
        "continue [n]",
        "Skips the rest of the loop body and goes on with the next round. continue 2 does that for the loop around this one.",
        &[
            ("for f in *; do [ -d $f ] && continue; echo $f; done", "only files, no folders"),
            ("for n in 1 2 3 4; do [ $n -eq 2 ] && continue; echo $n; done", "prints 1, 3 and 4"),
        ],
        &["break", "for", "while"],
    ),
    e(
        "shift",
        "drop the first arguments",
        "shift [n]",
        "Removes the first n positional parameters (1 if you don't say), so $2 becomes $1.",
        &[("set -- a b c; shift; echo $@", "prints b c"), ("set -- a b c; shift 2; echo $1", "prints c")],
        &["set", "for"],
    ),
    e(
        "true",
        "do nothing, successfully",
        "true",
        "Does nothing and succeeds (status 0). Useful for loops that run forever.",
        &[
            ("while true; do date; sleep 60; done", "print the time every minute"),
            ("rm -f old.log || true", "never fail, even when rm does"),
        ],
        &["false", ":"],
    ),
    e(
        "false",
        "do nothing, and fail",
        "false",
        "Does nothing and fails (status 1).",
        &[
            ("false || echo 'it failed'", "prints it failed"),
            ("if false; then echo never; fi", "the then part never runs"),
        ],
        &["true"],
    ),
    e(
        ":",
        "do nothing, successfully (same as true)",
        ":",
        "Does nothing and succeeds. Sometimes used as an empty command.",
        &[
            ("if [ -f x ]; then :; else echo missing; fi", "an empty then part"),
            ("while :; do date; sleep 60; done", "the same as while true"),
        ],
        &["true"],
    ),
];

/// The overview printed by plain `help`: (group, [(names, description)]). An empty
/// description means the first name's summary.
pub const GROUPS: &[(&str, &[(&str, &str)])] = &[
    ("Files", &[("ls", ""), ("du", ""), ("cd", ""), ("pwd", "")]),
    (
        "Programs",
        &[
            ("ps", ""),
            ("sys", ""),
            ("jobs, fg, bg", "list jobs, bring one back, or let it run in the background"),
            ("kill, wait", "stop a process or job, or wait for one to finish"),
            ("type, command", "say what a name is, or run a program skipping aliases"),
            ("exec", ""),
        ],
    ),
    (
        "Tables: filter and shape",
        &[
            ("where", ""),
            ("select, reject", "keep or drop columns"),
            ("sort-by", ""),
            ("reverse", ""),
            ("first, last, skip", "the first or last rows, or all but the first"),
            ("get", ""),
            ("length", ""),
            ("uniq", ""),
            ("count-by", ""),
            ("each", ""),
            ("columns, describe", "the column names, or what kind of data this is"),
            ("math", ""),
        ],
    ),
    (
        "Text and files",
        &[
            ("open", ""),
            ("lines", ""),
            ("detect", "detect columns: turn column-aligned text into a table"),
            ("from", "parse text: from json|csv|tsv"),
            ("to", "turn data into text: to json|csv|tsv|md|text"),
            ("echo, read", "print text, or read a line into variables"),
        ],
    ),
    (
        "Shell",
        &[
            ("alias, unalias", "make or remove short names for commands"),
            ("export, unset", "pass variables to programs, or remove them"),
            ("set", ""),
            ("local", ""),
            ("source, ., eval", "run a file, or text, as shell code"),
            ("history", ""),
            ("exit", ""),
            ("help", ""),
        ],
    ),
    (
        "Scripting",
        &[
            ("if", ""),
            ("for", ""),
            ("while, until", "repeat while a test succeeds (or until it does)"),
            ("case", ""),
            ("function, return", "define your own command, or leave it early"),
            ("break, continue", "leave a loop, or skip to its next round"),
            ("shift", ""),
            ("true, false, :", "succeed or fail, doing nothing"),
        ],
    ),
];

/// Help topics: (name, title, text). In the text, a line that ends with ':' and
/// doesn't start with a space is a heading, and `  # ` starts a comment.
pub const TOPICS: &[(&str, &str, &str)] = &[
    (
        "keys",
        "keyboard shortcuts",
        "\
Editing:
  Enter                        run the command (unfinished: go on to the next line)
  Ctrl+C                       throw the line away
  Ctrl+D                       exit on an empty line, else delete under the cursor
  ← → / Ctrl+B Ctrl+F          move left and right
  Home End / Ctrl+A Ctrl+E     start and end of the line
  Alt+B Alt+F / Ctrl+← Ctrl+→  back and forward one word (Alt+← Alt+→ too)
  Backspace / Ctrl+H           delete the character before the cursor
  Delete                       delete the character under the cursor
  Ctrl+W                       delete the word before the cursor
  Alt+Backspace                the same, but stop at / and other punctuation
  Alt+D                        delete the next word
  Ctrl+K / Ctrl+U              delete to the end / to the start of the line
  Ctrl+Y                       paste the text you deleted last
  Ctrl+T                       swap the two characters before the cursor
  Ctrl+L                       clear the screen
  Ctrl+Z / Ctrl+_              undo the last change (typed letters go together)
  Tab                          complete commands, file names and $variables;
                               after where, select or sort-by: column names

More:
  Alt+S                        add sudo to the start of the line, or take it away;
                               on an empty line: the previous command with sudo
  Alt+.                        insert the last word of the previous command; press
                               again for the one before
  Alt+E / Ctrl+X Ctrl+E        edit the line in $VISUAL or $EDITOR (else nano or
                               vi); save and quit to get it back, then press Enter
  paste                        pasted text goes in as it is, newlines too: a pasted
                               script runs only when you press Enter

Suggestions (the grey text after the cursor):
  → End Ctrl+F Ctrl+E          accept the whole suggestion
  Alt+F Ctrl+→                 accept one word of it

History:
  ↑ ↓ / Ctrl+P Ctrl+N          older/newer commands starting with what you typed
  Ctrl+R                       search: type any part of a command, Ctrl+R again
                               for older matches, Ctrl+S for newer ones, Enter to
                               run, Esc or Ctrl+G to cancel",
    ),
    (
        "tables",
        "tables in one minute",
        "\
Some commands give tables instead of text: ls, ps, du, sys, history and open file.csv.
Pipe them into data commands to filter and shape them, with plain words:
  ls | where size > 1mb                    # keep the rows that match
  ls | where modified < 1day               # dates compare as ages: 2hr, 3day, 1wk
  ps | sort-by mem -r | first 5            # sort (-r: biggest first), keep 5 rows
  ls | select name size                    # keep only some columns
  ls | get name                            # one column, as a list
  ls | get name | each echo found {}       # run a command for every row
  ls | where name ends-with .bak | each rm {name}    # {name}: that row's name
  ls | get size | math sum                 # add up a column
  ps | count-by user                       # how many rows have each value
  history | where command =~ git           # the commands you ran are a table too
On screen you see a table; piped into grep or a file you get plain text.
Text from other programs becomes a table with detect columns, from csv or from json,
and for plain lines use it as the column: cat log | where it =~ error.
Use columns to see the column names (or press Tab after where), and help <command> for more examples.",
    ),
    (
        "config",
        "your config file",
        "\
At the start of every interactive session oxsh runs your config file, if it exists.
It's a normal oxsh script; scripts and oxsh -c don't read it.

Things to put in it:
  export EDITOR=nvim                       # variables for the programs you start
  export PATH=\"$HOME/.local/bin:$PATH\"     # find your own programs
  alias ll='ls -lah'                       # a short name for a command
  mkcd() { mkdir -p $1 && cd $1; }         # a function: mkcd new-folder
  oxsh_prompt() { printf '%s > ' $PWD; }   # your own prompt (its output is the prompt)
  OXSH_SLOW=10                             # show \"took 12s\" only after 10 seconds (0: never)

After editing it, run source on it (or open a new terminal) to use the changes.
There's a commented example in examples/config.oxsh in the oxsh source.",
    ),
];

// ------------------------------------------------------------ lookups

/// The page for a name, following [`SAME_PAGE`].
pub fn entry(name: &str) -> Option<&'static Entry> {
    let name = SAME_PAGE.iter().find(|(a, _)| *a == name).map(|(_, b)| *b).unwrap_or(name);
    ENTRIES.iter().find(|e| e.name == name)
}

/// Every name `help` knows: commands, keywords and topics (for completion and hints).
pub fn names() -> impl Iterator<Item = &'static str> {
    ENTRIES.iter().map(|e| e.name).chain(TOPICS.iter().map(|t| t.0)).chain(SAME_PAGE.iter().map(|s| s.0))
}

// ------------------------------------------------------------ colors

/// Colors for help text; all empty when the output isn't a terminal.
struct Style {
    bold: &'static str,
    name: &'static str,
    dim: &'static str,
    usage: &'static str,
    reset: &'static str,
}

impl Style {
    fn new(color: bool) -> Style {
        if color {
            Style { bold: "\x1b[1m", name: "\x1b[1;32m", dim: "\x1b[90m", usage: "\x1b[36m", reset: "\x1b[0m" }
        } else {
            Style { bold: "", name: "", dim: "", usage: "", reset: "" }
        }
    }
}

/// Whether help goes to a terminal, and how wide the text may be.
fn output_style() -> (bool, usize) {
    let tty = sys::isatty(1);
    (tty, if tty { sys::term_width().clamp(40, 90) } else { 80 })
}

// ------------------------------------------------------------ rendering

/// Wraps text to `width` columns, each line starting with `indent`.
fn wrap(text: &str, indent: &str, width: usize) -> String {
    let mut out = String::new();
    for para in text.split("\n\n") {
        if !out.is_empty() {
            out.push('\n');
        }
        let mut line = String::from(indent);
        for word in para.split_whitespace() {
            if line.len() > indent.len() && line.chars().count() + 1 + word.chars().count() > width {
                out.push_str(line.trim_end());
                out.push('\n');
                line = String::from(indent);
            }
            if line.len() > indent.len() {
                line.push(' ');
            }
            line.push_str(word);
        }
        out.push_str(&line);
        out.push('\n');
    }
    out
}

/// A list of examples with their comments lined up: `  cmd    # what it does`. When
/// that is wider than `width`, every comment goes on its own line under its command.
fn examples(list: &[(&str, &str)], st: &Style, width: usize) -> String {
    let col = list.iter().map(|(c, _)| c.chars().count()).filter(|&n| n <= 44).max().unwrap_or(0) + 2;
    let pad = |cmd: &str| col.saturating_sub(cmd.chars().count()).max(2);
    let fits = list.iter().all(|(c, m)| 2 + c.chars().count() + pad(c) + 2 + m.chars().count() <= width);
    let mut out = String::new();
    for (cmd, comment) in list {
        let gap = if fits { " ".repeat(pad(cmd)) } else { "\n    ".to_string() };
        out.push_str(&format!("  {cmd}{gap}{}# {comment}{}\n", st.dim, st.reset));
    }
    out
}

/// The help page of one command.
pub fn page(e: &Entry, color: bool, width: usize) -> String {
    let st = Style::new(color);
    let mut out = format!("{}{}{} - {}\n\n", st.name, e.name, st.reset, e.summary);
    out.push_str(&format!("{}Usage:{} {}{}{}\n\n", st.bold, st.reset, st.usage, e.usage, st.reset));
    out.push_str(&wrap(e.about, "  ", width));
    out.push_str(&format!("\n{}Examples:{}\n", st.bold, st.reset));
    out.push_str(&examples(e.examples, &st, width));
    if !e.see.is_empty() {
        let see: Vec<String> = e.see.iter().map(|s| format!("{}{s}{}", st.name, st.reset)).collect();
        out.push_str(&format!("\n{}See also:{} {}\n", st.bold, st.reset, see.join(", ")));
    }
    out
}

/// The overview: every command, grouped, one line each.
pub fn overview(color: bool) -> String {
    let st = Style::new(color);
    let mut out = format!(
        "{}oxsh{} {}: the usability of fish, the data of nu, none of the learning curve\n",
        st.name,
        st.reset,
        env!("CARGO_PKG_VERSION")
    );
    for (group, items) in GROUPS {
        out.push_str(&format!("\n{}{group}{}\n", st.bold, st.reset));
        for (names, desc) in *items {
            let first = names.split(", ").next().unwrap_or(names);
            let desc = if desc.is_empty() { entry(first).map(|e| e.summary).unwrap_or("") } else { desc };
            let pad = 20usize.saturating_sub(names.chars().count()).max(1);
            out.push_str(&format!("  {}{names}{}{}{desc}\n", st.name, st.reset, " ".repeat(pad)));
        }
    }
    let (n, r) = (st.name, st.reset);
    out.push_str(&format!(
        "\nNew here? {n}help tables{r} is a one-minute tour, {n}help config{r} shows your config file\n"
    ));
    out.push_str(&format!("{n}help <command>{r} shows examples, {n}help keys{r} shows keyboard shortcuts\n"));
    out
}

/// A help topic. `extra` is added at the end (the real config path, for `config`).
fn topic(name: &str, color: bool, extra: &str) -> Option<String> {
    let (_, title, text) = TOPICS.iter().find(|t| t.0 == name)?;
    let st = Style::new(color);
    let mut out = format!("{}help {name}{} - {title}\n\n", st.name, st.reset);
    for line in text.lines() {
        if !line.starts_with(' ') && line.ends_with(':') {
            out.push_str(&format!("{}{line}{}\n", st.bold, st.reset));
        } else if let Some(i) = line.find("  # ") {
            out.push_str(&format!("{}{}{}{}\n", &line[..i + 2], st.dim, &line[i + 2..], st.reset));
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    out.push_str(extra);
    Some(out)
}

// ------------------------------------------------------------ the builtin

/// `help [name]`. Returns the exit status.
pub fn help(sh: &Shell, args: &[String]) -> i32 {
    let (color, width) = output_style();
    let text = match args.first().map(String::as_str) {
        None => overview(color),
        Some(name) => match lookup(sh, name, color, width) {
            Ok(t) => t,
            Err(msg) => {
                let _ = writeln!(std::io::stderr(), "oxsh: help: {msg}");
                return 1;
            }
        },
    };
    let mut so = std::io::stdout().lock();
    let _ = so.write_all(text.as_bytes());
    let _ = so.flush();
    0
}

/// The text for `help name`, or an error that says what to try instead.
fn lookup(sh: &Shell, name: &str, color: bool, width: usize) -> Result<String, String> {
    // `help ^ls` is the page of ls; `help ^` is the page about ^ itself
    let name = name.strip_prefix('^').filter(|n| !n.is_empty()).unwrap_or(name);
    if let Some(e) = entry(name) {
        return Ok(page(e, color, width));
    }
    let extra = if name == "config" {
        let p = sh.config_path();
        let state = if p.is_file() { "" } else { " (it doesn't exist yet)" };
        format!("\nYour config file: {}{state}\n", p.display())
    } else {
        String::new()
    };
    if let Some(t) = topic(name, color, &extra) {
        return Ok(t);
    }
    let mut msg = format!("no help for '{name}'");
    if sh.functions.contains_key(name) {
        msg.push_str(": it's a function you defined");
    } else if sh.aliases.contains_key(name) {
        msg.push_str(": it's an alias (type alias to see them)");
    } else if sh.find_command(name).is_some() {
        msg.push_str(&format!(": it's a program, not part of oxsh (try: {name} --help or man {name})"));
    } else if let Some(s) = crate::shell::closest(name, names()) {
        msg.push_str(&format!(" - did you mean '{s}'?"));
    }
    Err(format!("{msg}\n  type help to see every command"))
}

/// `name --help` for a data command: prints its page.
pub fn print_page(name: &str) {
    let (color, width) = output_style();
    if let Some(e) = entry(name) {
        let mut so = std::io::stdout().lock();
        let _ = so.write_all(page(e, color, width).as_bytes());
        let _ = so.flush();
    }
}

// ------------------------------------------------------------ welcome

/// The message shown the first time an interactive oxsh starts.
pub fn welcome_text(color: bool) -> String {
    let st = Style::new(color);
    format!(
        "{n}Welcome to oxsh!{r} Commands you know work as usual, and some give tables. Try:\n  \
         {n}ls | where size > 1mb{r}            {d}# files bigger than 1 MB{r}\n  \
         {n}ps | sort-by mem -r | first 5{r}    {d}# the 5 programs using the most memory{r}\n\
         Type {n}help{r} to see everything, or {n}help tables{r} for a one-minute tour.\n\
         {d}(This message won't show again.){r}\n",
        n = st.name,
        r = st.reset,
        d = st.dim,
    )
}

/// Prints the welcome the very first time an interactive oxsh starts: when the marker
/// file next to the history file doesn't exist yet. People who already have a history
/// (from an older oxsh) don't need it. Nothing is printed if the marker can't be saved,
/// so it never shows twice.
pub fn welcome_once() {
    let (Some(marker), Some(hist)) = (crate::history::welcome_marker(), crate::history::path()) else { return };
    if should_welcome(&marker, &hist) {
        let mut so = std::io::stdout().lock();
        let _ = so.write_all(welcome_text(sys::isatty(1)).as_bytes());
        let _ = so.flush();
    }
}

/// Decides whether to welcome, and creates the marker so it happens only once.
fn should_welcome(marker: &std::path::Path, history: &std::path::Path) -> bool {
    // a history that isn't a normal file (OXSH_HISTFILE=/dev/null) means "save nothing"
    let odd_history = std::fs::metadata(history).is_ok_and(|m| !m.is_file());
    if marker.exists() || odd_history {
        return false;
    }
    if let Some(dir) = marker.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let saved = std::fs::write(marker, "").is_ok();
    let new_user = std::fs::metadata(history).map(|m| m.len() == 0).unwrap_or(true);
    saved && new_user
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::BUILTINS;

    #[test]
    fn every_command_has_a_page() {
        let keywords = ["if", "for", "while", "until", "case", "function"];
        let all = BUILTINS.iter().map(|b| b.0).chain(crate::data::DATA_COMMANDS.iter().map(|d| d.0)).chain(keywords);
        for name in all {
            let e = entry(name).unwrap_or_else(|| panic!("no help page for {name}"));
            assert!((2..=5).contains(&e.examples.len()), "{name}: {} examples", e.examples.len());
            assert!(!e.about.is_empty() && !e.usage.is_empty(), "{name}");
        }
    }

    #[test]
    fn every_page_is_in_the_overview() {
        let listed: Vec<&str> =
            GROUPS.iter().flat_map(|(_, items)| items.iter().flat_map(|(names, _)| names.split(", "))).collect();
        for e in ENTRIES {
            assert!(listed.contains(&e.name), "{} is missing from the overview", e.name);
        }
        for name in &listed {
            assert!(entry(name).is_some(), "the overview lists {name}, which has no page");
        }
        let o = overview(false);
        assert!(o.contains("Tables: filter and shape"));
        assert!(o.ends_with("help <command> shows examples, help keys shows keyboard shortcuts\n"));
    }

    #[test]
    fn examples_are_valid_oxsh() {
        for e in ENTRIES {
            for (cmd, _) in e.examples {
                assert!(crate::parser::parse(cmd).is_ok(), "{}: {cmd}", e.name);
            }
        }
    }

    #[test]
    fn see_also_points_at_real_pages() {
        for e in ENTRIES {
            for s in e.see {
                let target = s.strip_prefix("help ").unwrap_or(s);
                assert!(entry(target).is_some() || TOPICS.iter().any(|t| t.0 == target), "{}: {s}", e.name);
            }
        }
    }

    #[test]
    fn pages_are_plain_without_a_terminal() {
        let p = page(entry("where").unwrap(), false, 80);
        assert!(!p.contains('\x1b'));
        assert!(p.starts_with("where - keep the rows that match\n"));
        assert!(p.contains("Usage: where <column> <operator> <value>"));
        assert!(p.contains("ls | where size > 1mb"));
        assert!(p.lines().all(|l| l.chars().count() <= 80 || l.starts_with("  ")), "{p}");
        assert!(page(entry("where").unwrap(), true, 80).contains("\x1b[1;32mwhere"));
        assert_eq!(entry("until").unwrap().name, "while");
    }

    #[test]
    fn examples_fit_narrow_terminals() {
        let p = page(entry("ls").unwrap(), false, 50);
        assert!(p.contains("  ls -la ~/Downloads\n    # everything in Downloads, with owners\n"), "{p}");
        assert!(p.lines().all(|l| l.chars().count() <= 50 || !l.contains('#')), "{p}");
    }

    #[test]
    fn caret_names() {
        let sh = Shell::new("oxsh".into(), vec![]);
        assert!(lookup(&sh, "^ls", false, 80).unwrap().starts_with("ls - "));
        assert!(lookup(&sh, "^", false, 80).unwrap().starts_with("ls - "));
    }

    #[test]
    fn wrapping() {
        assert_eq!(wrap("aa bb cc", "  ", 7), "  aa bb\n  cc\n");
        assert_eq!(wrap("one\n\ntwo", "", 80), "one\n\ntwo\n");
    }

    #[test]
    fn topics_render() {
        for (name, _, text) in TOPICS {
            assert!(topic(name, false, "").unwrap().contains(text.lines().next().unwrap()));
        }
        assert!(topic("tables", false, "").unwrap().lines().count() <= 18);
        assert!(topic("nope", false, "").is_none());
    }

    #[test]
    fn welcome_shows_once() {
        let d = std::env::temp_dir().join(format!("oxsh-welcome-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (marker, hist) = (d.join("oxsh/welcomed"), d.join("oxsh/history"));
        assert!(should_welcome(&marker, &hist));
        assert!(marker.exists());
        assert!(!should_welcome(&marker, &hist));
        // someone who already used an older oxsh isn't welcomed
        std::fs::remove_file(&marker).unwrap();
        std::fs::write(&hist, "ls\n").unwrap();
        assert!(!should_welcome(&marker, &hist));
        assert!(marker.exists());
        // a history that is a device or folder: no welcome, and no marker next to it
        let odd = d.join("odd");
        std::fs::create_dir_all(odd.join("history")).unwrap();
        assert!(!should_welcome(&odd.join("welcomed"), &odd.join("history")));
        assert!(!odd.join("welcomed").exists());
        std::fs::remove_dir_all(&d).unwrap();
        let w = welcome_text(false);
        assert!((4..=6).contains(&w.lines().count()), "{w}");
        assert!(w.contains("ls | where size > 1mb") && w.contains("ps | sort-by mem -r | first 5"));
    }
}
