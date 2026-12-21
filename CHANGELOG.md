# Changelog

oxsh follows [semantic versioning](https://semver.org/): while it's 0.x, a new minor version (0.3.0) adds features and a patch version (0.3.1) fixes bugs.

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
