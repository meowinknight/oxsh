//! The syntax tree the parser produces and the executor walks.
//!
//! A script is a [`List`] of items separated by `;`, `&` or newlines. Each item is an
//! and-or chain (`a && b || c`) of pipelines (`a | b`), and each pipeline stage is a
//! [`Command`]: a simple command or a compound one (`if`, `for`, `{ }`, ...).

use std::rc::Rc;

/// One piece of a word. A word like `"$HOME"/src/*.rs` is a list of segments:
/// a quoted parameter, then unquoted literal text.
#[derive(Debug, Clone, PartialEq)]
pub enum Seg {
    /// Unquoted text. Tilde expansion and globbing apply to it.
    Lit(String),
    /// Text from quotes or backslash escapes. Taken literally.
    Quoted(String),
    /// `$name`, `${name}`, `${name:-default}`, `${#name}`.
    Param { name: String, op: ParamOp, quoted: bool },
    /// `$(...)` or backticks. Unquoted output is split on whitespace.
    CmdSub { list: List, quoted: bool },
    /// `$((...))`. The inner text is expanded, then evaluated as integer arithmetic.
    Arith(Word),
}

#[derive(Debug, Clone, PartialEq)]
pub enum ParamOp {
    Plain,
    /// `${name:-word}`: the word if the variable is unset or empty.
    Default(Word),
    /// `${#name}`: length in characters.
    Length,
}

pub type Word = Vec<Seg>;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RedirOp {
    /// `<`
    Read,
    /// `>`
    Write,
    /// `>>`
    Append,
    /// `n>&m` / `n<&m`: make fd n a copy of fd m (`-` closes n).
    Dup,
    /// `<<` here-document; the target word is the body.
    HereDoc,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Redir {
    pub fd: i32,
    pub op: RedirOp,
    pub target: Word,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Assign {
    pub name: String,
    pub value: Word,
}

/// `NAME=value cmd arg... >file`
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Simple {
    pub assigns: Vec<Assign>,
    pub words: Vec<Word>,
    pub redirs: Vec<Redir>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CaseArm {
    pub patterns: Vec<Word>,
    pub body: List,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CmdKind {
    Simple(Simple),
    /// `if c; then b; elif c; then b; else b; fi`
    If {
        branches: Vec<(List, List)>,
        otherwise: Option<List>,
    },
    /// `while c; do b; done` (or `until`, which runs while `c` fails)
    Loop {
        cond: List,
        body: List,
        until: bool,
    },
    /// `for var in items; do body; done` (no `in` means the positional parameters)
    For {
        var: String,
        items: Option<Vec<Word>>,
        body: List,
    },
    /// `case word in pat|pat) body ;; esac`
    Case {
        subject: Word,
        arms: Vec<CaseArm>,
    },
    /// `{ list; }`: runs in the current shell.
    Group(List),
    /// `( list )`: runs in a forked copy of the shell.
    Subshell(List),
    /// `name() { ...; }` or `function name { ...; }`
    FuncDef {
        name: String,
        body: Rc<Command>,
    },
}

/// A command plus the redirections that apply to it as a whole.
/// For simple commands the redirections live in [`Simple::redirs`] instead.
#[derive(Debug, Clone, PartialEq)]
pub struct Command {
    pub kind: CmdKind,
    pub redirs: Vec<Redir>,
}

/// `[!] cmd | cmd | ...`
#[derive(Debug, Clone, PartialEq)]
pub struct Pipeline {
    pub cmds: Vec<Command>,
    pub negate: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Conn {
    And,
    Or,
}

/// `pipeline && pipeline || pipeline ...`
#[derive(Debug, Clone, PartialEq)]
pub struct AndOr {
    pub first: Pipeline,
    pub rest: Vec<(Conn, Pipeline)>,
}

/// One item of a list, with its source text (shown by `jobs`).
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub and_or: AndOr,
    pub background: bool,
    pub text: String,
}

pub type List = Vec<Item>;
