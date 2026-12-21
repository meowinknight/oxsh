//! The executor: walks the syntax tree and runs it.
//!
//! * Builtins, functions and compound commands that are alone in a pipeline run in
//!   the shell process itself, with redirections applied temporarily (the original
//!   file descriptors are saved and restored afterwards).
//! * Everything else is forked. A pipeline `a | b | c` forks one child per stage,
//!   connected by pipes, all in one process group. An external command's child
//!   `exec`s it directly; a builtin or compound stage runs inside the child.

use crate::ast::*;
use crate::builtins;
use crate::jobs::{Job, ProcState};
use crate::shell::{Flow, Shell, Var, is_builtin};
use crate::sys::{self, Pid};
use std::fs::OpenOptions;
use std::io::Write;
use std::os::fd::IntoRawFd;
use std::rc::Rc;

/// A pipeline stage that is ready to fork.
enum Stage<'a> {
    /// A command to run (or exec) in the child.
    Cmd(&'a Command),
    /// An external command whose arguments were already expanded by the parent.
    Exec { argv: Vec<String>, env: Vec<(String, String)>, redirs: &'a [Redir] },
}

/// File descriptors saved while a redirection is applied in the shell process.
pub struct SavedFds(Vec<(i32, Option<i32>)>);

impl Shell {
    // ------------------------------------------------------------ lists and pipelines

    pub fn run_list(&mut self, list: &List) -> i32 {
        for item in list {
            if self.flow != Flow::None {
                break;
            }
            let status = if item.background { self.run_background(item) } else { self.run_and_or(&item.and_or) };
            self.last_status = status;
        }
        self.last_status
    }

    fn run_and_or(&mut self, ao: &AndOr) -> i32 {
        let mut status = self.run_pipeline(&ao.first, false, "");
        for (conn, p) in &ao.rest {
            if self.flow != Flow::None {
                break;
            }
            self.last_status = status;
            let run = match conn {
                Conn::And => status == 0,
                Conn::Or => status != 0,
            };
            if run {
                status = self.run_pipeline(p, false, "");
            }
        }
        status
    }

    fn run_background(&mut self, item: &Item) -> i32 {
        let ao = &item.and_or;
        if ao.rest.is_empty() && !ao.first.negate {
            return self.run_pipeline(&ao.first, true, &item.text);
        }
        // `a && b &`: run the whole chain in a forked subshell
        match sys::fork() {
            Ok(0) => {
                self.become_job_child(0, false);
                let status = self.run_and_or(ao);
                self.exit_child(status);
            }
            Ok(pid) => {
                if self.job_control {
                    sys::setpgid(pid, pid);
                }
                self.started_background(pid, &[pid], &item.text)
            }
            Err(e) => {
                eprintln!("oxsh: fork: {e}");
                1
            }
        }
    }

    fn started_background(&mut self, pgid: Pid, pids: &[Pid], text: &str) -> i32 {
        let id = self.add_job(pgid, pids, text);
        self.last_bg = pids.last().copied();
        if self.interactive {
            eprintln!("[{id}] {}", pids.last().unwrap());
        }
        0
    }

    fn run_pipeline(&mut self, p: &Pipeline, background: bool, text: &str) -> i32 {
        let status = if p.cmds.len() == 1 && !background {
            self.run_command(&p.cmds[0])
        } else {
            let stages: Vec<Stage> = p.cmds.iter().map(Stage::Cmd).collect();
            let text = if text.is_empty() { describe(p) } else { text.to_string() };
            self.launch(stages, background, &text)
        };
        if p.negate { (status == 0) as i32 } else { status }
    }

    /// Forks one process per stage, wires up the pipes, and waits (unless background).
    fn launch(&mut self, stages: Vec<Stage>, background: bool, text: &str) -> i32 {
        let n = stages.len();
        let data_plan = self.plan_data_stages(&stages);
        let mut pgid: Pid = 0;
        let mut pids = Vec::new();
        let mut prev_read: Option<i32> = None;
        for (k, stage) in stages.into_iter().enumerate() {
            let (next_read, write_end) = if k + 1 < n {
                match sys::pipe() {
                    Ok((r, w)) => (Some(r), Some(w)),
                    Err(e) => {
                        eprintln!("oxsh: pipe: {e}");
                        break;
                    }
                }
            } else {
                (None, None)
            };
            match sys::fork() {
                Ok(0) => {
                    self.become_job_child(pgid, !background);
                    if let Some(r) = prev_read {
                        let _ = sys::dup2(r, 0);
                        sys::close(r);
                    }
                    if let Some(w) = write_end {
                        let _ = sys::dup2(w, 1);
                        sys::close(w);
                    }
                    if let Some(r) = next_read {
                        sys::close(r);
                    }
                    self.data_stage = data_plan[k];
                    self.pipe_input = k > 0;
                    self.data_out = data_plan.get(k + 1).copied().flatten() == Some(true);
                    let status = match stage {
                        Stage::Cmd(cmd) => self.run_command_in_child(cmd),
                        Stage::Exec { argv, env, redirs } => self.exec_external(&argv, &env, redirs),
                    };
                    self.exit_child(status);
                }
                Ok(pid) => {
                    if self.job_control {
                        if pgid == 0 {
                            pgid = pid;
                        }
                        // also done in the child; whichever runs first wins the race
                        sys::setpgid(pid, pgid);
                    } else if pgid == 0 {
                        pgid = pid;
                    }
                    pids.push(pid);
                }
                Err(e) => {
                    eprintln!("oxsh: fork: {e}");
                    if let Some(w) = write_end {
                        sys::close(w);
                    }
                    if let Some(r) = next_read {
                        sys::close(r);
                    }
                    break;
                }
            }
            if let Some(r) = prev_read {
                sys::close(r);
            }
            if let Some(w) = write_end {
                sys::close(w);
            }
            prev_read = next_read;
        }
        if let Some(r) = prev_read {
            sys::close(r);
        }
        if pids.is_empty() {
            return 1;
        }
        if background {
            return self.started_background(pgid, &pids, text);
        }
        let id = if self.job_control { (1..).find(|n| !self.jobs.iter().any(|j| j.id == *n)).unwrap() } else { 0 };
        let job = Job {
            id,
            pgid,
            procs: pids.iter().map(|&p| (p, ProcState::Running)).collect(),
            text: text.to_string(),
            termios: None,
            stop_notified: false,
        };
        self.wait_foreground(job)
    }

    /// Sets up a freshly forked child of a pipeline: its own process group (with the
    /// terminal, if foreground), default signal handling, and no job control of its own.
    fn become_job_child(&mut self, pgid: Pid, foreground: bool) {
        if self.job_control {
            let pid = sys::getpid();
            let group = if pgid == 0 { pid } else { pgid };
            sys::setpgid(0, group);
            if foreground {
                sys::tcsetpgrp(0, group);
            }
        }
        self.become_subshell();
    }

    /// Turns this process into a non-interactive copy of the shell (after a fork).
    pub fn become_subshell(&mut self) {
        sys::reset_child_signals();
        self.interactive = false;
        self.job_control = false;
        self.jobs.clear();
    }

    /// Exits a forked child.
    pub fn exit_child(&mut self, status: i32) -> ! {
        let code = match self.flow {
            Flow::Exit(c) => c,
            _ => status,
        };
        sys::exit_now(code)
    }

    // ------------------------------------------------------------ commands

    /// Runs one command in the shell process (forking only for external commands and subshells).
    pub fn run_command(&mut self, cmd: &Command) -> i32 {
        if let CmdKind::Simple(s) = &cmd.kind {
            return self.run_simple(s, false);
        }
        let saved = match self.apply_redirs(&cmd.redirs, true) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("oxsh: {e}");
                return 1;
            }
        };
        let status = self.run_compound(&cmd.kind);
        self.restore_fds(saved);
        status
    }

    /// Runs a pipeline stage inside its forked child: external commands are exec'd directly.
    fn run_command_in_child(&mut self, cmd: &Command) -> i32 {
        if let CmdKind::Simple(s) = &cmd.kind {
            return self.run_simple(s, true);
        }
        if let Err(e) = self.apply_redirs(&cmd.redirs, false) {
            eprintln!("oxsh: {e}");
            return 1;
        }
        self.run_compound(&cmd.kind)
    }

    fn run_compound(&mut self, kind: &CmdKind) -> i32 {
        match kind {
            CmdKind::Simple(_) => unreachable!(),
            CmdKind::Group(list) => self.run_list(list),
            CmdKind::Subshell(list) => match sys::fork() {
                Ok(0) => {
                    // a subshell isn't a new job: it stays in the current process group
                    self.become_subshell();
                    let status = self.run_list(list);
                    self.exit_child(status);
                }
                Ok(pid) => match sys::waitpid(pid, 0) {
                    Ok(Some((_, st))) => st.code(),
                    _ => 1,
                },
                Err(e) => {
                    eprintln!("oxsh: fork: {e}");
                    1
                }
            },
            CmdKind::If { branches, otherwise } => {
                for (cond, body) in branches {
                    let c = self.run_list(cond);
                    if self.flow != Flow::None {
                        return c;
                    }
                    if c == 0 {
                        return self.run_list(body);
                    }
                }
                match otherwise {
                    Some(body) => self.run_list(body),
                    None => 0,
                }
            }
            CmdKind::Loop { cond, body, until } => {
                let mut status = 0;
                self.loop_depth += 1;
                loop {
                    let c = self.run_list(cond);
                    if self.flow != Flow::None || (c == 0) == *until {
                        break;
                    }
                    status = self.run_list(body);
                    if self.after_iteration() {
                        break;
                    }
                }
                self.loop_depth -= 1;
                self.clear_loop_flow();
                status
            }
            CmdKind::For { var, items, body } => {
                let values = match items {
                    None => self.params.clone(),
                    Some(words) => {
                        let mut v = Vec::new();
                        for w in words {
                            match self.expand_word(w) {
                                Ok(f) => v.extend(f),
                                Err(e) => {
                                    eprintln!("oxsh: {e}");
                                    return 1;
                                }
                            }
                        }
                        v
                    }
                };
                let mut status = 0;
                self.loop_depth += 1;
                for value in values {
                    self.set_var(var, &value);
                    status = self.run_list(body);
                    if self.after_iteration() {
                        break;
                    }
                }
                self.loop_depth -= 1;
                self.clear_loop_flow();
                status
            }
            CmdKind::Case { subject, arms } => {
                let subject = match self.expand_single(subject) {
                    Ok(s) => s,
                    Err(e) => {
                        eprintln!("oxsh: {e}");
                        return 1;
                    }
                };
                for arm in arms {
                    for pat in &arm.patterns {
                        let p = match self.expand_pattern(pat) {
                            Ok(p) => p,
                            Err(e) => {
                                eprintln!("oxsh: {e}");
                                return 1;
                            }
                        };
                        if crate::glob::matches(&p, &subject) {
                            return self.run_list(&arm.body);
                        }
                    }
                }
                0
            }
            CmdKind::FuncDef { name, body } => {
                self.functions.insert(name.clone(), Rc::clone(body));
                0
            }
        }
    }

    /// After a loop body: handles break/continue. Returns true if the loop should end.
    fn after_iteration(&mut self) -> bool {
        match self.flow {
            Flow::Break(_) => true,
            Flow::Continue(n) if n > 1 => true,
            Flow::Continue(_) => {
                self.flow = Flow::None;
                false
            }
            Flow::None => false,
            Flow::Return | Flow::Exit(_) => true,
        }
    }

    /// When leaving a loop: `break 2` / `continue 2` propagate to the enclosing loop.
    fn clear_loop_flow(&mut self) {
        self.flow = match self.flow {
            Flow::Break(n) if n > 1 => Flow::Break(n - 1),
            Flow::Continue(n) if n > 1 => Flow::Continue(n - 1),
            Flow::Break(_) => Flow::None,
            other => other,
        };
    }

    // ------------------------------------------------------------ simple commands

    /// Runs `NAME=value cmd args >redirs`. With `in_child`, this is a pipeline stage's
    /// own process, so an external command can be exec'd without another fork.
    fn run_simple(&mut self, s: &Simple, in_child: bool) -> i32 {
        self.cmdsub_status = None;
        let mut argv = Vec::new();
        for w in &s.words {
            match self.expand_word(w) {
                Ok(f) => argv.extend(f),
                Err(e) => {
                    eprintln!("oxsh: {e}");
                    return 1;
                }
            }
        }
        let mut env = Vec::new();
        for a in &s.assigns {
            match self.expand_single(&a.value) {
                Ok(v) => env.push((a.name.clone(), v)),
                Err(e) => {
                    eprintln!("oxsh: {e}");
                    return 1;
                }
            }
        }

        // aliases: replace the first word (once per alias, so `alias ls='ls -F'` works)
        if let Some(first) = argv.first().cloned()
            && let Some(text) = self.aliases.get(&first).cloned()
            && !self.alias_stack.contains(&first)
        {
            match self.alias_words(&text) {
                Ok(words) => {
                    argv.splice(0..1, words);
                }
                Err(e) => {
                    eprintln!("oxsh: alias {first}: {e}");
                    return 1;
                }
            }
        }

        // only assignments (and maybe redirections): set shell variables
        if argv.is_empty() {
            for (k, v) in &env {
                self.set_var(k, v);
            }
            // `x=$(cmd)` has the status of cmd
            let status = self.cmdsub_status.unwrap_or(0);
            if s.redirs.is_empty() {
                return status;
            }
            return match self.apply_redirs(&s.redirs, !in_child) {
                Ok(saved) => {
                    self.restore_fds(saved);
                    status
                }
                Err(e) => {
                    eprintln!("oxsh: {e}");
                    1
                }
            };
        }

        let name = argv[0].clone();
        let stage_decision = self.data_stage.take();

        // `^ls`: the program named ls, never a function, builtin or data command
        if let Some(real) = name.strip_prefix('^').filter(|r| !r.is_empty()) {
            argv[0] = real.to_string();
        } else if name == "exec" {
            // `exec` with no command: the redirections apply to the shell itself
            return self.builtin_exec(&argv[1..], &env, &s.redirs);
        } else if let Some(body) = self.functions.get(&name).cloned() {
            return self.with_redirs(&s.redirs, in_child, |sh| sh.call_function(&body, &argv, &env));
        } else if (crate::data::is_data_command(&name) || crate::data::is_data_builtin(&name))
            && stage_decision.unwrap_or_else(|| {
                let ctx = crate::data::DataCtx {
                    prev_data: false,
                    next_is_data_name: false,
                    tty_out: sys::isatty(1) && !redirects_stdout(&s.redirs),
                };
                self.wants_data(&argv, &ctx)
            })
        {
            let has_input = self.pipe_input || s.redirs.iter().any(|r| r.fd == 0);
            return self.with_redirs(&s.redirs, in_child, |sh| {
                sh.with_temp_env(&env, |sh| crate::data::run(sh, &argv, has_input))
            });
        } else if name == "command" && argv.len() > 1 && !argv[1].starts_with('-') {
            argv.remove(0);
        } else if is_builtin(&name) {
            return self.with_redirs(&s.redirs, in_child, |sh| {
                let status = sh.with_temp_env(&env, |sh| builtins::run(sh, &argv));
                let _ = std::io::stdout().flush();
                status
            });
        }

        if in_child {
            return self.exec_external(&argv, &env, &s.redirs);
        }
        if self.find_command(&argv[0]).is_none() {
            self.report_not_found(&argv[0]);
            return 127;
        }
        let text = argv.join(" ");
        self.launch(vec![Stage::Exec { argv, env, redirs: &s.redirs }], false, &text)
    }

    fn alias_words(&mut self, text: &str) -> Result<Vec<String>, String> {
        let list = crate::parser::parse(text).map_err(|e| e.to_string())?;
        let Some(CmdKind::Simple(s)) = list.first().map(|i| &i.and_or.first.cmds[0].kind) else {
            return Err("an alias must be a simple command (use a function for more)".into());
        };
        let mut out = Vec::new();
        let first_alias = s.words.first().and_then(|w| match w.as_slice() {
            [Seg::Lit(l)] => Some(l.clone()),
            _ => None,
        });
        if let Some(a) = &first_alias {
            self.alias_stack.push(a.clone());
        }
        for w in &s.words {
            out.extend(self.expand_word(w)?);
        }
        if first_alias.is_some() {
            self.alias_stack.pop();
        }
        Ok(out)
    }

    /// Runs `f` with redirections applied (temporarily, unless in a child that will exit anyway).
    fn with_redirs(&mut self, redirs: &[Redir], in_child: bool, f: impl FnOnce(&mut Shell) -> i32) -> i32 {
        let saved = match self.apply_redirs(redirs, !in_child) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("oxsh: {e}");
                return 1;
            }
        };
        let status = f(self);
        self.restore_fds(saved);
        status
    }

    /// Runs `f` with `NAME=value` assignments set as exported variables, then puts the
    /// old values back: `GREETING=hi each 'echo $GREETING {}'`, `X=1 eval 'echo $X'`.
    fn with_temp_env(&mut self, env: &[(String, String)], f: impl FnOnce(&mut Shell) -> i32) -> i32 {
        let saved: Vec<(String, Option<Var>)> =
            env.iter().map(|(k, _)| (k.clone(), self.vars.get(k).cloned())).collect();
        for (k, v) in env {
            self.set_exported(k, v);
        }
        let status = f(self);
        for (name, old) in saved.into_iter().rev() {
            match old {
                Some(v) => {
                    self.vars.insert(name, v);
                }
                None => {
                    self.vars.remove(&name);
                }
            }
        }
        status
    }

    pub fn call_function(&mut self, body: &Rc<Command>, argv: &[String], env: &[(String, String)]) -> i32 {
        if self.func_depth >= 1000 {
            eprintln!("oxsh: {}: function calls nested too deeply", argv[0]);
            return 1;
        }
        let saved_params = std::mem::replace(&mut self.params, argv[1..].to_vec());
        self.locals.push(Vec::new());
        // NAME=value before a function call: visible only during the call
        for (k, v) in env {
            self.make_local(k);
            self.set_exported(k, v);
        }
        self.func_depth += 1;
        let saved_loops = std::mem::replace(&mut self.loop_depth, 0);
        let mut status = self.run_command(body);
        self.loop_depth = saved_loops;
        self.func_depth -= 1;
        if self.flow == Flow::Return {
            self.flow = Flow::None;
            status = self.last_status;
        }
        for (name, old) in self.locals.pop().unwrap_or_default().into_iter().rev() {
            match old {
                Some(v) => {
                    self.vars.insert(name, v);
                }
                None => {
                    self.vars.remove(&name);
                }
            }
        }
        self.params = saved_params;
        status
    }

    /// Execs an external command in the current (child) process. Only returns on error.
    fn exec_external(&mut self, argv: &[String], env: &[(String, String)], redirs: &[Redir]) -> i32 {
        if let Err(e) = self.apply_redirs(redirs, false) {
            eprintln!("oxsh: {e}");
            return 1;
        }
        let Some(path) = self.find_command(&argv[0]) else {
            self.report_not_found(&argv[0]);
            return 127;
        };
        let envp = self.env_for_child(env);
        let err = sys::exec(&path, argv, &envp);
        // ENOEXEC: a text file without a #! line; run it as an oxsh script
        if err.raw_os_error() == Some(8) {
            let exe =
                std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| "oxsh".into());
            let mut args = vec![exe.clone(), path.clone()];
            args.extend(argv[1..].iter().cloned());
            let err2 = sys::exec(&exe, &args, &envp);
            eprintln!("oxsh: {}: {err2}", argv[0]);
            return 126;
        }
        eprintln!("oxsh: {}: {err}", argv[0]);
        if err.kind() == std::io::ErrorKind::NotFound { 127 } else { 126 }
    }

    fn report_not_found(&self, name: &str) {
        let mut msg = format!("oxsh: unknown command: {name}");
        if let Some(s) = self.suggest_command(name) {
            msg.push_str(&format!(" (did you mean '{s}'?)"));
        }
        eprintln!("{msg}");
    }

    /// `exec`: with a command, replace the shell; without one, apply redirections for good.
    fn builtin_exec(&mut self, args: &[String], env: &[(String, String)], redirs: &[Redir]) -> i32 {
        if args.is_empty() {
            return match self.apply_redirs(redirs, false) {
                Ok(_) => 0,
                Err(e) => {
                    eprintln!("oxsh: {e}");
                    1
                }
            };
        }
        if let Some(t) = &self.shell_termios {
            sys::set_termios(0, t);
        }
        sys::reset_child_signals();
        let status = self.exec_external(args, env, redirs);
        if self.job_control {
            for s in [sys::SIGINT, sys::SIGQUIT, sys::SIGTSTP, sys::SIGTTIN, sys::SIGTTOU] {
                sys::ignore_signal(s);
            }
        }
        status
    }

    // ------------------------------------------------------------ redirections

    /// Applies redirections. With `save`, the replaced descriptors are kept so
    /// [`restore_fds`](Self::restore_fds) can put them back.
    pub fn apply_redirs(&mut self, redirs: &[Redir], save: bool) -> Result<SavedFds, String> {
        let mut saved = SavedFds(Vec::new());
        for r in redirs {
            if save && !saved.0.iter().any(|(fd, _)| *fd == r.fd) {
                let _ = std::io::stdout().flush();
                let _ = std::io::stderr().flush();
                saved.0.push((r.fd, sys::dup_high(r.fd)));
            }
            if let Err(e) = self.apply_redir(r) {
                self.restore_fds(saved);
                return Err(e);
            }
        }
        Ok(saved)
    }

    fn apply_redir(&mut self, r: &Redir) -> Result<(), String> {
        let new_fd = match r.op {
            RedirOp::HereDoc => {
                let body = self.expand_single(&r.target)?;
                heredoc_fd(&body).map_err(|e| format!("here-document: {e}"))?
            }
            RedirOp::Dup => {
                let target = self.expand_single(&r.target)?;
                if target == "-" {
                    sys::close(r.fd);
                    return Ok(());
                }
                let src: i32 = target.parse().map_err(|_| format!("bad file descriptor '{target}'"))?;
                sys::dup2(src, r.fd).map_err(|e| format!("{}>&{src}: {e}", r.fd))?;
                return Ok(());
            }
            RedirOp::Read | RedirOp::Write | RedirOp::Append => {
                let path = self.expand_single(&r.target)?;
                if path.is_empty() {
                    return Err("empty file name in redirection".into());
                }
                let mut o = OpenOptions::new();
                match r.op {
                    RedirOp::Read => o.read(true),
                    RedirOp::Write => o.write(true).create(true).truncate(true),
                    _ => o.append(true).create(true),
                };
                let file = o.open(&path).map_err(|e| format!("{path}: {}", describe_io(&e)))?;
                file.into_raw_fd()
            }
        };
        if new_fd != r.fd {
            sys::dup2(new_fd, r.fd).map_err(|e| format!("redirect: {e}"))?;
            sys::close(new_fd);
        }
        Ok(())
    }

    pub fn restore_fds(&mut self, saved: SavedFds) {
        if saved.0.is_empty() {
            return;
        }
        let _ = std::io::stdout().flush();
        let _ = std::io::stderr().flush();
        for (fd, copy) in saved.0.into_iter().rev() {
            match copy {
                Some(c) => {
                    let _ = sys::dup2(c, fd);
                    sys::close(c);
                }
                None => sys::close(fd),
            }
        }
    }

    /// Parses and runs a string of shell code (for `eval`, `source`, `-c` and the prompt).
    pub fn run_source(&mut self, src: &str, name: &str) -> i32 {
        match crate::parser::parse(src) {
            Ok(list) => self.run_list(&list),
            Err(e) => {
                eprintln!("oxsh: {name}: {e}");
                2
            }
        }
    }
}

