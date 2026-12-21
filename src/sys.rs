//! Thin, safe wrappers around the handful of POSIX calls that `std` doesn't expose:
//! fork/exec, pipes and file descriptors, process groups, the controlling terminal,
//! signals and terminal modes.
//!
//! oxsh has no dependencies, so these are declared by hand. Struct layouts and
//! constants are for Linux (glibc or musl) on 64-bit targets.

use std::ffi::{CString, c_char, c_int, c_void};
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};

pub type Pid = i32;

// ---------------------------------------------------------------- raw declarations

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Termios {
    pub c_iflag: u32,
    pub c_oflag: u32,
    pub c_cflag: u32,
    pub c_lflag: u32,
    pub c_line: u8,
    pub c_cc: [u8; 32],
    pub c_ispeed: u32,
    pub c_ospeed: u32,
}

#[repr(C)]
struct Winsize {
    ws_row: u16,
    ws_col: u16,
    ws_xpixel: u16,
    ws_ypixel: u16,
}

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: i16,
    revents: i16,
}

unsafe extern "C" {
    #[link_name = "fork"]
    fn c_fork() -> Pid;
    fn execve(path: *const c_char, argv: *const *const c_char, envp: *const *const c_char) -> c_int;
    fn _exit(code: c_int) -> !;
    fn pipe2(fds: *mut c_int, flags: c_int) -> c_int;
    #[link_name = "dup2"]
    fn c_dup2(old: c_int, new: c_int) -> c_int;
    #[link_name = "close"]
    fn c_close(fd: c_int) -> c_int;
    fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
    #[link_name = "waitpid"]
    fn c_waitpid(pid: Pid, status: *mut c_int, options: c_int) -> Pid;
    #[link_name = "setpgid"]
    fn c_setpgid(pid: Pid, pgid: Pid) -> c_int;
    #[link_name = "getpid"]
    fn c_getpid() -> Pid;
    #[link_name = "getpgrp"]
    fn c_getpgrp() -> Pid;
    #[link_name = "tcsetpgrp"]
    fn c_tcsetpgrp(fd: c_int, pgrp: Pid) -> c_int;
    #[link_name = "tcgetpgrp"]
    fn c_tcgetpgrp(fd: c_int) -> Pid;
    #[link_name = "kill"]
    fn c_kill(pid: Pid, sig: c_int) -> c_int;
    fn signal(sig: c_int, handler: usize) -> usize;
    #[link_name = "isatty"]
    fn c_isatty(fd: c_int) -> c_int;
    fn tcgetattr(fd: c_int, t: *mut Termios) -> c_int;
    fn tcsetattr(fd: c_int, when: c_int, t: *const Termios) -> c_int;
    fn ioctl(fd: c_int, request: u64, ...) -> c_int;
    fn read(fd: c_int, buf: *mut c_void, n: usize) -> isize;
    fn write(fd: c_int, buf: *const c_void, n: usize) -> isize;
    fn access(path: *const c_char, mode: c_int) -> c_int;
    fn geteuid() -> u32;
    fn poll(fds: *mut PollFd, nfds: u64, timeout_ms: c_int) -> c_int;
    fn sysconf(name: c_int) -> i64;
}

// ---------------------------------------------------------------- constants

pub const SIGHUP: i32 = 1;
pub const SIGINT: i32 = 2;
pub const SIGQUIT: i32 = 3;
pub const SIGPIPE: i32 = 13;
pub const SIGTERM: i32 = 15;
pub const SIGCHLD: i32 = 17;
pub const SIGCONT: i32 = 18;
pub const SIGSTOP: i32 = 19;
pub const SIGTSTP: i32 = 20;
pub const SIGTTIN: i32 = 21;
pub const SIGTTOU: i32 = 22;

pub const WNOHANG: i32 = 1;
pub const WUNTRACED: i32 = 2;
pub const WCONTINUED: i32 = 8;

const O_CLOEXEC: c_int = 0o2000000;
const F_DUPFD_CLOEXEC: c_int = 1030;
const TIOCGWINSZ: u64 = 0x5413;
const X_OK: c_int = 1;
const POLLIN: i16 = 1;
const SIG_DFL: usize = 0;
const SIG_IGN: usize = 1;

// termios flags
const ICRNL: u32 = 0o400;
const IXON: u32 = 0o2000;
const ISIG: u32 = 0o1;
const ICANON: u32 = 0o2;
const ECHO: u32 = 0o10;
const IEXTEN: u32 = 0o100000;
const VTIME: usize = 5;
const VMIN: usize = 6;
const TCSADRAIN: c_int = 1;

