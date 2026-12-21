# Changelog

oxsh follows [semantic versioning](https://semver.org/): while it's 0.x, a new minor version (0.3.0) adds features and a patch version (0.3.1) fixes bugs.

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