impl Shell {
    /// Decides, for each stage of a pipeline, whether it runs as a data command.
    /// `None` means "not a plain command; decide later in the child".
    fn plan_data_stages(&self, stages: &[Stage]) -> Vec<Option<bool>> {
        let words: Vec<Option<(Vec<String>, bool)>> = stages
            .iter()
            .map(|st| match st {
                Stage::Cmd(Command { kind: CmdKind::Simple(s), redirs }) => {
                    let ws: Vec<String> = s.words.iter().map(|w| literal_text(w).unwrap_or_default()).collect();
                    let first_literal = s.words.first().is_some_and(|w| literal_text(w).is_some());
                    (first_literal && !self.aliases.contains_key(&ws[0]))
                        .then(|| (ws, redirects_stdout(&s.redirs) || redirects_stdout(redirs)))
                }
                _ => None,
            })
            .collect();
        let n = stages.len();
        let mut plan: Vec<Option<bool>> = vec![None; n];
        for k in 0..n {
            let Some((argv, redirected)) = &words[k] else { continue };
            let next_is_data_name =
                words.get(k + 1).and_then(|w| w.as_ref()).is_some_and(|(w, _)| crate::data::is_data_command(&w[0]));
            let ctx = crate::data::DataCtx {
                prev_data: k > 0 && plan[k - 1] == Some(true),
                next_is_data_name,
                tty_out: k + 1 == n && !redirected && sys::isatty(1),
            };
            plan[k] = Some(self.wants_data(argv, &ctx));
        }
        plan
    }
}