/// Signal number to name and description, for "terminated by signal" messages and `kill`.
pub const SIGNALS: &[(i32, &str, &str)] = &[
    (1, "HUP", "Hangup"),
    (2, "INT", "Interrupt"),
    (3, "QUIT", "Quit"),
    (4, "ILL", "Illegal instruction"),
    (5, "TRAP", "Trace/breakpoint trap"),
    (6, "ABRT", "Aborted"),
    (7, "BUS", "Bus error"),
    (8, "FPE", "Floating point exception"),
    (9, "KILL", "Killed"),
    (10, "USR1", "User defined signal 1"),
    (11, "SEGV", "Segmentation fault"),
    (12, "USR2", "User defined signal 2"),
    (13, "PIPE", "Broken pipe"),
    (14, "ALRM", "Alarm clock"),
    (15, "TERM", "Terminated"),
    (17, "CHLD", "Child exited"),
    (18, "CONT", "Continued"),
    (19, "STOP", "Stopped (signal)"),
    (20, "TSTP", "Stopped"),
    (21, "TTIN", "Stopped (tty input)"),
    (22, "TTOU", "Stopped (tty output)"),
    (24, "XCPU", "CPU time limit exceeded"),
    (25, "XFSZ", "File size limit exceeded"),
    (28, "WINCH", "Window changed"),
];

pub fn signal_name(sig: i32) -> String {
    SIGNALS.iter().find(|s| s.0 == sig).map(|s| format!("SIG{}", s.1)).unwrap_or_else(|| format!("signal {sig}"))
}

pub fn signal_description(sig: i32) -> &'static str {
    SIGNALS.iter().find(|s| s.0 == sig).map(|s| s.2).unwrap_or("Unknown signal")
}

/// Parses "TERM", "SIGTERM", "term" or "15".
pub fn parse_signal(s: &str) -> Option<i32> {
    if let Ok(n) = s.parse::<i32>() {
        return Some(n);
    }
    let up = s.to_ascii_uppercase();
    let name = up.strip_prefix("SIG").unwrap_or(&up);
    SIGNALS.iter().find(|x| x.1 == name).map(|x| x.0)
}

// ---------------------------------------------------------------- processes

/// Flushes Rust's buffered stdout/stderr. Must be called before `fork`, or buffered
/// output would be written twice (once by each process).
pub fn flush_std() {
    let _ = io::stdout().flush();
    let _ = io::stderr().flush();
}

/// Forks the process. Returns 0 in the child and the child's pid in the parent.
pub fn fork() -> io::Result<Pid> {
    flush_std();
    let pid = unsafe { c_fork() };
    if pid < 0 { Err(io::Error::last_os_error()) } else { Ok(pid) }
}

/// Ends the current process immediately, without running Rust destructors or
/// atexit handlers. Used by forked children.
pub fn exit_now(code: i32) -> ! {
    flush_std();
    unsafe { _exit(code) }
}

/// Replaces the current process with `path`. Only returns on failure.
pub fn exec(path: &str, argv: &[String], env: &[String]) -> io::Error {
    let to_c = |s: &String| CString::new(s.as_bytes()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput));
    let Ok(cpath) = CString::new(path) else { return io::Error::from(io::ErrorKind::InvalidInput) };
    let cargs: Result<Vec<CString>, _> = argv.iter().map(to_c).collect();
    let cenv: Result<Vec<CString>, _> = env.iter().map(to_c).collect();
    let (Ok(cargs), Ok(cenv)) = (cargs, cenv) else { return io::Error::from(io::ErrorKind::InvalidInput) };
    let mut pargs: Vec<*const c_char> = cargs.iter().map(|c| c.as_ptr()).collect();
    pargs.push(std::ptr::null());
    let mut penv: Vec<*const c_char> = cenv.iter().map(|c| c.as_ptr()).collect();
    penv.push(std::ptr::null());
    flush_std();
    unsafe { execve(cpath.as_ptr(), pargs.as_ptr(), penv.as_ptr()) };
    io::Error::last_os_error()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitStatus {
    Exited(i32),
    Signaled(i32),
    Stopped(i32),
    Continued,
}

impl WaitStatus {
    fn decode(s: i32) -> WaitStatus {
        if s == 0xffff {
            WaitStatus::Continued
        } else if s & 0xff == 0x7f {
            WaitStatus::Stopped((s >> 8) & 0xff)
        } else if s & 0x7f == 0 {
            WaitStatus::Exited((s >> 8) & 0xff)
        } else {
            WaitStatus::Signaled(s & 0x7f)
        }
    }

    /// The `$?` value for this status: the exit code, or 128 + the signal number.
    pub fn code(self) -> i32 {
        match self {
            WaitStatus::Exited(c) => c,
            WaitStatus::Signaled(s) | WaitStatus::Stopped(s) => 128 + s,
            WaitStatus::Continued => 0,
        }
    }
}

