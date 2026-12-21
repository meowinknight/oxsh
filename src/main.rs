//! oxsh: the usability of fish and the data of nu, without the learning curve.
//! A shell written in Rust with no dependencies.
//!
//! ```text
//! oxsh                      interactive shell (when stdin is a terminal)
//! oxsh script.oxsh [args]   run a script
//! oxsh -c 'commands' [name [args]]
//! oxsh -n script.oxsh       check syntax only
//! ```

mod arith;
mod ast;
mod builtins;
mod data;
mod editor;
mod exec;
mod expand;
mod glob;
mod history;
mod interactive;
mod jobs;
mod parser;
mod shell;
mod sys;

use editor::{Editor, ReadResult};
use parser::ParseError;
use shell::{Flow, Shell};

const USAGE: &str = "usage: oxsh [-i] [-n] [-c commands [name [args...]] | script [args...]]

  -c commands   run commands and exit
  -n            parse only: check the syntax of a script without running it
  -i            interactive, even if stdin isn't a terminal
  --version     print the version
  --help        print this help

Config: ~/.config/oxsh/config.oxsh runs at the start of every interactive session.";

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut i = 1;
    let mut command: Option<String> = None;
    let mut force_interactive = false;
    let mut check_only = false;
    while i < args.len() {
        match args[i].as_str() {
            "-c" => {
                i += 1;
                match args.get(i) {
                    Some(c) => command = Some(c.clone()),
                    None => fail("-c needs an argument"),
                }
                i += 1;
                break;
            }
            "-i" => force_interactive = true,
            "-n" => check_only = true,
            "-l" | "--login" => {}
            "--version" | "-V" => {
                println!("oxsh {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            "--help" | "-h" => {
                println!("{USAGE}");
                return;
            }
            "--" => {
                i += 1;
                break;
            }
            a if a.starts_with('-') && a.len() > 1 => fail(&format!("unknown option: {a}")),
            _ => break,
        }
        i += 1;
    }
    let rest = &args[i.min(args.len())..];

    if let Some(cmd) = command {
        // oxsh -c 'cmd' name arg1 arg2: $0 = name
        let arg0 = rest.first().cloned().unwrap_or_else(|| "oxsh".into());
        let params = rest.iter().skip(1).cloned().collect();
        let mut sh = Shell::new(arg0, params);
        if check_only {
            std::process::exit(check(&cmd, "-c"));
        }
        let status = sh.run_source(&cmd, "-c");
        finish(&mut sh, status);
    }

    if let Some(script) = rest.first() {
        let text = match std::fs::read_to_string(script) {
            Ok(t) => t,
            Err(e) => fail(&format!("{script}: {e}")),
        };
        if check_only {
            std::process::exit(check(&text, script));
        }
        let mut sh = Shell::new(script.clone(), rest[1..].to_vec());
        // a #! line is a comment, so it needs no special handling
        let status = sh.run_source(&text, script);
        finish(&mut sh, status);
    }

    let mut sh = Shell::new(args[0].clone(), vec![]);
    if !force_interactive && !(sys::isatty(0) && sys::isatty(1)) {
        // commands on stdin, e.g. `echo 'ls' | oxsh`
        let mut text = String::new();
        let _ = std::io::Read::read_to_string(&mut std::io::stdin(), &mut text);
        if check_only {
            std::process::exit(check(&text, "stdin"));
        }
        let status = sh.run_source(&text, "stdin");
        finish(&mut sh, status);
    }
    interactive_loop(&mut sh);
}

fn fail(msg: &str) -> ! {
    eprintln!("oxsh: {msg}\n\n{USAGE}");
    std::process::exit(2);
}

fn check(src: &str, name: &str) -> i32 {
    match parser::parse(src) {
        Ok(_) => 0,
        Err(e) => {
            eprintln!("oxsh: {name}: {e}");
            2
        }
    }
}

fn finish(sh: &mut Shell, status: i32) -> ! {
    let code = match sh.flow {
        Flow::Exit(c) => c,
        _ => status,
    };
    sys::flush_std();
    std::process::exit(code);
}

