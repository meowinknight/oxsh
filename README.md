# oxsh

**The usability of fish. The data of nu. None of the learning curve.**

oxsh is an interactive shell written in Rust. It brings together the two things modern shells do best:

- **Usability, like [fish](https://fishshell.com/).** It's nice to use from the first minute with no setup: syntax highlighting as you type, grey autosuggestions from your history, Tab completion, a git-aware prompt that tells you when a command was slow, safe multi-line paste, readable errors and "did you mean" hints.
- **Data, like [nushell](https://www.nushell.sh/).** `ls`, `ps`, `du`, `sys`, `history` and `open file.json` give you real tables that you filter and sort with plain words: `ls | where size > 10mb | sort-by modified`. File sizes are sizes, dates are dates and durations are durations, and the output is drawn as clean tables.
- **Without nushell's learning curve.** There are no closures, type annotations or new language to learn. Commands you already know (`cd`, `grep`, `git`, `$(…)`, `&&`, `for … do … done`) work the way you expect, and normal programs still get normal text, so `ls | grep` and copy-pasted commands from the internet just work.
- **No dependencies at all.** The line editor, glob matcher, arithmetic evaluator, job control and every system call binding are written from scratch on top of Rust's standard library. `Cargo.toml` has an empty `[dependencies]` section.

```text
meow@arch ~/oxsh (main) ❯ ls src | where size > 25kb | sort-by size -r
╭───┬───────────┬──────┬─────────┬─────────────╮
│ # │ name      │ type │ size    │ modified    │
├───┼───────────┼──────┼─────────┼─────────────┤
│ 0 │ data.rs   │ file │ 63.4 kB │ 2 hours ago │
│ 1 │ parser.rs │ file │ 40.4 kB │ 2 hours ago │
│ 2 │ exec.rs   │ file │ 30.7 kB │ 2 hours ago │
╰───┴───────────┴──────┴─────────┴─────────────╯
meow@arch ~/oxsh (main) ❯ ps | where mem > 500mb | select name mem
╭───┬─────────┬──────────╮
│ # │ name    │ mem      │
├───┼─────────┼──────────┤
│ 0 │ firefox │ 812.4 MB │
╰───┴─────────┴──────────╯
meow@arch ~/oxsh (main) ❯ open package.json | get dependencies
╭─────────┬─────────╮
│ express │ ^4.19.2 │
│ zod     │ ^3.23.8 │
╰─────────┴─────────╯
meow@arch ~/oxsh (main) ❯ ecoh hi
oxsh: unknown command: ecoh (did you mean 'echo'?)
meow@arch ~/oxsh (main) [127] ❯ sleep 100
^Z
oxsh: job 1 'sleep 100' has stopped (fg to resume)
meow@arch ~/oxsh (main) [148] ❯ fg
```

> **Status: early (0.6).** oxsh is young. It's fine for everyday interactive use, the table commands and small scripts. For important scripts, keep using `#!/bin/bash` for now (see [Differences from POSIX sh and bash](#differences-from-posix-sh-and-bash)).

---

## Table of contents

1. [Why another shell?](#why-another-shell)
2. [Installing](#installing)
3. [Using oxsh as your login shell](#using-oxsh-as-your-login-shell)
4. [Command-line usage](#command-line-usage)
5. [The interactive shell](#the-interactive-shell)
   - [The prompt](#the-prompt)
   - [Syntax highlighting](#syntax-highlighting)
   - [Autosuggestions](#autosuggestions)
   - [Tab completion](#tab-completion)
   - [History](#history)
   - [Key bindings](#key-bindings)
   - [Multi-line commands](#multi-line-commands)
   - [Getting help](#getting-help)
6. [Tables and data](#tables-and-data)
   - [Data commands](#data-commands)
   - [where: filtering rows](#where-filtering-rows)
   - [each: a command for every row](#each-a-command-for-every-row)
   - [Where the output goes](#where-the-output-goes)
   - [When ls is a table and when it is the normal ls](#when-ls-is-a-table-and-when-it-is-the-normal-ls)
   - [Recipes](#recipes)
7. [The language](#the-language)
   - [Commands, pipelines and lists](#commands-pipelines-and-lists)
   - [Quoting](#quoting)
   - [Variables](#variables)
   - [Parameter expansion](#parameter-expansion)
   - [Command substitution](#command-substitution)
   - [Arithmetic](#arithmetic)
   - [Word splitting: the rules](#word-splitting-the-rules)
   - [Globbing](#globbing)
   - [Tilde expansion](#tilde-expansion)
   - [Redirections](#redirections)
   - [Here-documents](#here-documents)
   - [Control flow](#control-flow)
   - [Functions](#functions)
   - [Aliases](#aliases)
   - [Comments](#comments)
8. [Builtin commands](#builtin-commands)
9. [Job control](#job-control)
10. [Configuration](#configuration)
11. [Environment variables oxsh uses](#environment-variables-oxsh-uses)
12. [Exit statuses](#exit-statuses)
13. [Differences from POSIX sh and bash](#differences-from-posix-sh-and-bash)
14. [How it works (architecture)](#how-it-works-architecture)
15. [Development](#development)
16. [Roadmap](#roadmap)
17. [FAQ](#faq)

---

## Why another shell?

Because the two best modern shells each make you give something up:

| | Nice to use out of the box | Tables and data | Easy to pick up |
|---|---|---|---|
| bash | ❌ needs a lot of setup | ❌ text only | ✅ |
| zsh | ✅ with plugins | ❌ text only | ✅ |
| fish | ✅ | ❌ text only | ✅ mostly (its own syntax: `set x 1`, `end`) |
| nushell | ✅ | ✅ | ❌ a new language, with types and closures |
| **oxsh** | ✅ | ✅ | ✅ |

**fish** proved that a shell can be pleasant without any configuration. **nushell** proved that a shell's output can be real data instead of text you have to pick apart with `grep`, `awk` and `cut`. But nushell asks you to learn a whole new language first, and fish doesn't do data at all.

oxsh takes **fish's usability** and **nushell's best idea**, tables you can filter and sort, and keeps the data part simple:

- **Plain words.** `where size > 1mb`, `where modified < 1day`, `sort-by mem -r`. There are no closures, no `{|it| …}` and no quoting.
- **Tables only where they help.** `ls | grep x`, `ls > files.txt` and every normal program keep working on text. Tables appear when you look at output on screen or pipe it into a data command.
- **Familiar everything else.** `cd`, `&&`, `$(…)`, `for … do … done`: what you already know works. It even fixes the classic shell foot-gun: `$file` is always one argument, even with spaces in it, so you never need `"$file"` (see [Word splitting: the rules](#word-splitting-the-rules)).

It's also meant as a readable example of how a shell works: about 10,000 lines of commented Rust where you can see every `fork`, `pipe`, `dup2`, `setpgid` and `tcsetpgrp` call. Nothing is hidden inside a library.

---

## Installing

oxsh runs on **Linux** (x86_64; see the [FAQ](#faq) for other platforms). You need a Rust toolchain, 1.85 or newer for edition 2024. Get one from [rustup.rs](https://rustup.rs) if you don't have one.

### From source (recommended for now)

```sh
git clone https://github.com/meowinknight/oxsh
cd oxsh
cargo build --release
./target/release/oxsh          # try it without installing
```

To install the binary to `~/.cargo/bin/oxsh`:

```sh
cargo install --path .
```

Make sure `~/.cargo/bin` is on your `PATH`.

### Directly from GitHub

```sh
cargo install --git https://github.com/meowinknight/oxsh
```

The release binary is under 1 MB and starts instantly. It has no runtime dependencies besides libc.

### Uninstalling

```sh
cargo uninstall oxsh
rm -rf ~/.config/oxsh ~/.local/share/oxsh     # config and history, if you want them gone
```

---

## Using oxsh as your login shell

**Try it inside your current shell first.** Just run `oxsh`, and type `exit` or press Ctrl+D to leave.

To make it the default shell **for your terminal emulator only** (the safest option), set the terminal's "custom command" to the path of `oxsh`. For example:

- **XFCE Terminal:** Preferences → General → "Run a custom command instead of my shell" → `/home/you/.cargo/bin/oxsh`
- **GNOME Terminal:** Preferences → your profile → Command → "Run a custom command instead of my shell"
- **Ghostty:** `command = /home/you/.cargo/bin/oxsh` in `~/.config/ghostty/config`
- **Kitty:** `shell /home/you/.cargo/bin/oxsh` in `kitty.conf`
- **Alacritty:** `[terminal.shell] program = "/home/you/.cargo/bin/oxsh"`

To make it your actual **login shell** (used everywhere, including SSH and TTYs), add it to `/etc/shells` and run `chsh`:

```sh
command -v oxsh | sudo tee -a /etc/shells
chsh -s "$(command -v oxsh)"
```

> ⚠️ oxsh doesn't yet read `/etc/profile` or `~/.profile` in login mode. Environment variables that your system sets up there won't be set. Until it does, the terminal-emulator route above is the better choice: your login session still runs bash or sh, which sets up the environment, and oxsh inherits it.

---

## Command-line usage

```text
oxsh                          interactive shell (when stdin and stdout are a terminal)
oxsh script.oxsh [args...]    run a script; $0 = script.oxsh, $1... = args
oxsh -c 'commands' [name [args...]]
                              run commands; $0 = name, $1... = args
oxsh -n script.oxsh           parse only: report syntax errors without running anything
oxsh -i                       force interactive mode
command | oxsh                read commands from stdin
oxsh --version | --help
```

Examples:

```sh
oxsh -c 'echo $0 got $# args: "$@"' myname a 'b c'
# → myname got 2 args: a b c

oxsh -n deploy.oxsh && echo "syntax OK"

echo 'for i in 1 2 3; do echo $i; done' | oxsh
```

A script's exit status is the status of its last command, or the argument to `exit`. A **syntax error anywhere in a script stops the whole script before anything runs** and gives status 2. oxsh parses the whole file first, so a typo on line 200 doesn't leave lines 1 to 199 half-done.

`#!/usr/bin/env oxsh` works as a shebang line. In oxsh, `#` starts a comment, so the line is ignored when the script runs.

---

## The interactive shell

### The prompt

The default prompt shows:

```text
user@host ~/path/to/dir (branch) [1] took 4s ❯
```

| Part | Meaning |
|---|---|
| `user@host` | green |
| `~/path/to/dir` | cyan; your home directory is shown as `~` |
| `(branch)` | magenta; the current git branch, or a short commit hash when HEAD is detached. It's found by reading `.git/HEAD` directly, so it costs nothing and never starts `git`. Works in worktrees and submodules too. |
| `[1]` | red; the exit status of the last command, shown only when it's not 0 |
| `took 4s` | yellow; how long the last command took, shown only when it took 3 seconds or more (`took 2m 5s`, `took 1h 3m`). Set `OXSH_SLOW=10` in your config to show it only after 10 seconds, or `OXSH_SLOW=0` to never show it. |
| `❯` | green after success, red after failure; becomes `#` when you're root |

To use your own prompt, define a function named `oxsh_prompt` in your config. Whatever it prints becomes the prompt, and `$?` inside it is still the last command's status:

```sh
oxsh_prompt() {
    if [ $? -eq 0 ]; then c=32; else c=31; fi
    printf '\033[36m%s\033[0m \033[%sm$\033[0m ' "$PWD" "$c"
}
```

The function runs like a command substitution (in a forked copy of the shell), so it can't change your shell's variables by accident.

`$OXSH_DURATION` holds how many whole seconds the last command took (0 after an empty line or Ctrl+C), so your own prompt can show it too:

```sh
oxsh_prompt() {
    took=''
    if [ "${OXSH_DURATION:-0}" -ge 5 ]; then took=" (${OXSH_DURATION}s)"; fi
    printf '%s%s $ ' "$PWD" "$took"
}
```

**Missing newline marker.** If a command's output doesn't end with a newline (`printf hi`), oxsh prints a reverse-video `⏎` after it and starts the prompt on a fresh line, the same way zsh and fish do. Without this, the prompt would be glued to the end of the output and the line editor would get confused about where it is.

### Syntax highlighting

The command line is colored as you type:

| Color | What |
|---|---|
| green | a command that exists: builtin, function, alias or a program on `PATH` |
| **red** | a command that **doesn't** exist, so you see typos before pressing Enter. While you're still typing the first word, it stays green as long as some command starts with what you've typed. |
| magenta | keywords: `if`, `then`, `for`, `while`, `case`, `{`, … |
| yellow | quoted strings |
| cyan | variables: `$HOME`, `${x:-y}`, `$(...)`, and `NAME=` in assignments |
| blue | operators: `\|`, `&&`, `;`, `>`, `2>&1`, … |
| light grey | options (`-l`, `--all`) |
| dark grey | comments and autosuggestions |
| <u>underlined</u> | an argument that is a file or folder that exists: `cat notes.txt`, `cd ~/src`, `ls '../my dir'`. Paths relative to the current folder and `~/` paths count. A name you're still typing is underlined once it's complete. Words with wildcards (`*.txt`) or variables (`$HOME/x`) aren't checked. |

Colors use the 16 standard ANSI colors, so they follow your terminal's color scheme.

### Autosuggestions

As you type, oxsh shows the rest of a matching command in grey after the cursor:

```text
❯ git pu█sh origin main          (grey part = suggestion)
```

Suggestions come from:
1. **History**: the newest entry that starts with exactly what you've typed.
2. **Completion**: when there's no history match and the current word has exactly one possible completion, the rest of that word.

| Key | Action |
|---|---|
| **→** (Right), **End**, **Ctrl+F**, **Ctrl+E** | accept the whole suggestion (when the cursor is at the end of the line) |
| **Alt+F**, **Ctrl+→** | accept the next word of the suggestion |
| keep typing | the suggestion updates or disappears |

### Tab completion

**Tab** completes the word under the cursor:

- **In command position** (the first word, or after `|`, `;`, `&&`, `if`, `then`, `do`, …): builtins, functions, aliases and every executable on `PATH`. The `PATH` list is cached and refreshed every 5 seconds or when `PATH` changes.
- **Paths**: anything containing `/`, starting with `.` or `~`, or not in command position. Directories get a trailing `/` so you can keep tabbing deeper. In command position, only executables and directories are offered.
- **Variables**: a word starting with `$` completes to variable names.
- **Folders after `cd`**: only directories are offered.
- **Column names** after `| where `, `| sort-by `, `| select `, `| reject `, `| get ` and `| count-by `, and after `{` in an `each` command, when oxsh can tell which columns will arrive there without running anything: the pipeline starts with `ls` (with `-l`: mode, user, group, target too), `ps`, `du`, `sys`, `history` or `open` on a `.csv`, `.tsv` or `.json` file (oxsh reads the file's header line or top-level keys), followed by data commands. `select`, `reject` and `count-by` change the columns along the way, so `ls | select name size | sort-by ` offers `name` and `size`. When the columns can't be known (after `get`, `from`, or a normal program), Tab completes file names as usual.
- **Operators** after `where <column> `: `==`, `!=`, `<`, `<=`, `>`, `>=`, `=~`, `!~`, `starts-with`, `ends-with`.
- **Sub-words**: the formats after `from ` and `to `, `sum`/`avg`/`min`/`max` after `math `, `columns` after `detect `, and help pages after `help `.

```text
❯ ls | where s⇥          →  ls | where size 
❯ ls | where size ⇥      →  ==  !=  <  <=  >  >=  =~  !~  starts-with  ends-with
❯ open people.csv | sort-by ⇥
name  age  city
❯ ls | each echo {n⇥     →  ls | each echo {name}
```

Behavior:
- **One match** → it's inserted, followed by a space, or by `/` for a directory.
- **Several matches with a longer common prefix** → the common prefix is inserted.
- **Several matches, nothing more in common** → they're listed in columns below the prompt, up to 200, with "... and N more" after that.
- **No matches** → the terminal bell rings.

Special characters in completed names (spaces, quotes, `$`, `*`, parentheses, …) are escaped with backslashes automatically: `my file.txt` becomes `my\ file.txt`. Hidden files are only offered when you've typed a leading `.`.

### History

- Every command you run is saved to `~/.local/share/oxsh/history` (or `$XDG_DATA_HOME/oxsh/history`), one per line, together with **when it started, how long it took and its exit status**. Multi-line commands are stored on one line, with newlines written as `\n`.
- It's written **immediately**: once when a command starts and once more when it finishes, so several open terminals all add to the same history, and a command is kept even if it never finishes (`exec vim`, or a terminal that's closed while it runs).
- **The file format**: `\@1734790000 3 0 git push` means "started at Unix time 1734790000, ran 3 seconds, status 0". The line written when a command starts has `-` for the duration and status (`\@1734790000 - - git push`); when the file is read, the line written when it finished takes its place. Lines without the `\@` prefix are commands saved by oxsh before 0.5.0; they still load and are kept exactly as they are (also when the file is trimmed), so an old history file keeps working (those entries just have no time, duration or status).
- **Commands that start with a space are not saved**, which is handy for commands containing secrets. Repeating the previous command doesn't add a duplicate.
- oxsh keeps the newest 10,000 entries. The file is trimmed to them on startup once it has grown past 20,000 lines.
- `history -c` clears it (both in memory and on disk).
- `history` shows it **as a table** with the columns `command`, `when`, `duration` and `status`, so you can filter it like any other data. The command that's running right now (the `history` command itself) is in it too, with no duration or status yet. Piped into a normal program or sent to a file, `history` is the old numbered list, so `history | grep git` still works.

```sh
history | where command starts-with docker     # every docker command
history | last 10                              # the last 10 commands
history | where status > 0 | last 5            # the last 5 that failed
history | where when < 1day | count-by status  # how today went
history | sort-by duration -r | first 5        # the slowest commands
history | where when < 1hr | get command > recent.txt
```

```text
❯ history | where command starts-with cargo | last 3
╭───┬───────────────────────┬─────────────┬──────────┬────────╮
│ # │ command               │ when        │ duration │ status │
├───┼───────────────────────┼─────────────┼──────────┼────────┤
│ 0 │ cargo build --release │ 2 days ago  │      42s │      0 │
│ 1 │ cargo test            │ 3 mins ago  │      12s │    101 │
│ 2 │ cargo test            │ 20 secs ago │       9s │      0 │
╰───┴───────────────────────┴─────────────┴──────────┴────────╯
```
- Set `OXSH_HISTFILE=/some/path` to use a different file.

**Searching history:**

| Key | Action |
|---|---|
| **↑** / **Ctrl+P** | the previous command **that starts with what you've typed** (fish-style prefix search). With an empty line, plain previous command. Duplicates are skipped. |
| **↓** / **Ctrl+N** | the next one; past the newest, back to what you'd typed |
| **Ctrl+R** | incremental search: type any part of a command, press Ctrl+R again for older matches and Ctrl+S for newer ones, Enter to run, Esc/Ctrl+G to cancel, any other key to edit the match |

### Key bindings

Emacs/readline-style bindings, the same as bash, zsh and fish defaults. `help keys` shows this list in the shell:

| Key | Action |
|---|---|
| **Enter** | run the command (or continue on the next line if it's incomplete) |
| **Ctrl+C** | discard the line; status becomes 130 |
| **Ctrl+D** | on an empty line: exit (warns once if there are stopped jobs). Otherwise: delete the character under the cursor |
| **←** / **Ctrl+B** | move left |
| **→** / **Ctrl+F** | move right (or accept the suggestion at end of line) |
| **Home** / **Ctrl+A** | start of line |
| **End** / **Ctrl+E** | end of line (or accept the suggestion) |
| **Alt+B** / **Ctrl+←** / **Alt+←** | back one word |
| **Alt+F** / **Ctrl+→** / **Alt+→** | forward one word (or accept one word of the suggestion) |
| **Backspace** / **Ctrl+H** | delete the character before the cursor |
| **Delete** | delete the character under the cursor |
| **Ctrl+W** | delete the previous whitespace-separated word |
| **Alt+Backspace** | delete the previous word (stops at punctuation like `/`) |
| **Alt+D** | delete the next word |
| **Ctrl+K** | delete to end of line |
| **Ctrl+U** | delete to start of line |
| **Ctrl+Y** | paste (yank) the last deleted text |
| **Ctrl+T** | swap the two characters before the cursor |
| **Ctrl+L** | clear the screen |
| **Ctrl+Z** / **Ctrl+_** | undo the last change. Letters typed in a row are undone together; up to 100 steps per line |
| **Alt+S** | add `sudo ` to the start of the line, or take it away if it's already there. On an empty line: the previous command with `sudo ` in front |
| **Alt+.** | insert the last word of the previous command (`cp notes.txt backup/` gives `backup/`). Press it again to swap in the last word of the command before that, and so on |
| **Alt+E** / **Ctrl+X Ctrl+E** | open the line in your editor: `$VISUAL`, else `$EDITOR`, else `nano` or `vi`. Save and quit, and what you saved becomes the line, ready to check and run with Enter. Quitting with an error (`:cq` in vim) keeps the line as it was |
| **Tab** | complete |
| **↑ ↓ Ctrl+P Ctrl+N Ctrl+R** | history (see above) |

Long lines wrap across several rows and stay editable. A lone **Esc** is told apart from an escape sequence (arrow keys and so on) by waiting 30 ms for more bytes. On a prompt, Ctrl+Z is undo; while a program runs, it still stops the program (see [Job control](#job-control)).

**Pasting is safe.** oxsh turns on your terminal's *bracketed paste* mode while you edit a line (and off before a command runs), so it can tell pasted text from typing. Pasted text goes into the line exactly as it is, at the cursor: tabs are inserted instead of starting completion, and newlines don't run anything. A whole script pasted from a web page lands in the line, shown with a dim `↵` for each line break and a dim `⇥` for each tab, and runs only when you press Enter. Ctrl+Z takes a paste back out in one step.

**Editing in your editor.** Alt+E writes the line to a temporary file (only you can read it, and it's deleted afterwards), runs your editor on it with the terminal back in its normal mode, and puts the result in the line without running it. The editor setting can have options, like `export VISUAL='code --wait'`. Ctrl+C works inside the editor; Ctrl+Z doesn't, because the shell is waiting for the editor to finish.

### Multi-line commands

If what you typed isn't complete yet, such as an open quote, an `if` without `fi`, a trailing `|` or `&&`, or a line ending in `\`, oxsh shows a `…` continuation prompt and keeps reading:

```text
❯ for f in *.txt
… do
…     wc -l $f
… done
```

The whole thing is saved as **one** history entry. When you recall it, the line breaks show as a dim `↵`. Ctrl+C on a continuation line throws away the whole command. Pasting several lines at once puts them all in one line to edit (see [pasting](#key-bindings)), and Alt+E opens it in your editor.

### Getting help

oxsh explains itself, so you don't need this README to get going:

| Type | You get |
|---|---|
| `help` | every command, grouped (Files, Programs, Tables: filter and shape, Text and files, Shell, Scripting), one line each |
| `help where` | a page for one command: what it does, its usage, a few sentences in plain words, 2 to 5 examples with comments, and related commands. Every builtin and data command has one, and so do `if`, `for`, `while`, `case` and `function`. |
| `help keys` | every keyboard shortcut of the line editor |
| `help tables` | a one-minute crash course on tables: `where`, `sort-by`, `first`, `get`, `each` |
| `help config` | where your config file is (and whether it exists yet), with examples of aliases, functions and a prompt |
| `where --help` | the same page as `help where`, for every data command that isn't also a normal program. `ls --help`, `ps --help`, `du --help`, `uniq --help` and `last --help` still show the normal programs' help. |

Pages are colored on a terminal and plain text anywhere else (`help where | less` works). Tab completes the word after `help`. A name `help` doesn't know gets a suggestion: `oxsh: help: no help for 'wher' - did you mean 'where'?`, and for a program like `git` it tells you to try `git --help` or `man git`.

**Errors teach too.** A data command used the wrong way ends its message with where to read more, and typos get a "did you mean":

```text
oxsh: where: usage: where <column> <op> <value> ... (try: help where)
oxsh: where: no column 'sise' - did you mean 'size'?
oxsh: from: unknown format 'jsno' - did you mean 'json'?
oxsh: math: unknown operation 'summ' - did you mean 'sum'?
oxsh: where: no column 'size': the input is plain text (lines), not a table
  use it for the whole line: where it > 1mb
  to make it a table, use detect columns, from csv or from json first
```

**A one-time welcome.** The very first time you start oxsh interactively, it prints a five-line welcome with two commands to try (`ls | where size > 1mb`, `ps | sort-by mem -r | first 5`) and a pointer to `help`. It never shows again: a `welcomed` file is saved next to the history file (`~/.local/share/oxsh/welcomed`). Scripts and `oxsh -c` never show it, and if you already have a history from an older oxsh you won't see it either.

---

## Tables and data

Some commands produce **data** instead of text: lists, records and tables with typed values. The types are text, numbers, file sizes, dates, durations and true/false. Other commands filter, sort and reshape that data. You chain them with `|`, just like normal commands:

```sh
ls                                        # a table of files
ls | where size > 1mb                     # only the big ones
ls | sort-by modified -r | first 5        # the 5 newest
ls | where name =~ .rs | get name         # just the names of .rs files
ps | where mem > 200mb | sort-by mem -r   # memory hogs
open data.json | get users.0.name         # dig into a JSON file
open sales.csv | where amount > 100 | to json > big-sales.json
ps | count-by user                        # how many processes each user runs
du | sort-by size -r                      # what takes the space here
history | where command =~ git            # the commands you ran are a table too
ls | where name ends-with .bak | each rm {name}   # run a command for every row
sys                                       # os, uptime, memory, load
```

In a terminal, data is drawn as a table:

```text
❯ ls -l src | first 2
╭───┬──────────┬──────┬────────┬─────────────┬───────────┬──────┬───────╮
│ # │ name     │ type │ size   │ modified    │ mode      │ user │ group │
├───┼──────────┼──────┼────────┼─────────────┼───────────┼──────┼───────┤
│ 0 │ arith.rs │ file │ 7.8 kB │ 2 hours ago │ rw-r--r-- │ meow │ meow  │
│ 1 │ ast.rs   │ file │ 3.8 kB │ 2 hours ago │ rw-r--r-- │ meow │ meow  │
╰───┴──────────┴──────┴────────┴─────────────┴───────────┴──────┴───────╯
```

Tables always fit your terminal. Long columns are shortened with `…`, and if that's not enough, the last columns are replaced by a `…` column (use `select` to pick the ones you want). Directory names are blue, symlinks cyan, sizes cyan and dates magenta.

A single **record** (one row, e.g. `ls | first`) is shown as a two-column key/value table. A **list** (e.g. `ls | get name`) is shown with its index. Text is printed as it is.

### Data commands

| Command | What it does |
|---|---|
| `ls [-a] [-l] [-t] [-S] [-r] [-d] [paths…]` | files as a table: name, type, size, modified. `-l` adds mode, user, group (and target for symlinks). `-a` shows hidden files, `-t` sorts by time, `-S` by size, `-r` reverses. |
| `ps` | processes: pid, ppid, name, status, user, cpu, mem, time, command (read from `/proc`). `cpu` is the percent of one CPU used right now (measured over 0.2 seconds), `time` the CPU time used so far. |
| `open file [--raw]` | reads a file: `.json`, `.csv` and `.tsv` become data, anything else is text. `--raw` always gives text. |
| `sys` | facts about this machine as a record: host, os, kernel, uptime, cpus, load (1-minute average), memory, memory_used, memory_free, and swap, swap_used if you have swap. Anything that can't be read is left out. |
| `history` | the commands you ran: command, when (the time it started), duration and status. It's a builtin: a table on the terminal or into a data command, the old numbered text into a normal program or a file. Commands from before 0.5.0 have only the command. |
| `du [paths…]` | disk usage: name and size, where the size of a folder is the total length of all files inside it (symlinks aren't followed, hard-linked files count once). With no paths, every entry of the current folder, hidden ones too. Unreadable folders are skipped, with a note saying how many. |
| `where <column> <op> <value>` | keeps the rows that match ([details below](#where-filtering-rows)) |
| `select col…` | keeps only these columns, in this order |
| `reject col…` | drops these columns |
| `sort-by [col] [-r]` | sorts by a column (or by the values, for a plain list). Numbers, sizes and dates sort as numbers, text alphabetically (ignoring case). Empty values go last. `-r` reverses (empty values still go last). |
| `reverse` | reverses the order |
| `first [n]`, `last [n]` | without `n`: the first/last row itself; with `n`: a table of the first/last n rows |
| `skip [n]` | drops the first n rows (default 1) |
| `get path` | `get name` → the name column as a list; `get 0` → the first row; `get users.0.email` → digs into nested data |
| `length` | the number of rows (or of lines, for text; empty text is 0) |
| `uniq` | removes duplicate rows |
| `count-by [col]` | each distinct value of a column and how many rows had it, most common first: `ps \| count-by user`. Without a column it counts the values of a plain list, or the lines of text: `cat log \| count-by`. |
| `each command` | runs a command once for every row, with `{col}` replaced by that row's value ([details below](#each-a-command-for-every-row)) |
| `columns` | the column names |
| `describe` | what kind of data it is: `table<name: string, size: filesize> (9 rows)` |
| `math sum\|avg\|min\|max` | over a list of numbers, sizes or durations: `ls \| get size \| math sum`. Empty values are skipped; the sum of nothing is 0. |
| `lines` | splits text into a list of lines |
| `detect columns` | turns column-aligned text into a table, using the first line's words as headers (the last column gets the rest of each line): `ps aux \| detect columns` |
| `from json\|csv\|tsv\|lines` | parses text into data |
| `to json [-r]\|csv\|tsv\|md\|text` | turns data into text. JSON is indented unless you use `-r`; `md` makes a Markdown table. |
| *any of these* `--help` | the command's help page, the same as `help where` (except `ls`, `ps`, `du`, `uniq` and `last`, whose `--help` is the normal program's) |

`help` lists all of them, `help where` (or `where --help`) shows a command's page with examples, `help tables` is a one-minute crash course, and `type where` tells you a name is a data command.

**Text goes in too.** When a normal program's output is piped into a data command, each line becomes a row, so these work:

```sh
cat names.txt | sort-by | uniq | length
seq 1 100 | math sum                       # → 5050
git log --format=%an | sort-by | uniq | length   # how many people committed
curl -s https://api.github.com/repos/meowinknight/oxsh | from json | get stargazers_count
```

### where: filtering rows

```text
where <column> <operator> <value>
```

| Operator | Meaning |
|---|---|
| `==` (or `=`), `!=` | equal, not equal |
| `<`, `<=`, `>`, `>=` | less, greater (numbers, sizes and dates compare as numbers, text alphabetically) |
| `=~`, `!~` | contains / doesn't contain the text |
| `starts-with`, `ends-with` | text starts / ends with |

The value is read **as the same kind of thing as the column**, so you can write what you mean:

| Column type | Write values like | Example |
|---|---|---|
| size | `500`, `10kb`, `1.5mb`, `2gb`, `4gib` (kb = 1000 bytes, kib = 1024) | `where size > 100mb` |
| date | an **age**: `30s`, `10min`, `2hr`, `3day`, `1wk`, `6month`, `1yr`, or a date: `2026-01-31`, `2026-01-31 14:00` | `where modified < 1day` (changed in the last day), `where modified > 1yr` (older than a year) |
| duration | `45s`, `10min`, `2hr`, `3day`, `1wk`, combinations like `1h30m` or `"3m 20s"` (the way tables show them), or a number of seconds | `where time > 1min`, `sys \| where uptime > 1day` |
| number | `42`, `-3`, `2.5` | `where pid == 1` |
| text | anything | `where name =~ .rs`, `where status == running` |
| true/false | `true`, `false` | `where enabled == true` |

For a plain list (not a table), use `it` as the column: `lines | where it =~ error`.

Inside `where`, the `>` and `<` right after the column name are **comparisons, not redirections**, so `where size > 1mb` needs no quotes. That's the only place oxsh treats them specially. A later `>` still redirects: `ls | where size > 1mb > big-files.txt`.

If something's wrong you get a plain message, never a crash, and misspelled column names get a suggestion:

```text
oxsh: where: no column 'sise' - did you mean 'size'?
oxsh: where: no column 'xyz' (columns: name, type, size, modified)
oxsh: where: can't compare filesize with 'big' (expected a size like 10kb or 2mb)
```

`select`, `reject`, `sort-by`, `get`, `each` and `count-by` suggest column names the same way.

### each: a command for every row

```text
each <command with {column} placeholders>
```

`each` runs a normal command once per row. `{name}` is replaced by the row's `name`, and `{}` by the whole item, which is what you want for plain lists:

```sh
ls | where size > 1gb | each rm {name}
open people.csv | each echo {name} is {age}
ls | get name | each echo found {}
ls | where name ends-with .png | each convert {name} {name}.jpg
```

- **Odd names are safe.** Each value goes into the command as exactly one argument, so file names with spaces, quotes, `;` or `$` can't break the command or run anything. One thing to know: a value that starts with `-` still looks like an option to the program, so for files you don't know write `each rm -- {name}`.
- **Pipes and redirections:** put the whole command in quotes, and each value is quoted for you: `ls | each 'wc -l {name} >> counts.txt'`. This works with or without quotes around the placeholders (`each 'echo "file: {name}"'`).
- **Values are plain text:** sizes in bytes, dates as `2026-12-21 14:03:09`, durations in seconds.
- The commands print as usual. `each` stops at Ctrl+C, and its status is 1 if any run failed.
- Mistakes are caught before anything runs: `oxsh: each: no column 'nmae' - did you mean 'name'?`.

### Where the output goes

A data command looks at where its output is going:

| Output goes to | You get |
|---|---|
| another data command (`ls \| where …`) | the data itself, with types intact |
| a terminal | a table (sizes like `4.2 kB`, dates like `3 hours ago`, durations like `3m 20s`) |
| anything else: a file, a normal program, `$(…)` | **plain text**: one value per line for lists, aligned columns with a header for tables, sizes in bytes, dates as `2026-12-21 14:03:09`, durations in seconds |

So you can always hand results to normal tools:

```sh
ls | where size > 100mb | get name | xargs rm -i
for f in $(ls | where modified < 1hr | get name); do cp $f backup/; done
ps | where name == firefox | get pid | xargs kill
ls | sort-by size -r | first 10 > biggest.txt
```

Use `to json`, `to csv` or `to md` when you want a specific format.

### When ls is a table and when it is the normal ls

`ls`, `ps`, `du`, `uniq` and `last` are also normal programs, and lots of habits and scripts depend on them. oxsh picks the version you obviously want:

- **`ls`, `ps` and `du` give tables** when their output goes to the terminal or into another data command, and their options are ones the table version understands (`ls -l -a -t -S -r -d`, any combination; `ps` with no options; `du` with paths but no options).
- **Otherwise they're the normal programs:** `ls | grep foo`, `ls | wc -l`, `ls > files.txt`, `ls -1`, `ls --color`, `ps aux`, `du -sh *`.
- **`uniq` and `last`** are the data versions only when data is piped into them (`ls | last 3`). `sort file | uniq` is the normal `uniq`, and `last` alone is the login history.
- **`history`** is a builtin, not a program, but it works the same way: a table on the terminal or into a data command (`history | where …`), the numbered list it always was into a normal program or a file (`history | grep git`, `history > old.txt`). `history -c` clears it.
- **`^name` always runs the normal program**, like in nushell: `^ls`, `^ps -ef`. It also skips functions and aliases with that name.
- A function or alias with the same name always wins.

### Recipes

```sh
# biggest files in this folder
ls | sort-by size -r | first 10

# what changed today
ls -a | where modified < 1day

# how much space all the .log files take
ls | where name ends-with .log | get size | math sum

# folders only, newest first
ls -t | where type == dir

# who is using memory, and who is using the CPU right now
ps | sort-by mem -r | first 5 | select name mem
ps | sort-by cpu -r | first 5 | select name cpu time

# how many processes each user runs
ps | count-by user

# what did I run yesterday that failed? and which commands are slow?
history | where when < 2day | where status > 0
history | sort-by duration -r | first 10 | select command duration

# the biggest folders here, and the 5 biggest in your home
du | sort-by size -r
du ~/* | sort-by size -r | first 5

# delete old logs, one rm per file
ls | where name ends-with .log | where modified > 1wk | each rm {name}

# the most common lines in a log
cat app.log | count-by | first 10

# is this machine short on memory?
sys | select memory memory_free load uptime

# zombie processes
ps | where status == zombie

# JSON: pretty-print, dig in, convert
open package.json | get dependencies
curl -s https://api.github.com/users/meowinknight | from json | select login public_repos
open data.csv | to json > data.json

# turn any column-aligned output into a table
ps aux | detect columns | sort-by %CPU -r | first 5 | select USER %CPU COMMAND

# forgot how a command works? every one has a page with examples
help sort-by
count-by --help
```

---

## The language

For everything that isn't a data command, oxsh uses the familiar `sh`/bash syntax, with a few deliberate improvements (see [Word splitting](#word-splitting-the-rules) and [Differences](#differences-from-posix-sh-and-bash)). If you've used bash, you already know it, and nothing new is needed to get started.

### Commands, pipelines and lists

```sh
cmd arg1 arg2                 # simple command
cmd1 | cmd2 | cmd3            # pipeline: stdout of each feeds stdin of the next
! cmd                         # negate the exit status (0 ↔ 1)
cmd1 && cmd2                  # run cmd2 only if cmd1 succeeded
cmd1 || cmd2                  # run cmd2 only if cmd1 failed
cmd1 ; cmd2                   # run one after the other (a newline works the same)
cmd &                         # run in the background
NAME=value cmd                # set NAME in cmd's environment only (works for builtins,
                              #   functions and data commands too: X=1 eval 'echo $X')
NAME=value                    # set a shell variable
```

`&&` and `||` have equal precedence and are evaluated left to right, as in POSIX: `a && b || c` means "c if a or b failed".

The status of a pipeline is the status of its **last** command. Every stage of a pipeline runs in its own process, including builtins and loops, so `echo x | read v` doesn't set `v` in the main shell (same as bash).

### Quoting

| Syntax | Meaning |
|---|---|
| `'text'` | completely literal: no expansions, no escapes. Can't contain `'`. |
| `"text"` | `$var`, `${…}`, `$(…)`, `` `…` `` and `$((…))` are expanded; `\` escapes only `$ ` `` ` `` `" \` and newline. No globbing. |
| `\c` | outside quotes, makes any one character literal. `\` + newline continues the line. |

```sh
echo 'it costs $5'            # → it costs $5
echo "home is $HOME"          # → home is /home/you
echo don\'t                   # → don't
echo "a 'nested' quote"       # → a 'nested' quote
echo 'it'\''s'                # → it's   (the classic way to put ' inside '…')
```

### Variables

```sh
name=world                    # no spaces around =
echo "hello $name"            # → hello world
echo "${name}wide"            # braces separate the name from following text
export EDITOR=nvim            # also put it in the environment of child processes
export name                   # export an existing variable
unset name                    # remove it
```

Variable names are letters, digits and `_`, and don't start with a digit. Variables inherited from the environment are automatically exported. `set` with no arguments lists all variables; `export` with no arguments lists the exported ones in a form you can paste back in.

**Special parameters:**

| Name | Value |
|---|---|
| `$0` | the shell or script name |
| `$1` … `$9`, `${10}` … | positional parameters (script or function arguments) |
| `$#` | how many positional parameters there are |
| `$@` | all positional parameters; `"$@"` gives each one as a separate argument (use this one) |
| `$*` | all positional parameters joined with spaces into one string |
| `$?` | exit status of the last command |
| `$$` | the shell's process id |
| `$!` | process id of the last background job |
| `$RANDOM` | a random number from 0 to 32767 |

**Variables oxsh sets:** `PWD`, `OLDPWD` (updated by `cd`), `SHLVL` (incremented in each nested oxsh), `OXSH_VERSION`, and `PATH` (a sensible default if it's missing from the environment).

### Parameter expansion

| Syntax | Result |
|---|---|
| `$name`, `${name}` | the value, or empty if unset |
| `${name:-word}` | the value, or `word` if `name` is unset or empty (`word` is itself expanded) |
| `${#name}` | the length of the value in characters |

```sh
echo "editor: ${EDITOR:-vi}"
echo "${#HOME} chars"
greeting=${1:-hello}
```

### Command substitution

`$(command)` runs `command` and is replaced by its output, with trailing newlines removed. The old backtick form `` `command` `` works too, but `$(…)` nests cleanly:

```sh
today=$(date +%F)
echo "there are $(ls | wc -l) files in $(basename $(pwd))"
x=$(false); echo $?           # → 1: an assignment gets the status of its $(…)
```

The command runs in a forked copy of the shell, so it sees your functions and variables but can't change them.

### Arithmetic

`$((expression))` evaluates integer arithmetic (64-bit, signed):

```sh
echo $((2 + 3 * 4))           # → 14
n=5; echo $((n * 2))          # → 10: inside $((…)), bare names are variables
echo $(( (1 + 2) ** 3 ))      # → 27
echo $((0xff)) $((017))       # → 255 15  (hex and octal literals)
echo $((n > 3 ? 100 : 0))     # → 100
```

Supported operators, from lowest to highest precedence:

| Operators | |
|---|---|
| `?:` | ternary |
| `\|\|` | logical or |
| `&&` | logical and |
| `\|` `^` `&` | bitwise or, xor, and |
| `==` `!=` | equality |
| `<` `<=` `>` `>=` | comparison (1 or 0) |
| `<<` `>>` | shifts |
| `+` `-` | add, subtract |
| `*` `/` `%` | multiply, divide (truncating), remainder |
| `**` | power (right-associative) |
| `-` `+` `!` `~` | unary minus, plus, logical not, bitwise not |
| `( )` | grouping |

Unset or empty variables count as 0. Division by zero, overflow in `**`, and non-numeric variables are errors: the error is printed and the command doesn't run. Assignment operators inside `$((…))` (`x += 1`) are **not** supported; write `x=$((x + 1))`.

### Word splitting: the rules

This is the one place where oxsh **deliberately differs** from POSIX shells, to remove their best-known foot-gun.

In bash and sh, an unquoted `$var` is split on whitespace and then glob-expanded, so `rm $file` with `file="my notes.txt"` tries to delete `my` and `notes.txt`. Everyone learns to write `"$var"` everywhere.

In oxsh:

| Expansion | Unquoted | Quoted |
|---|---|---|
| `$var`, `${…}` | **one argument, never split, never globbed** (empty → no argument) | one argument (empty → empty argument) |
| `$(cmd)`, `` `cmd` `` | **split on whitespace** into several arguments | one argument |
| `$((…))` | one argument | one argument |
| `$@` | one argument per parameter | `"$@"`: one argument per parameter |
| `$*` | one argument per parameter | `"$*"`: all joined with spaces |
| `*.txt` written literally | glob-expanded | not expanded |

```sh
file="my notes.txt"
touch $file                   # creates ONE file, "my notes.txt"
pattern='*.txt'
echo $pattern                 # → *.txt  (variables are never globbed)
for w in $(echo a b c); do echo $w; done     # → a, b, c on separate lines
for line in "$(cat list)"; do …              # whole output as one item
empty=
printf '[%s]' $empty x        # → [x]: an unquoted empty variable disappears
printf '[%s]' "$empty" x      # → [][x]
```

Why is `$(…)` still split? Because `for f in $(ls)` and `kill $(pgrep foo)` are extremely common and that's what people want. Why aren't variables split? Because when you put a list in a variable and want it split, you can still do it on purpose with `set -- $(echo $list)` or a `for` over `$(…)`. An accidental split of a filename is never what you want.

Quote characters inside an argument are removed (`"a"'b'c` → `abc`), as usual.

### Globbing

Unquoted wildcard characters in the words **you type** expand to matching file names, sorted:

| Pattern | Matches |
|---|---|
| `*` | any run of characters (not `/`) |
| `?` | exactly one character |
| `[abc]`, `[a-z]` | one character from the set or range |
| `[!abc]`, `[^abc]` | one character **not** in the set |
| `**` | any number of directories (recursive): `src/**/*.rs` |
| `\*` | a literal `*` |

- Files starting with `.` are only matched when the pattern part starts with `.`, so `*` doesn't match `.git`, but `.*` does.
- **A pattern that matches nothing is left as it is** (like bash without `failglob` or `nullglob`): `ls *.nope` passes `*.nope` to `ls`, which reports the missing file itself.
- Quoted wildcards are literal: `echo '*'`, `echo "*.txt"`.
- Patterns in `case` use the same matcher, but against strings instead of files.

### Tilde expansion

A word starting with `~` has it replaced by your home directory (`$HOME`): `~` → `/home/you`, `~/src` → `/home/you/src`. Only at the start of a word, and only unquoted. `~otheruser` is not supported. Globs after a tilde still work: `ls ~/src/*.rs`.

### Redirections

| Syntax | Effect |
|---|---|
| `< file` | read stdin from file |
| `> file` | write stdout to file (truncate) |
| `>> file` | append stdout to file |
| `>\| file` | same as `>` |
| `2> file` | write stderr to file (any fd number can go before the operator) |
| `2>&1` | make fd 2 a copy of fd 1 ("stderr goes where stdout goes") |
| `>&2` | stdout goes where stderr goes (print to stderr) |
| `<&3` | stdin from fd 3 |
| `2>&-` | close fd 2 |
| `&> file` | stdout **and** stderr to file |
| `&>> file` | append stdout and stderr |
| `<< WORD` | here-document (see below) |

Redirections are applied **left to right**, so order matters, as in every shell:

```sh
cmd > out.txt 2>&1      # both go to out.txt
cmd 2>&1 > out.txt      # stderr → terminal, stdout → out.txt
```

They work on any command, including builtins, functions, loops and groups:

```sh
echo "error!" >&2
for i in 1 2 3; do echo $i; done > numbers.txt
{ echo header; cat data; } | less
while read line; do echo "> $line"; done < input.txt
```

`exec` with only redirections applies them to the shell itself, permanently:

```sh
exec > log.txt 2>&1     # from here on, all output goes to log.txt
```

Error messages say what went wrong in plain words: `oxsh: out/x.txt: no such file or directory`.

### Here-documents

```sh
cat <<EOF
Hello $USER, today is $(date +%A).
EOF

cat <<'EOF'             # quoted delimiter: body is literal, no expansion
echo $this stays as-is
EOF

if true; then
	cat <<-EOF          # <<- strips leading TABs (not spaces) from each line
	indented with tabs
	EOF
fi
```

Several here-documents on one line are read in order. The body starts on the line after the command.

### Control flow

**if**:

```sh
if test -f ~/.vimrc; then
    echo "vim user"
elif command -v nvim > /dev/null; then
    echo "neovim user"
else
    echo "who knows"
fi
```

The condition is any command list; its exit status decides. `[ … ]` and `test` are the usual external `test` program (`[ -f file ]`, `[ "$a" = "$b" ]`, `[ $n -lt 5 ]`, …).

**for**:

```sh
for f in *.png; do convert "$f" "${f}.jpg"; done
for arg; do echo $arg; done              # no "in": loops over "$@"
for i in $(seq 1 10); do …; done
```

**while / until**:

```sh
while read -r line; do echo "got: $line"; done < file
n=0; until [ $n -ge 3 ]; do n=$((n + 1)); done
```

**case**:

```sh
case "$file" in
    *.tar.gz|*.tgz) tar xzf "$file" ;;
    *.zip)          unzip "$file" ;;
    *)              echo "don't know how to extract $file" ;;
esac
```

Patterns are glob patterns. The first matching arm runs. `;;` ends an arm (the last one may leave it out), and `(pattern)` with a leading parenthesis is accepted too.

**break / continue** work in `for`, `while` and `until`. `break 2` and `continue 2` act on the enclosing loop.

**Groups**:

```sh
{ cmd1; cmd2; }         # run in the current shell (can set variables), shared redirections
( cd /tmp; cmd )        # run in a subshell: cd and variable changes don't leak out
```

### Functions

```sh
greet() {
    local name=${1:-world}      # local: restored when the function returns
    echo "hello, $name"
    return 0                    # optional; otherwise the last command's status
}
greet                           # → hello, world
greet you                       # → hello, you

function mkcd { mkdir -p "$1" && cd "$1"; }    # ksh/bash style is accepted too
```

- Inside a function, `$1`, `$2`, …, `$#`, `$@` are the function's arguments. They're restored afterwards.
- Variables are **global** unless declared with `local`.
- `NAME=value func` sets `NAME` only for the duration of the call.
- Functions can call themselves recursively (up to 1000 levels deep).
- `unset -f name` removes a function; `type name` tells you it's a function.
- The body can be any compound command: `f() ( cd /tmp; ls )` runs in a subshell.

### Aliases

```sh
alias ll='ls -lah'
alias gs='git status'
ll ~/Downloads                # → ls -lah ~/Downloads
alias                         # list all
unalias ll                    # remove one; unalias -a removes all
```

An alias replaces the first word of a command. An alias may use its own name (`alias ls='ls --color=auto'`); it isn't expanded again. Aliases must be simple commands, so use a function for anything with `;`, `|` or arguments in the middle.

### Comments

`#` starts a comment that runs to the end of the line, but only at the start of a word: `echo a#b` prints `a#b`.

---

## Builtin commands

Run `help` to list these, `help name` for a page with examples (`help cd`, `help read`), or `type name` to see what any name refers to.

| Builtin | Description |
|---|---|
| `cd [dir]` | change directory; no argument goes to `$HOME`, `cd -` goes to the previous one. Updates `PWD` and `OLDPWD`. |
| `pwd` | print the current directory |
| `echo [-n] [-e] args…` | print arguments; `-n` no newline; `-e` interpret `\n \t \\ \e \0NNN \c` |
| `export [NAME[=value]…]` | export variables to child processes; no args lists exported variables |
| `unset [-f] NAME…` | remove variables (or functions with `-f`) |
| `local NAME[=value]…` | function-local variables |
| `set` / `set -- args…` | list variables / replace the positional parameters |
| `shift [n]` | drop the first n (default 1) positional parameters |
| `read [-r] [-p prompt] [NAME…]` | read one line from stdin, split into the names (the last one gets the rest; default `REPLY`). Status 1 at end of input. |
| `source file [args]`, `. file` | run a file in the current shell |
| `eval args…` | run the arguments as shell code |
| `exec [cmd args…]` | replace the shell with a command, or apply redirections to the shell |
| `exit [n]` | exit the shell with status n (default: last status) |
| `return [n]` | return from a function |
| `break [n]`, `continue [n]` | loop control |
| `alias`, `unalias` | manage aliases |
| `type name…` | say whether a name is an alias, keyword, function, builtin or file (with path) |
| `command cmd args` | run a builtin or program, skipping functions and aliases with that name |
| `command -v name` | print how a name resolves (path for programs); status 1 if it doesn't exist. `-V` is like `type`. |
| `jobs` | list background and stopped jobs |
| `fg [%job]` | bring a job to the foreground |
| `bg [%job]` | continue a stopped job in the background |
| `wait [pid\|%job…]` | wait for background jobs (all of them by default) |
| `kill [-SIG] pid\|%job…` | send a signal (default TERM); `kill -l` lists signals. Accepts `-9`, `-KILL`, `-SIGKILL`, `-s KILL`. |
| `history [-c]` | the command history as a table: command, when, duration, status (`-c` clears it); plain numbered text into a normal program or a file |
| `true`, `false`, `:` | succeed, fail, succeed |
| `help [name]` | with no name: every command, grouped. `help name`: what a builtin, data command or keyword (`if`, `for`, `while`, `case`, `function`) does, with examples. Topics: `help keys`, `help tables`, `help config`. |

Things like `test`/`[`, `printf`, `sleep` and `seq` are the normal external programs from your system.

---

## Job control

In an interactive shell, each pipeline you run is a **job** with its own process group, the same model as bash, zsh and fish:

```sh
❯ vim notes.txt              # press Ctrl+Z inside vim
oxsh: job 1 'vim notes.txt' has stopped (fg to resume)
❯ make -j8 > build.log 2>&1 &
[2] 41234
❯ jobs
[1]-  Stopped  vim notes.txt
[2]+  Running  make -j8 > build.log 2>&1 &
❯ fg %1                      # back to vim, exactly where you were
❯ bg                         # continue the most recent stopped job in the background
❯ kill %2                    # signal a whole job by number
❯
[2]  Done       make -j8 > build.log 2>&1 &
```

- **Ctrl+C** sends SIGINT and **Ctrl+Z** sends SIGTSTP to the **foreground job only**. The shell itself ignores them, so Ctrl+C never kills your shell.
- `cmd &` starts a background job, prints `[job] pid`, and sets `$!`.
- **Job specs:** `%1` (job number), `%+` or `%%` (current job), `%-` (previous), `%vim` (command starts with "vim"), `%?notes` (command contains "notes"). `fg` and `bg` without an argument use the current job.
- When a background job finishes or is killed, you're told just before the next prompt.
- `fg` restores the job's **terminal settings**, so full-screen programs (vim, less, htop) come back intact. After each foreground job, oxsh restores its own terminal settings, so a crashed program can't leave your terminal in raw mode.
- A job killed by a signal (other than Ctrl+C or a broken pipe) is reported: `oxsh: 'cmd' terminated by signal SEGV (segmentation fault)`.
- **Exiting with stopped jobs** warns you once; exit again to really leave. On exit, jobs get SIGHUP (and SIGCONT, so stopped ones can react to it), as in other shells.
- Exit status of a job: its last command's status; `128 + N` if killed by signal N (Ctrl+C → 130); `148` when stopped with Ctrl+Z.

Scripts run **without** job control: background jobs share the script's process group, and `fg`/`bg` report an error, like other shells.

---

## Configuration

At the start of each **interactive** session, oxsh runs `~/.config/oxsh/config.oxsh` (or `$XDG_CONFIG_HOME/oxsh/config.oxsh`) if it exists. It's a normal oxsh script: set variables, define aliases and functions, change the prompt.

There's a commented example in [`examples/config.oxsh`](examples/config.oxsh):

```sh
mkdir -p ~/.config/oxsh
cp examples/config.oxsh ~/.config/oxsh/config.oxsh
```

```sh
# ~/.config/oxsh/config.oxsh
export EDITOR=nvim
export PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH"

alias ll='ls -lah'
alias gs='git status'

mkcd() { mkdir -p "$1" && cd "$1"; }

oxsh_prompt() {
    printf '%s ❯ ' "${PWD}"
}
```

Run `help config` in oxsh to see where your config file is and whether it exists yet, with examples.

Errors in the config file are printed but don't stop the shell from starting. Scripts (`oxsh file`, `oxsh -c`) **don't** read the config, so they behave the same on every machine.

---

## Environment variables oxsh uses

| Variable | Used for |
|---|---|
| `PATH` | finding commands (oxsh sets a default if missing) |
| `HOME` | `~`, `cd` with no argument, finding config and history |
| `PWD`, `OLDPWD` | set by `cd`; `cd -` |
| `USER` | the default prompt |
| `XDG_CONFIG_HOME` | config location (default `~/.config`) |
| `XDG_DATA_HOME` | history location (default `~/.local/share`); the one-time welcome's `welcomed` marker lives next to the history |
| `OXSH_HISTFILE` | overrides the history file path (the `welcomed` marker goes in the same folder) |
| `OXSH_SLOW` | how many seconds a command must take before the prompt shows `took 4s` (default 3; 0 turns it off) |
| `OXSH_DURATION` | set by oxsh after every command: how many whole seconds it took, for your own `oxsh_prompt` |
| `VISUAL`, `EDITOR` | the editor Alt+E opens (`VISUAL` first; when neither is set, `nano` or `vi`) |
| `SHLVL` | incremented on startup |
| `OXSH_VERSION` | set by oxsh to its version |

---

## Exit statuses

| Status | Meaning |
|---|---|
| 0 | success |
| 1 | general failure (also: a builtin's error, a failed redirection, a failed expansion) |
| 2 | syntax error, or invalid usage of a builtin |
| 126 | the command exists but couldn't be executed (permission denied, …) |
| 127 | command not found |
| 128 + N | killed by signal N: 130 = Ctrl+C (INT), 137 = KILL, 141 = PIPE, 143 = TERM |
| 148 | stopped by Ctrl+Z (TSTP) |

When a command isn't found, oxsh suggests the closest command name it knows (builtins, functions, aliases and everything on `PATH`), using edit distance:

```text
oxsh: unknown command: gti (did you mean 'git'?)
```

---

## Differences from POSIX sh and bash

The deliberate differences:

1. **Data commands** (see [Tables and data](#tables-and-data)): `ls`, `ps`, `du` and `history` print tables when their output goes to a terminal or a data command, and `where` treats `<`/`>` after its column name as comparisons. `^name` runs the program `name`.

1. **Variables are never word-split or globbed** (see [Word splitting](#word-splitting-the-rules)). `$(…)` still splits on whitespace. `IFS` is not used.
2. **A syntax error anywhere means nothing runs**: whole scripts are parsed before running.
3. **Text files without a `#!` line** run by oxsh are run as oxsh scripts, not `/bin/sh` scripts.

Not implemented (yet). Pull requests welcome:

- `set -e`, `set -u`, `set -x`, `set -o pipefail` and other shell options
- Parameter expansions beyond `${x}`, `${x:-y}`, `${#x}`: `${x:=y}`, `${x:?msg}`, `${x:+y}`, `${x#pat}`, `${x%pat}`, `${x/a/b}`, substring
- Arrays, associative arrays
- `trap`, `ulimit`, `umask`, `getopts`, `printf` builtin (the external `printf` works), `test` builtin (the external one works), `times`, `readonly`, `hash`
- `[[ … ]]`, `(( … ))` as commands, `select`, brace expansion `{a,b}` and `{1..10}`, process substitution `<(…)`, `$'…'` strings, `~user`
- Assignment operators in arithmetic (`$((x += 1))`, `x++`)
- Login-shell profile files (`/etc/profile`, `~/.profile`)
- Here-strings `<<<`
- `<>` (open read-write)
- Multi-column-wide characters (CJK, many emoji) in the line editor: they're shown, but the cursor will be misplaced

---

## How it works (architecture)

oxsh is one binary built from these modules, about 10,000 lines including tests:

```text
src/
├── main.rs         argument parsing, the interactive loop (REPL), terminal takeover
├── sys.rs          hand-written libc bindings (fork, execve, pipe2, dup2, waitpid,
│                   setpgid, tcsetpgrp, termios, poll, signals…) and safe wrappers
├── ast.rs          the syntax tree types
├── parser.rs       recursive-descent parser: text → syntax tree
├── shell.rs        the Shell struct: variables, functions, aliases, PATH lookup, suggestions
├── expand.rs       word expansion: parameters, $(…), $((…)), ~, field splitting, globs
├── arith.rs        the $((…)) expression evaluator (precedence climbing)
├── glob.rs         wildcard matching and directory walking (*, ?, [..], **)
├── exec.rs         the executor: lists, pipelines, fork/exec, redirections, functions, loops
├── jobs.rs         the job table, waiting, fg/bg, stop and termination reporting
├── data.rs         tables: values, ls/ps/open, where/sort-by/get/…, JSON and CSV, table drawing
├── builtins.rs     cd, export, read, kill, jobs, … (everything in the builtin table)
├── help.rs         every help page and topic, the grouped overview, the one-time welcome
├── editor.rs       the line editor: raw mode, key decoding, bracketed paste, undo, redraw,
│                   history search, completion menu, Alt+E
├── interactive.rs  highlighting, completion (also of column names) and autosuggestion logic; the prompt
└── history.rs      the history file (with when, duration and status) and the history table
tests/
└── scripts.rs      end-to-end tests that run the real binary
```

### The pipeline from keypress to process

1. **Reading.** `editor.rs` puts the terminal in raw mode (`tcsetattr`: no echo, no line buffering, no signals from keys) and reads one byte at a time. Escape sequences become keys: `ESC [ A` is Up. After every key, the whole prompt and line are redrawn: move up to the prompt's first row, clear to the end of screen, print the prompt, the **highlighted** line and the grey suggestion, then put the cursor back. Redrawing everything is simple, and plenty fast for one line.

2. **Parsing.** `parser.rs` is a hand-written recursive-descent parser that works directly on characters, with no separate tokenizer, because in shell language the meaning of a character depends on context (`#` is a comment only at the start of a word, `}` closes a group only in command position, and so on). It produces the tree in `ast.rs`:

   ```text
   List = [Item]                  "a && b & c"  →  two items, first one in the background
   Item = AndOr + background flag
   AndOr = Pipeline (&&|| Pipeline)*
   Pipeline = [! ] Command (| Command)*
   Command = Simple | If | Loop | For | Case | Group | Subshell | FuncDef, + redirections
   Word = [Seg]                   "a$b'c'" = [Lit("a"), Param(b), Quoted("c")]
   ```

   A word stays a list of segments (literal, quoted, parameter, command substitution, arithmetic) until it's run, because expansion depends on run-time state. The parser reports `Incomplete` separately from real syntax errors, which is how the REPL knows to show the `…` prompt instead of an error.

3. **Expanding.** `expand.rs` turns each `Word` into zero or more strings, following [the rules above](#word-splitting-the-rules). The neat trick is how globbing knows which `*` you typed and which came from a variable: expansion builds a glob **pattern** in which every character that came from quotes or a variable is escaped with `\`, and only typed literal text keeps its wildcards. If the pattern has no unescaped wildcards, it's just unescaped back into a string.

4. **Executing.** `exec.rs` walks the tree:
   - A **single builtin, function or compound command** (`if`, `for`, `{ }`) runs inside the shell process, so `cd` and variable assignments work. Its redirections are applied temporarily: the original fd is saved with `fcntl(F_DUPFD_CLOEXEC)` to a high number, `dup2` puts the file in place, and afterwards the saved copy is `dup2`'d back.
   - An **external command or a pipeline** forks one child per stage. Each child:
     1. joins the job's process group (`setpgid`), and in the foreground takes the terminal (`tcsetpgrp`). The parent does the same two calls too, because nobody knows which process runs first after `fork`.
     2. resets signal handling to defaults: the shell ignores SIGINT, SIGTSTP, … but `vim` shouldn't. Rust also ignores SIGPIPE by default, which would make `yes | head` run forever, so that one is reset too.
     3. `dup2`s pipe ends onto stdin/stdout, applies redirections, and either `execve`s the program directly or, for a builtin or loop inside a pipeline, runs it and `_exit`s.
   - Every pipe and saved fd is opened with **close-on-exec**, so programs never inherit stray file descriptors and pipelines always see EOF.
   - stdout and stderr are **flushed before every fork**, so buffered output is never written twice.

5. **Waiting.** `jobs.rs` waits for the job's processes with `waitpid(…, WUNTRACED)`, so it also notices when they're *stopped*. Then it takes the terminal back (`tcsetpgrp`) and restores the shell's terminal modes. A stopped job keeps its own saved terminal modes for `fg` to restore. Background jobs are collected without blocking (`WNOHANG`) before each prompt.

### How data travels through a pipeline

Every stage of a pipeline is its own process, so tables can't just be handed from one command to the next in memory. Before forking, the shell looks at the whole pipeline and decides which stages run as data commands. Each child is told whether the **next** stage is one. A data command whose output feeds another data command writes a small marker (an ASCII record separator plus `OXSH-DATA`) followed by JSON, where file sizes, dates and durations are kept as tagged values so they survive the trip. The receiving command sees the marker and parses the data back. Anything without the marker is treated as text, and empty text is an empty list (so `grep x file | length` is 0 when nothing matched). The `history` builtin takes part as a data source too. A data command whose output goes anywhere else renders a table for a terminal, or plain text otherwise. The JSON parser and writer, the CSV parser and the table renderer are all in `data.rs`, with no libraries.

### Why no dependencies?

Partly a challenge, partly to keep it easy to learn from: every system call oxsh makes is declared in `sys.rs` in about 30 lines of `extern "C"`, with the struct layouts written out. You can read exactly what a shell asks of the kernel. The price is portability: those declarations target **Linux x86_64** (struct `termios` layout, constant values like `TIOCGWINSZ`). A `libc`-crate port would be easy if anyone needs macOS or BSD.

---

## Development

```sh
cargo build                 # debug build → target/debug/oxsh
cargo test                  # unit tests + end-to-end script tests
cargo clippy                # lints (CI fails on warnings)
cargo fmt                   # format (120-column lines, see rustfmt.toml)
cargo run                   # start a debug oxsh
cargo run -- -c 'echo hi'   # run a command with it
```

**Tests:**
- **Unit tests** live next to the code: the parser (structure and syntax errors), glob matching, arithmetic precedence and errors, expansion rules (including a real forked `$(…)`), signal names, edit distance, history encoding (old and new lines), highlighting (the colored output must strip back to exactly the input), completion (including the columns oxsh works out for a pipeline), echo escapes, "did you mean" matching, and the help pages (every builtin, data command and keyword has one, every example parses, the welcome shows only once).
- **End-to-end tests** in `tests/scripts.rs` run the compiled `oxsh` binary with `-c` and check stdout, stderr and exit status. They cover quoting, variables, pipelines, `SIGPIPE`, every control structure, functions, recursion, here-documents, redirection order, globbing in a temp directory, background jobs, data commands, `help` and `--help`, and error messages (including their "did you mean" hints).
- **Interactive behavior** (line editor, job control, Ctrl+Z/fg) was checked by driving oxsh in a pseudo-terminal and rendering the screen with a terminal emulator library. That harness isn't in the repo yet.

CI (GitHub Actions, `.github/workflows/ci.yml`) runs build, tests and clippy on every push.

**Adding a builtin:** add a `(name, description)` entry to `BUILTINS` in `shell.rs` (this makes it highlight and complete), then a match arm in `builtins::run` that calls your function. Write output with `out()` / `err()`, not `print!`, so redirections and error handling work. Then give it a help page in `help.rs`: an entry in `ENTRIES` (summary, usage, a few sentences, 2 to 5 examples, see also) and a line in `GROUPS` for the `help` overview. A unit test fails if a builtin or data command has no page, if an example doesn't parse, or if a "see also" points nowhere.

---

## Roadmap

Roughly in order:

- [ ] More data commands: `group-by`, `insert`/`update` columns
- [ ] `ls` and `ps` columns configurable in the config file
- [ ] `set -e` / `-u` / `-x` / `pipefail`
- [ ] The rest of POSIX parameter expansion (`${x#pat}`, `${x%pat}`, `${x:=y}`, `${x:?}`, `${x:+y}`), plus `${x/a/b}`
- [ ] `trap`, `printf` builtin, `test`/`[` builtin (faster, and works without coreutils)
- [ ] Brace expansion `{a,b,c}` and `{1..10}`
- [ ] Smarter completion: options parsed from `--help`, git subcommands and branches
- [ ] Themes: configurable colors for highlighting and the prompt
- [ ] Unicode width support in the line editor (CJK and emoji)
- [ ] Login shell: read `/etc/profile` and `~/.profile`
- [ ] Plugins: load prompt segments and completions from `~/.config/oxsh/plugins/`
- [ ] macOS support (via conditional struct layouts or the `libc` crate)
- [ ] Commit the pty-based interactive test harness

---

## FAQ

**Does it run bash scripts?** Simple ones, often. Anything using `[[ ]]`, arrays, `set -e`, `${x//a/b}` or other bashisms won't work yet. Keep `#!/bin/bash` scripts running under bash; the `#!` line takes care of that automatically, even when you start them from oxsh.

**Why `❯`?** It looks nice, and it's the same character as in fish and starship. If your font lacks it, define `oxsh_prompt`.

**Does it work on macOS / ARM?** Not yet. `sys.rs` hard-codes Linux x86_64 struct layouts and constants. Linux on aarch64 would probably need only small changes, since the termios layout is the same. Contributions welcome.

**Why is it called oxsh?** Rust → oxide → ox + sh.

**Is it safe to use as my login shell?** It's version 0.3. Use it as your terminal's shell first (see [above](#using-oxsh-as-your-login-shell)), and keep bash around.

---

## License

oxsh is free software, licensed under the **GNU General Public License, version 3 or later** ([GPL-3.0-or-later](https://www.gnu.org/licenses/gpl-3.0.html)). The full text is in [`LICENSE`](LICENSE).

In short: you may use, study, change and redistribute oxsh, including commercially. If you distribute a modified version (or a program that includes oxsh's code), you must release its source code under the GPL too, keep the copyright and license notices, and state what you changed. oxsh comes with no warranty.