/// Waits for a child. `Ok(None)` means WNOHANG found nothing; `Err` with ECHILD
/// means there are no children left.
pub fn waitpid(pid: Pid, flags: i32) -> io::Result<Option<(Pid, WaitStatus)>> {
    let mut status: c_int = 0;
    loop {
        let r = unsafe { c_waitpid(pid, &mut status, flags) };
        if r < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        if r == 0 {
            return Ok(None);
        }
        return Ok(Some((r, WaitStatus::decode(status))));
    }
}

pub fn getpid() -> Pid {
    unsafe { c_getpid() }
}

pub fn getpgrp() -> Pid {
    unsafe { c_getpgrp() }
}

pub fn setpgid(pid: Pid, pgid: Pid) -> bool {
    unsafe { c_setpgid(pid, pgid) == 0 }
}

pub fn kill(pid: Pid, sig: i32) -> io::Result<()> {
    if unsafe { c_kill(pid, sig) } == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

pub fn euid() -> u32 {
    unsafe { geteuid() }
}

pub fn ignore_signal(sig: i32) {
    unsafe { signal(sig, SIG_IGN) };
}

pub fn default_signal(sig: i32) {
    unsafe { signal(sig, SIG_DFL) };
}

static INTERRUPTED: AtomicBool = AtomicBool::new(false);
static CATCHING: AtomicBool = AtomicBool::new(false);

extern "C" fn on_interrupt(_sig: c_int) {
    INTERRUPTED.store(true, Ordering::Relaxed);
}

/// Notes Ctrl+C instead of ignoring it, so a slow command running inside the
/// interactive shell (like `du /`) can stop early. Check with [`interrupted`].
/// Returns false if already catching (e.g. `du` run by `each`): then only the outer
/// caller, the one that got true, calls [`stop_catching_interrupts`].
pub fn catch_interrupts() -> bool {
    if CATCHING.swap(true, Ordering::Relaxed) {
        return false;
    }
    INTERRUPTED.store(false, Ordering::Relaxed);
    // SAFETY: the handler only stores to an atomic, which is async-signal-safe.
    unsafe { signal(SIGINT, on_interrupt as extern "C" fn(c_int) as usize) };
    true
}

/// Goes back to ignoring Ctrl+C, as an interactive shell does.
pub fn stop_catching_interrupts() {
    ignore_signal(SIGINT);
    CATCHING.store(false, Ordering::Relaxed);
}

/// Whether Ctrl+C was pressed since [`catch_interrupts`].
pub fn interrupted() -> bool {
    INTERRUPTED.load(Ordering::Relaxed)
}

/// Clock ticks per second, the unit of CPU times in `/proc/[pid]/stat`.
pub fn clock_ticks() -> u64 {
    const SC_CLK_TCK: c_int = 2;
    let t = unsafe { sysconf(SC_CLK_TCK) };
    if t > 0 { t as u64 } else { 100 }
}

/// Restores the default action for the signals an interactive shell ignores, plus
/// SIGPIPE (which the Rust runtime ignores). Called in children before running commands.
pub fn reset_child_signals() {
    for s in [SIGINT, SIGQUIT, SIGTSTP, SIGTTIN, SIGTTOU, SIGCHLD, SIGPIPE] {
        default_signal(s);
    }
}

// ---------------------------------------------------------------- file descriptors

/// Creates a pipe. Both ends are close-on-exec; `dup2` onto 0/1 clears that flag on the copy.
pub fn pipe() -> io::Result<(i32, i32)> {
    let mut fds = [0 as c_int; 2];
    if unsafe { pipe2(fds.as_mut_ptr(), O_CLOEXEC) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((fds[0], fds[1]))
}

pub fn dup2(old: i32, new: i32) -> io::Result<()> {
    if unsafe { c_dup2(old, new) } < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

/// Duplicates `fd` to a close-on-exec descriptor numbered 10 or higher (out of the
/// way of user redirections). Returns None if `fd` isn't open.
pub fn dup_high(fd: i32) -> Option<i32> {
    let r = unsafe { fcntl(fd, F_DUPFD_CLOEXEC, 10 as c_int) };
    if r < 0 { None } else { Some(r) }
}

pub fn close(fd: i32) {
    unsafe { c_close(fd) };
}

pub fn isatty(fd: i32) -> bool {
    unsafe { c_isatty(fd) == 1 }
}

/// Reads one byte from a raw fd (no buffering, so nothing past it is consumed).
/// `Ok(None)` at end of file.
pub fn read_byte(fd: i32) -> io::Result<Option<u8>> {
    let mut b = 0u8;
    loop {
        let r = unsafe { read(fd, &mut b as *mut u8 as *mut c_void, 1) };
        if r == 1 {
            return Ok(Some(b));
        }
        if r == 0 {
            return Ok(None);
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

/// Writes all bytes to a raw fd, bypassing Rust's stdout buffer.
pub fn write_fd(fd: i32, mut bytes: &[u8]) {
    while !bytes.is_empty() {
        let r = unsafe { write(fd, bytes.as_ptr() as *const c_void, bytes.len()) };
        if r <= 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return;
        }
        bytes = &bytes[r as usize..];
    }
}

/// True if a byte arrives on `fd` within `ms` milliseconds.
pub fn readable_within(fd: i32, ms: i32) -> bool {
    let mut p = PollFd { fd, events: POLLIN, revents: 0 };
    unsafe { poll(&mut p, 1, ms) > 0 }
}

pub fn is_executable(path: &str) -> bool {
    let Ok(c) = CString::new(path) else { return false };
    unsafe { access(c.as_ptr(), X_OK) == 0 }
}

// ---------------------------------------------------------------- terminal

pub fn tcgetpgrp(fd: i32) -> Pid {
    unsafe { c_tcgetpgrp(fd) }
}

pub fn tcsetpgrp(fd: i32, pgid: Pid) -> bool {
    unsafe { c_tcsetpgrp(fd, pgid) == 0 }
}

pub fn get_termios(fd: i32) -> Option<Termios> {
    let mut t = std::mem::MaybeUninit::<Termios>::zeroed();
    if unsafe { tcgetattr(fd, t.as_mut_ptr()) } == 0 { Some(unsafe { t.assume_init() }) } else { None }
}

pub fn set_termios(fd: i32, t: &Termios) {
    unsafe { tcsetattr(fd, TCSADRAIN, t) };
}

/// A copy of `t` set up for the line editor: byte-at-a-time input, no echo, and
/// Ctrl+C / Ctrl+Z / Ctrl+S arriving as ordinary keys. Output processing stays on.
pub fn raw_mode(t: &Termios) -> Termios {
    let mut r = *t;
    r.c_iflag &= !(ICRNL | IXON);
    r.c_lflag &= !(ICANON | ECHO | ISIG | IEXTEN);
    r.c_cc[VMIN] = 1;
    r.c_cc[VTIME] = 0;
    r
}

/// Terminal width in columns (80 if unknown).
pub fn term_width() -> usize {
    let mut w = Winsize { ws_row: 0, ws_col: 0, ws_xpixel: 0, ws_ypixel: 0 };
    let ok = unsafe { ioctl(1, TIOCGWINSZ, &mut w as *mut Winsize) } == 0;
    if ok && w.ws_col > 0 { w.ws_col as usize } else { 80 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_wait_statuses() {
        assert_eq!(WaitStatus::decode(0), WaitStatus::Exited(0));
        assert_eq!(WaitStatus::decode(3 << 8), WaitStatus::Exited(3));
        assert_eq!(WaitStatus::decode(9), WaitStatus::Signaled(9));
        assert_eq!(WaitStatus::decode((20 << 8) | 0x7f), WaitStatus::Stopped(20));
        assert_eq!(WaitStatus::decode(0xffff), WaitStatus::Continued);
        assert_eq!(WaitStatus::Signaled(2).code(), 130);
    }

    #[test]
    fn parses_signal_names() {
        assert_eq!(parse_signal("TERM"), Some(15));
        assert_eq!(parse_signal("sigkill"), Some(9));
        assert_eq!(parse_signal("2"), Some(2));
        assert_eq!(parse_signal("NOPE"), None);
        assert_eq!(signal_name(11), "SIGSEGV");
    }
}

// ------------------------------------------------------------ local time

/// `struct tm` on Linux x86_64 (glibc and musl).
#[repr(C)]
struct Tm {
    tm_sec: c_int,
    tm_min: c_int,
    tm_hour: c_int,
    tm_mday: c_int,
    tm_mon: c_int,
    tm_year: c_int,
    tm_wday: c_int,
    tm_yday: c_int,
    tm_isdst: c_int,
    tm_gmtoff: i64,
    tm_zone: *const c_char,
}

unsafe extern "C" {
    fn localtime_r(t: *const i64, out: *mut Tm) -> *mut Tm;
    fn tzset();
}

/// The local time zone's offset from UTC, in seconds, at time `t` (follows `TZ`
/// and daylight saving time).
pub fn utc_offset(t: i64) -> i64 {
    let mut tm = Tm {
        tm_sec: 0,
        tm_min: 0,
        tm_hour: 0,
        tm_mday: 0,
        tm_mon: 0,
        tm_year: 0,
        tm_wday: 0,
        tm_yday: 0,
        tm_isdst: 0,
        tm_gmtoff: 0,
        tm_zone: std::ptr::null(),
    };
    // SAFETY: both pointers are valid for the duration of the call.
    unsafe {
        tzset();
        if localtime_r(&t, &mut tm).is_null() {
            return 0;
        }
    }
    tm.tm_gmtoff
}