/// Takes control of the terminal: puts the shell in its own process group in the
/// foreground and ignores the job-control signals (they're for the jobs, not us).
fn init_job_control(sh: &mut Shell) {
    // if we were started in the background, wait until we're brought to the foreground
    loop {
        let fg = sys::tcgetpgrp(0);
        if fg < 0 || fg == sys::getpgrp() {
            break;
        }
        let _ = sys::kill(-sys::getpgrp(), sys::SIGTTIN);
    }
    for s in [sys::SIGINT, sys::SIGQUIT, sys::SIGTSTP, sys::SIGTTIN, sys::SIGTTOU] {
        sys::ignore_signal(s);
    }
    let pid = sys::getpid();
    sys::setpgid(0, pid);
    sys::tcsetpgrp(0, pid);
    sh.shell_pgid = pid;
    sh.shell_termios = sys::get_termios(0);
    sh.job_control = true;
}

fn interactive_loop(sh: &mut Shell) {
    sh.interactive = true;
    init_job_control(sh);
    sh.history = history::load();

    let config = match std::env::var("XDG_CONFIG_HOME") {
        Ok(d) if !d.is_empty() => std::path::PathBuf::from(d),
        _ => std::path::PathBuf::from(sh.home()).join(".config"),
    }
    .join("oxsh/config.oxsh");
    if config.is_file()
        && let Ok(text) = std::fs::read_to_string(&config)
    {
        sh.run_source(&text, &config.to_string_lossy());
        sh.flow = Flow::None;
    }

    let mut ed = Editor::new();
    loop {
        sh.notify_jobs();
        if let Flow::Exit(code) = sh.flow {
            if try_exit(sh) {
                quit(sh, code);
            }
            sh.flow = Flow::None;
        }
        let prompt = sh.prompt();
        let mut source = match ed.read_line(&prompt, sh) {
            Ok(ReadResult::Line(l)) => l,
            Ok(ReadResult::Interrupted) => {
                sh.last_status = 130;
                continue;
            }
            Ok(ReadResult::Eof) => {
                if try_exit(sh) {
                    quit(sh, sh.last_status);
                }
                continue;
            }
            Err(e) => {
                eprintln!("oxsh: input error: {e}");
                quit(sh, 1);
            }
        };

        // keep reading lines while the command is incomplete (open quote, missing fi, ...)
        let list = loop {
            match parser::parse(&source) {
                Ok(list) => break Some(list),
                Err(ParseError::Incomplete(_)) => match ed.read_line("\x1b[2m…\x1b[0m ", sh) {
                    Ok(ReadResult::Line(more)) => {
                        source.push('\n');
                        source.push_str(&more);
                    }
                    Ok(_) => break None,
                    Err(_) => break None,
                },
                Err(e) => {
                    eprintln!("oxsh: {e}");
                    sh.last_status = 2;
                    break None;
                }
            }
        };
        let trimmed = source.trim();
        if !trimmed.is_empty() && !source.starts_with(' ') && sh.history.last().map(String::as_str) != Some(trimmed) {
            sh.history.push(trimmed.to_string());
            history::append(trimmed);
        }
        sh.warned_stopped_jobs = false;
        if let Some(list) = list {
            sh.run_list(&list);
            if matches!(sh.flow, Flow::Break(_) | Flow::Continue(_) | Flow::Return) {
                sh.flow = Flow::None;
            }
        }
    }
}

/// Exiting with stopped jobs needs a second try (like bash).
fn try_exit(sh: &mut Shell) -> bool {
    sh.reap_jobs();
    if sh.jobs.iter().any(|j| j.is_stopped()) && !sh.warned_stopped_jobs {
        eprintln!("oxsh: there are stopped jobs (exit again to quit anyway)");
        sh.warned_stopped_jobs = true;
        return false;
    }
    true
}

fn quit(sh: &mut Shell, code: i32) -> ! {
    sh.hangup_jobs();
    if let Some(t) = &sh.shell_termios {
        sys::set_termios(0, t);
    }
    sys::flush_std();
    std::process::exit(code);
}
