# Changelog

oxsh follows [semantic versioning](https://semver.org/): while it's 0.x, a new minor version (0.3.0) adds features and a patch version (0.3.1) fixes bugs.

## v0.6.0: prompt and keys

- **Slow commands show their time:** after a command that took 3 seconds or more, the prompt says `took 4s` (or `took 2m 5s`) in yellow before the arrow. Set `OXSH_SLOW=10` to change the limit, or `OXSH_SLOW=0` to turn it off. Your own `oxsh_prompt` can use `$OXSH_DURATION`, the seconds the last command took.
- **Files and folders that exist are underlined** as you type them, like in fish: `cat notes.txt`, `cd ~/src`.
- **Safe paste:** pasted text goes into the line as it is, newlines and tabs too, so a pasted script runs only when you press Enter (bracketed paste).
- **Alt+S** puts `sudo ` in front of the line, or takes it away. On an empty line it gives you the previous command with `sudo`.
- **Alt+E** (or **Ctrl+X Ctrl+E**) opens the line in `$VISUAL` or `$EDITOR` (else `nano` or `vi`); what you save comes back as the line, ready to run.
- **Alt+.** inserts the last word of the previous command; press it again for the one before.
- **Undo** with **Ctrl+Z** or **Ctrl+_**. Letters typed in a row are undone together.
- **Alt+←** and **Alt+→** move by words, also on terminals that send them as Esc plus an arrow.
- `help keys` and the README list every new key.
- Fixed: in a multi-line command, a `#` comment no longer greys out the lines after it.
- Fixed: when the input ends in the middle of a line (`printf 'echo hi' | oxsh -i`, or a closed terminal), oxsh exits instead of waiting forever at full CPU. The unfinished line is not run.

## v0.5.0: history as data, smarter completion

- **History remembers more:** when each command started, how long it took and its exit status. A command is saved when it starts and again when it finishes, so one that never finishes (`exec vim`, a closed terminal) is still kept. Old history files keep working: their entries are kept exactly as they are and just have no time.
- **`history` is a table** with `command`, `when`, `duration` and `status`: `history | where command =~ git`, `history | where when < 1day | count-by status`, `history | last 10`. Piped into a normal program or a file it's the numbered list it always was, so `history | grep git` still works.
- **Tab completes column names** after `where`, `sort-by`, `select`, `reject`, `get` and `count-by`, and after `{` in `each`, for pipelines that start with `ls`, `ps`, `du`, `sys`, `history` or `open file.csv/.tsv/.json` (oxsh reads the file's header). `select` and `reject` are followed along the way.
- **Tab completes** the operators after `where <column>`, the formats after `from` and `to`, and `sum`/`avg`/`min`/`max` after `math`. After `cd`, only folders are offered.
- Fixed: `NAME=value` before a builtin or data command (`X=1 eval 'echo $X'`, `G=hi each 'echo $G {}'`) now sets `NAME` for that command, like it already did for functions and programs.
- Fixed: empty text piped into a data command gives an empty result instead of a "no input" error: `printf '' | length` is 0, and `grep x file | lines` is empty when nothing matched.
- `sort-by` puts empty values last, also with `-r`, so `history | sort-by duration -r` starts with the slowest command, not the ones without a duration.
- `math` skips empty values, and `math sum` of nothing is 0.
- After `if`, `then`, `do`, `!` or `NAME=value`, Tab still knows which command it's completing for (`then cd ⇥` offers only folders).
- `history --help` shows its help page, and an option `history` doesn't know is an error instead of being ignored.

## v0.4.0: help that teaches

- **`help <command>`** shows a short page for every builtin, data command and keyword (`if`, `for`, `while`, `case`, `function`): what it does, its usage, a few plain sentences, examples with comments, and related commands. Tab completes the name.
- **`help`** on its own is now a grouped overview (Files, Programs, Tables: filter and shape, Text and files, Shell, Scripting) with one line per command.
- **Help topics:** `help keys` (every keyboard shortcut), `help tables` (tables in one minute), `help config` (where your config file is, with examples).
- **`--help` on data commands** like `where`, `sort-by` and `get` shows the same page. `ls`, `ps`, `du`, `uniq` and `last` keep the normal programs' `--help`.
- **Errors that teach:** usage errors end with `(try: help where)`; misspelled columns get a suggestion (`no column 'sise' - did you mean 'size'?`) in `where`, `select`, `reject`, `sort-by`, `get`, `each` and `count-by`; so do formats and operations (`from jsno`, `math summ`); and asking plain text for a column explains how to make it a table.
- **A one-time welcome** the first time you start oxsh interactively, with two commands to try. Never in scripts or `-c`.
- `reject` now tells you when a column doesn't exist instead of ignoring it.
- Fixed: `select`, `sort-by` and `get` on an empty table (when `where` matched nothing) gave a "no column" error instead of nothing.

## v0.3.0: each, count-by, sys, du

- **`each`** runs a command for every row: `ls | where size > 1gb | each rm {name}`, `ls | get name | each echo {}`. Values are always passed safely, even file names with spaces, quotes, `;` or `$`.
- **`count-by`** counts rows per value, most common first: `ps | count-by user`, `cat log | count-by`.
- **`sys`** shows the machine: os, kernel, uptime, cpus, load, memory and swap.
- **`du`** gives disk usage as a table: `du | sort-by size -r`. `du` with options is still the normal `du`.
- **`ps`** has new `cpu` (percent of one CPU, right now) and `time` (CPU time used) columns.
- **Durations** are a new kind of value: shown as `3m 20s` in tables, seconds in plain text, and `where uptime > 1hr` (or `1h30m`) works.
- Fixed: wide tables (like `ps`) could crash oxsh on a narrow terminal.

## v0.2.1

- Tests no longer assume that folders are small (on most Linux filesystems a folder's own size is 4 kB), so CI passes on Ubuntu.

## v0.2.0: tables

- **Data commands, nu-style but simple:** `ls`, `ps` and `open` give tables; `where`, `select`, `reject`, `sort-by`, `reverse`, `first`, `last`, `skip`, `get`, `length`, `uniq`, `columns`, `describe`, `math`, `lines`, `detect columns`, `from` and `to` work on them.
- `where size > 1mb` and `where modified < 1day` work without quotes.
- Tables are drawn with borders on a terminal and as plain text everywhere else, so `ls | grep` and `ls > file` keep working.
- `^name` always runs the normal program.
- Hand-written JSON and CSV parsers.
- New pitch: the usability of fish, the data of nu, none of the learning curve.

## v0.1.0: first release

- An interactive shell with syntax highlighting, autosuggestions, Tab completion, a git-aware prompt and "did you mean" hints.
- Pipelines, redirections, here-documents, globbing (`**` too), `$(…)`, `$((…))`, functions, aliases, loops, `case`.
- Job control: Ctrl+Z, `fg`, `bg`, `jobs`, `kill %1`.
- Variables are never word-split.
- Zero dependencies: libc bindings, line editor, glob matcher and job control are hand-written.
