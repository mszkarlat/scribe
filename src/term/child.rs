// Running a program on scribe's terminal: the editor for `e` (and the shell for `!`).
use std::fs::File;
use std::io::{self, IsTerminal};
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::Command;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChildExit {
    Code(i32),
    /// Killed by a signal, named as the shell names it (`SIGINT`).
    Signal(String),
    /// It could not be started at all.
    Failed(String),
}

/// A signal as the shell names it (`SIGINT`), or `signal N`.
pub fn signal_name(signal: i32) -> String {
    let name = match signal {
        libc::SIGHUP => "SIGHUP",
        libc::SIGINT => "SIGINT",
        libc::SIGQUIT => "SIGQUIT",
        libc::SIGABRT => "SIGABRT",
        libc::SIGKILL => "SIGKILL",
        libc::SIGSEGV => "SIGSEGV",
        libc::SIGPIPE => "SIGPIPE",
        libc::SIGTERM => "SIGTERM",
        _ => return format!("signal {signal}"),
    };
    name.to_string()
}

/// Run `program` with the terminal, in `cwd` when given, and wait for it. When scribe's stdin is
/// a pipe or /dev/null (keys then come from /dev/tty), the child gets a fresh /dev/tty as its
/// stdin: inheriting the pipe, an editor or shell would read end-of-file and exit at once. The
/// child stays in scribe's process group, the terminal's foreground group.
pub fn run_in_terminal(program: &str, argv: &[String], cwd: Option<&Path>) -> ChildExit {
    let mut command = Command::new(program);
    command.args(argv);
    if !io::stdin().is_terminal() {
        match File::open("/dev/tty") {
            Ok(tty) => {
                command.stdin(tty);
            }
            Err(e) => return ChildExit::Failed(format!("cannot open /dev/tty: {e}")),
        }
    }
    if let Some(dir) = cwd {
        command.current_dir(dir);
    }
    match command.status() {
        Ok(status) => match (status.code(), status.signal()) {
            (Some(code), _) => ChildExit::Code(code),
            (None, Some(signal)) => ChildExit::Signal(signal_name(signal)),
            (None, None) => ChildExit::Failed("ended without a status".into()),
        },
        Err(e) => ChildExit::Failed(e.to_string()),
    }
}
