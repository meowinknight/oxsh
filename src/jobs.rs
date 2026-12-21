//! Job control: the job table, waiting for foreground jobs, and noticing when
//! background jobs finish or stop.
//!
//! Every pipeline runs in its own process group. For a foreground job the shell gives
//! that group the terminal (`tcsetpgrp`), so Ctrl+C and Ctrl+Z go to the job and not
//! to the shell, then takes the terminal back when the job exits or stops.

use crate::shell::Shell;
use crate::sys::{self, Pid, WaitStatus};
use std::io::Write;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ProcState {
    Running,
    Stopped,
    Done(WaitStatus),
}

#[derive(Clone, Debug)]
pub struct Job {
    pub id: usize,
    pub pgid: Pid,
    pub procs: Vec<(Pid, ProcState)>,
    pub text: String,
    /// The terminal settings the job had when it stopped (restored on `fg`).
    pub termios: Option<sys::Termios>,
    /// Already reported as stopped, so it isn't announced again.
    pub stop_notified: bool,
}

impl Job {
    pub fn is_done(&self) -> bool {
        self.procs.iter().all(|(_, s)| matches!(s, ProcState::Done(_)))
    }

    pub fn is_stopped(&self) -> bool {
        !self.is_done() && self.procs.iter().all(|(_, s)| !matches!(s, ProcState::Running))
    }

    /// The job's status: that of its last process.
    pub fn status(&self) -> i32 {
        match self.procs.last() {
            Some((_, ProcState::Done(st))) => st.code(),
            Some((_, ProcState::Stopped)) => 128 + sys::SIGTSTP,
            _ => 0,
        }
    }

    fn update(&mut self, pid: Pid, st: WaitStatus) -> bool {
        for (p, s) in &mut self.procs {
            if *p == pid {
                *s = match st {
                    WaitStatus::Stopped(_) => ProcState::Stopped,
                    WaitStatus::Continued => ProcState::Running,
                    done => ProcState::Done(done),
                };
                return true;
            }
        }
        false
    }

    pub fn state_name(&self) -> &'static str {
        if self.is_done() {
            "Done"
        } else if self.is_stopped() {
            "Stopped"
        } else {
            "Running"
        }
    }
}

impl Shell {
    /// Adds a job to the table and returns its id.
    pub fn add_job(&mut self, pgid: Pid, pids: &[Pid], text: &str) -> usize {
        let id = (1..).find(|n| !self.jobs.iter().any(|j| j.id == *n)).unwrap();
        self.jobs.push(Job {
            id,
            pgid,
            procs: pids.iter().map(|&p| (p, ProcState::Running)).collect(),
            text: text.to_string(),
            termios: None,
            stop_notified: false,
        });
        id
    }

    /// Waits for a foreground job until it finishes or stops, then returns its `$?`.
    /// A stopped job stays in the job table; a finished one is removed.
    pub fn wait_foreground(&mut self, mut job: Job) -> i32 {
        if self.job_control {
            sys::tcsetpgrp(0, job.pgid);
        }
        while !job.is_done() && !job.is_stopped() {
            let target = if self.job_control {
                -job.pgid
            } else {
                job.procs.iter().find(|p| p.1 == ProcState::Running).map(|p| p.0).unwrap_or(-1)
            };
            match sys::waitpid(target, sys::WUNTRACED) {
                Ok(Some((pid, st))) => {
                    if !job.update(pid, st) {
                        self.record_status(pid, st);
                    }
                }
                _ => {
                    // nothing left to wait for (already reaped elsewhere)
                    for p in &mut job.procs {
                        if p.1 == ProcState::Running {
                            p.1 = ProcState::Done(WaitStatus::Exited(0));
                        }
                    }
                }
            }
        }
        if self.job_control {
            sys::tcsetpgrp(0, self.shell_pgid);
            if job.is_stopped() {
                job.termios = sys::get_termios(0);
            }
            if let Some(t) = &self.shell_termios {
                sys::set_termios(0, t);
            }
        }

        let status = job.status();
        if job.is_stopped() {
            job.stop_notified = true;
            eprintln!("\noxsh: job {} '{}' has stopped (fg to resume)", job.id, job.text);
            let id = job.id;
            match self.jobs.iter_mut().find(|j| j.id == id) {
                Some(existing) => *existing = job,
                None => self.jobs.push(job),
            }
        } else {
            self.jobs.retain(|j| j.id != job.id);
            if let Some((_, ProcState::Done(WaitStatus::Signaled(sig)))) = job.procs.last() {
                if *sig == sys::SIGINT && self.interactive {
                    // the terminal echoed ^C; finish that line
                    eprintln!();
                } else if *sig != sys::SIGINT && *sig != sys::SIGPIPE {
                    eprintln!(
                        "oxsh: '{}' terminated by signal {} ({})",
                        job.text,
                        sys::signal_name(*sig),
                        sys::signal_description(*sig)
                    );
                }
            }
        }
        status
    }