/// The text of a word made only of literal and quoted parts.
fn literal_text(w: &Word) -> Option<String> {
    let mut s = String::new();
    for seg in w {
        match seg {
            Seg::Lit(t) | Seg::Quoted(t) => s.push_str(t),
            _ => return None,
        }
    }
    Some(s)
}

/// Does this list of redirections send stdout somewhere else?
fn redirects_stdout(redirs: &[Redir]) -> bool {
    redirs.iter().any(|r| r.fd == 1 && !matches!(r.op, RedirOp::Read | RedirOp::HereDoc))
}

/// A short description of a pipeline for job messages.
fn describe(p: &Pipeline) -> String {
    p.cmds
        .iter()
        .map(|c| match &c.kind {
            CmdKind::Simple(s) => s.words.iter().map(word_text).collect::<Vec<_>>().join(" "),
            CmdKind::If { .. } => "if ...".into(),
            CmdKind::Loop { until, .. } => if *until { "until ..." } else { "while ..." }.into(),
            CmdKind::For { .. } => "for ...".into(),
            CmdKind::Case { .. } => "case ...".into(),
            CmdKind::Group(_) => "{ ... }".into(),
            CmdKind::Subshell(_) => "( ... )".into(),
            CmdKind::FuncDef { name, .. } => format!("{name}()"),
        })
        .collect::<Vec<_>>()
        .join(" | ")
}

fn word_text(w: &Word) -> String {
    w.iter()
        .map(|s| match s {
            Seg::Lit(t) => t.clone(),
            Seg::Quoted(t) => t.clone(),
            Seg::Param { name, .. } => format!("${name}"),
            Seg::CmdSub { .. } => "$(...)".into(),
            Seg::Arith(_) => "$((...))".into(),
        })
        .collect()
}

fn describe_io(e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::NotFound => "no such file or directory".into(),
        std::io::ErrorKind::PermissionDenied => "permission denied".into(),
        _ => {
            let s = e.to_string();
            s.split(" (os error").next().unwrap_or(&s).to_lowercase()
        }
    }
}

/// Writes a here-document body to an unlinked temporary file and returns a read fd.
fn heredoc_fd(body: &str) -> std::io::Result<i32> {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let path =
        std::env::temp_dir().join(format!("oxsh-heredoc-{}-{}", sys::getpid(), N.fetch_add(1, Ordering::Relaxed)));
    let mut f = OpenOptions::new().write(true).create_new(true).open(&path)?;
    f.write_all(body.as_bytes())?;
    drop(f);
    let r = OpenOptions::new().read(true).open(&path);
    let _ = std::fs::remove_file(&path);
    Ok(r?.into_raw_fd())
}