    fn record_status(&mut self, pid: Pid, st: WaitStatus) {
        for job in &mut self.jobs {
            if job.update(pid, st) {
                return;
            }
        }
    }

    /// Collects status changes of background jobs without blocking.
    pub fn reap_jobs(&mut self) {
        while let Ok(Some((pid, st))) = sys::waitpid(-1, sys::WNOHANG | sys::WUNTRACED | sys::WCONTINUED) {
            self.record_status(pid, st);
        }
    }

    /// Reports finished and newly stopped background jobs (before each prompt).
    pub fn notify_jobs(&mut self) {
        self.reap_jobs();
        let mut err = std::io::stderr();
        for job in &mut self.jobs {
            if job.is_done() {
                if self.interactive {
                    let _ = writeln!(err, "[{}]  Done{}\t{}", job.id, exit_note(job.status()), job.text);
                }
            } else if job.is_stopped() && !job.stop_notified {
                job.stop_notified = true;
                if self.interactive {
                    let _ = writeln!(err, "[{}]  Stopped\t{}", job.id, job.text);
                }
            } else if !job.is_stopped() {
                job.stop_notified = false;
            }
        }
        self.jobs.retain(|j| !j.is_done());
    }

    /// Finds a job from a spec like `%2`, `2`, `%` or nothing (the most recent job).
    pub fn find_job(&self, spec: Option<&str>) -> Result<usize, String> {
        let spec = spec.map(|s| s.trim_start_matches('%')).unwrap_or("");
        if self.jobs.is_empty() {
            return Err("no jobs".into());
        }
        if spec.is_empty() || spec == "+" {
            return Ok(self.jobs.len() - 1);
        }
        if let Ok(n) = spec.parse::<usize>() {
            return self.jobs.iter().position(|j| j.id == n).ok_or(format!("no job {n}"));
        }
        // %name: the job whose command starts with name
        self.jobs.iter().rposition(|j| j.text.starts_with(spec)).ok_or(format!("no job matching '{spec}'"))
    }

    /// `fg`: continue a job in the foreground and wait for it.
    pub fn foreground_job(&mut self, idx: usize) -> i32 {
        let job = self.jobs[idx].clone();
        if self.interactive {
            eprintln!("{}", job.text);
        }
        if self.job_control
            && let Some(t) = &job.termios
        {
            sys::set_termios(0, t);
        }
        let mut job = job;
        for p in &mut job.procs {
            if p.1 == ProcState::Stopped {
                p.1 = ProcState::Running;
            }
        }
        job.stop_notified = false;
        self.jobs[idx] = job.clone();
        if self.job_control {
            sys::tcsetpgrp(0, job.pgid);
        }
        let _ = sys::kill(-job.pgid, sys::SIGCONT);
        self.wait_foreground(job)
    }

    /// `bg`: continue a stopped job in the background.
    pub fn background_job(&mut self, idx: usize) -> i32 {
        let job = &mut self.jobs[idx];
        for p in &mut job.procs {
            if p.1 == ProcState::Stopped {
                p.1 = ProcState::Running;
            }
        }
        job.stop_notified = false;
        let _ = sys::kill(-job.pgid, sys::SIGCONT);
        eprintln!("[{}]  {} &", job.id, job.text);
        0
    }

    /// On exit: hang up all jobs, waking stopped ones so they can receive it.
    pub fn hangup_jobs(&mut self) {
        for job in &self.jobs {
            let _ = sys::kill(-job.pgid, sys::SIGHUP);
            if job.is_stopped() {
                let _ = sys::kill(-job.pgid, sys::SIGCONT);
            }
        }
    }
}

fn exit_note(status: i32) -> String {
    if status == 0 { String::new() } else { format!(" (exit {status})") }
}
