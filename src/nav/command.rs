// The `!` command prompt: run one shell command without leaving scribe, with its output captured.
// `$f` holds the path under the cursor: it is passed in the environment, never pasted into the
// command, so a file named `x; rm -rf ~` is only ever a value.
use std::collections::VecDeque;
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::style::text::{Segment, Style, fit_tail, fit_text, sanitise, seg, text_width};
use crate::style::theme;
use crate::term::child::ChildExit;

/// Output kept per command; beyond this the oldest is dropped (the end is what matters).
pub const MAX_OUTPUT_BYTES: usize = 1024 * 1024;

/// Captured output as screen lines: tabs become spaces, a carriage return keeps only what was
/// written after it (progress bars), control characters are dropped, and the final newline adds
/// no empty line.
pub fn output_lines(raw: &str) -> Vec<String> {
    let text = raw.strip_suffix('\n').unwrap_or(raw);
    if text.is_empty() {
        return Vec::new();
    }
    text.split('\n')
        .map(|line| {
            let after_return = line
                .split('\r')
                .rfind(|part| !part.is_empty())
                .unwrap_or("");
            sanitise(&after_return.replace('\t', "    "))
        })
        .collect()
}

/// The status after a command: its one line of output, or how it ended.
pub fn command_status(exit: &ChildExit, lines: &[String]) -> String {
    let code = match exit {
        ChildExit::Failed(error) => return format!("could not run the command: {error}"),
        ChildExit::Signal(signal) => return format!("stopped ({signal})"),
        ChildExit::Code(code) => *code,
    };
    let ended = if code == 0 {
        "done".to_string()
    } else {
        format!("exit status {code}")
    };
    match lines {
        [only] if code == 0 => only.clone(),
        [only] => format!("{ended}: {only}"),
        _ => ended,
    }
}

/// How a command ended, what it wrote, and where its shell was when it ended (after any `cd`;
/// None when it did not say).
#[derive(Debug)]
pub struct CommandResult {
    pub exit: ChildExit,
    pub output: String,
    pub folder: Option<PathBuf>,
}

/// A command started by `run_command`.
pub struct RunningCommand {
    /// Its process group: sh and whatever it started.
    group: i32,
    /// Set once the shell has been waited for: its pid may then belong to someone else.
    ended: Arc<AtomicBool>,
}

impl RunningCommand {
    /// Stop the command and everything it started (SIGTERM to its process group).
    pub fn stop(&self) -> io::Result<()> {
        if self.ended.load(Ordering::SeqCst) {
            return Ok(());
        }
        // SAFETY: kill only sends a signal; a negative pid names the process group.
        let killed = unsafe { libc::kill(-self.group, libc::SIGTERM) };
        if killed == 0 {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        // ESRCH: the group ended between the check and the kill.
        if e.raw_os_error() == Some(libc::ESRCH) {
            return Ok(());
        }
        Err(e)
    }
}

/// The file the shell reports its last folder in: made here, exclusively and readable by this
/// user only, so nothing planted at its name (a symlink, a FIFO, another user's file) is used,
/// and the shell only writes into it.
fn create_report() -> io::Result<PathBuf> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let n = NEXT.fetch_add(1, Ordering::SeqCst);
    let path = std::env::temp_dir().join(format!(
        "scribe-folder-{}-{nanos:x}-{n}",
        std::process::id()
    ));
    std::fs::File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    Ok(path)
}

/// The most a folder report is read: a path.
const MAX_REPORT_BYTES: u64 = 64 * 1024;

/// The last `MAX_OUTPUT_BYTES` of what both pipes wrote, in arrival order.
#[derive(Default)]
struct Captured {
    chunks: VecDeque<Vec<u8>>,
    size: usize,
}

impl Captured {
    fn keep(&mut self, chunk: &[u8]) {
        self.chunks.push_back(chunk.to_vec());
        self.size += chunk.len();
        while self.size > MAX_OUTPUT_BYTES && self.chunks.len() > 1 {
            if let Some(old) = self.chunks.pop_front() {
                self.size -= old.len();
            }
        }
    }

    fn text(&self) -> String {
        let bytes: Vec<u8> = self.chunks.iter().flatten().copied().collect();
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

/// Read a pipe to its end into `into`.
fn drain(
    mut pipe: impl Read + Send + 'static,
    into: Arc<Mutex<Captured>>,
) -> JoinHandle<io::Result<()>> {
    thread::spawn(move || {
        let mut buf = [0u8; 8192];
        loop {
            let n = match pipe.read(&mut buf) {
                Ok(0) => return Ok(()),
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            match into.lock() {
                Ok(mut captured) => captured.keep(&buf[..n]),
                Err(_) => return Err(io::Error::other("the output buffer was poisoned")),
            }
        }
    })
}

/// The folder the shell wrote on exit, and the file removed; None when it wrote none. Read as
/// bytes, never through a symlink: a folder name need not be UTF-8.
fn take_report(path: &Path) -> io::Result<Option<PathBuf>> {
    use std::os::unix::ffi::OsStrExt;
    let opened = std::fs::File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path);
    let mut bytes = Vec::new();
    let read = opened.and_then(|f| f.take(MAX_REPORT_BYTES).read_to_end(&mut bytes));
    std::fs::remove_file(path)?;
    read?;
    if bytes.is_empty() {
        return Ok(None);
    }
    Ok(Some(PathBuf::from(std::ffi::OsStr::from_bytes(&bytes))))
}

/// Wait for the shell and its pipes, then gather the result.
fn finish(
    mut child: Child,
    readers: Vec<JoinHandle<io::Result<()>>>,
    captured: &Mutex<Captured>,
    report: &Path,
) -> Result<CommandResult, String> {
    let status = child
        .wait()
        .map_err(|e| format!("waiting for the command failed: {e}"))?;
    // Like 'close' in Node: the output pipes are read to their end first.
    for reader in readers {
        match reader.join() {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Err(format!("reading the command's output failed: {e}")),
            Err(_) => return Err("reading the command's output failed".to_string()),
        }
    }
    let exit = match (status.code(), status.signal()) {
        (Some(code), _) => ChildExit::Code(code),
        (None, Some(signal)) => ChildExit::Signal(crate::term::child::signal_name(signal)),
        (None, None) => ChildExit::Failed("ended without a status".into()),
    };
    let output = captured
        .lock()
        .map_err(|_| "the output buffer was poisoned".to_string())?
        .text();
    let folder = take_report(report)
        .map_err(|e| format!("the command ran, but its folder could not be read: {e}"))?;
    Ok(CommandResult {
        exit,
        output,
        folder,
    })
}

/// Run `command` with `sh -c` in `cwd`, `$f` set to `target`, and hand the result to `deliver`
/// from a thread when it ends. Its input is /dev/null and it runs in a session of its own, with
/// no terminal: a program that asks for input (or opens /dev/tty, as sudo does) fails at once
/// instead of waiting for keys scribe is reading.
///
/// On exit the shell writes its folder to a temp file, so a `cd` can be followed. A file, not a
/// pipe: a pipe would be inherited by a job the command leaves running (`server &`), and the
/// prompt would wait for it. `PWD` is set to `cwd` so the shell keeps the path as given (not the
/// symlinks resolved), and `oldpwd` becomes `OLDPWD`, where `cd -` goes (scribe's previous root).
/// A command that replaces the EXIT trap or `exec`s reports no folder: its `cd` is not followed.
/// Err when the shell could not be started.
pub fn run_command(
    command: &str,
    cwd: &Path,
    target: &str,
    oldpwd: Option<&Path>,
    deliver: impl FnOnce(Result<CommandResult, String>) + Send + 'static,
) -> io::Result<RunningCommand> {
    let report = create_report()?;
    // bash as sh drops an OLDPWD it inherits, so it is set by the script, from a variable of its own.
    let set_old = if oldpwd.is_some() {
        "OLDPWD=$scribe_oldpwd; "
    } else {
        ""
    };
    // Kept in shell variables and the exported ones unset: the command's programs never see them.
    // All on one line with the command, so the shell's error messages keep saying "line 1".
    let prelude = format!(
        "scribe_r=$scribe_report; {set_old}unset scribe_report scribe_oldpwd; trap 'printf %s \"$PWD\" >| \"$scribe_r\"' EXIT; "
    );
    let mut shell = Command::new("sh");
    shell
        .arg("-c")
        .arg(format!("{prelude}{command}"))
        .current_dir(cwd)
        .env("f", target)
        .env("PWD", cwd)
        .env("scribe_report", &report)
        .env_remove("OLDPWD")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(old) = oldpwd {
        shell.env("scribe_oldpwd", old);
    }
    // SAFETY: setsid is async-signal-safe and touches nothing of the parent between fork and exec.
    unsafe {
        shell.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = match shell.spawn() {
        Ok(child) => child,
        Err(e) => {
            // Best effort: the error to report is the spawn's.
            let _ = std::fs::remove_file(&report);
            return Err(e);
        }
    };
    let group = child.id() as i32;
    let captured = Arc::new(Mutex::new(Captured::default()));
    let mut readers = Vec::new();
    if let Some(out) = child.stdout.take() {
        readers.push(drain(out, captured.clone()));
    }
    if let Some(err) = child.stderr.take() {
        readers.push(drain(err, captured.clone()));
    }
    let ended = Arc::new(AtomicBool::new(false));
    let ended_by_thread = ended.clone();
    thread::spawn(move || {
        let result = finish(child, readers, &captured, &report);
        ended_by_thread.store(true, Ordering::SeqCst);
        deliver(result);
    });
    Ok(RunningCommand { group, ended })
}

/// Whether a command's shell ended somewhere other than where it started. The same folder reached
/// by another path (a symlink) is no move; a folder gone since (`cd x && rm -r ../x`) still is.
pub fn changed_folder(started: &Path, ended: &Path) -> io::Result<bool> {
    if started == ended {
        return Ok(false);
    }
    let real = |p: &Path| match std::fs::canonicalize(p) {
        Ok(real) => Ok(Some(real)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    };
    match (real(started)?, real(ended)?) {
        (Some(a), Some(b)) => Ok(a != b),
        _ => Ok(true),
    }
}

/// A name or command as one status-bar line: sanitised, line breaks and tabs shown as `?`.
pub fn one_line(text: &str) -> String {
    sanitise(text).replace(['\t', '\n', '\r'], "?")
}

/// The status bar while the `!` prompt is open: the folder the command runs in (its end, within a
/// third of the row), then, typing, `$ ` and the end of the line (the plain cell after it is the
/// cursor) and Tab's matches; running, the command and how to stop it.
pub fn prompt_status(
    folder: &str,
    text: &str,
    matches: &[String],
    running: bool,
    cols: usize,
) -> Vec<Segment> {
    let place = format!("{} $ ", fit_tail(&one_line(folder), cols / 3));
    let room = cols.saturating_sub(text_width(&place));
    let shown = if running {
        format!(
            "{place}{}",
            fit_text(&one_line(text), room.saturating_sub(23))
        )
    } else {
        format!(
            "{place}{}",
            fit_tail(&one_line(text), room.saturating_sub(1))
        )
    };
    let listed = matches
        .iter()
        .map(|m| one_line(m))
        .collect::<Vec<_>>()
        .join("  ");
    let hint = if running {
        "  running, Esc stops".to_string()
    } else if listed.is_empty() {
        String::new()
    } else {
        format!(
            "  {}",
            fit_text(&listed, cols.saturating_sub(text_width(&shown) + 3))
        )
    };
    let cursor = if running { "" } else { " " };
    let used = text_width(&shown) + text_width(cursor) + text_width(&hint);
    // Past the width the painter cuts the row by cells, never inside a character.
    vec![
        seg(shown, &theme::STATUS_KEY),
        seg(cursor, &Style::PLAIN),
        seg(hint, &theme::STATUS_BAR),
        seg(" ".repeat(cols.saturating_sub(used)), &theme::STATUS_BAR),
    ]
}

/// The output panel's title: the command and how it ended.
pub fn output_title(command: &str, status: &str) -> String {
    format!(
        "$ {}  ({}; any key closes)",
        one_line(command),
        one_line(status)
    )
}

/// The output panel's rows, for a box over the whole window: the title, then the last lines that
/// fit `body_height` (the frame and the title take three rows), with how many earlier ones were left out.
pub fn output_rows(title: &str, lines: &[String], body_height: usize) -> Vec<Vec<Segment>> {
    let room = body_height.saturating_sub(3).max(1);
    let shown = if lines.len() > room {
        &lines[lines.len() - room + 1..]
    } else {
        lines
    };
    let mut rows = vec![vec![seg(format!(" {title} "), &theme::STATUS_KEY)]];
    if shown.len() < lines.len() {
        rows.push(vec![seg(
            format!(" … {} earlier lines", lines.len() - shown.len()),
            &theme::HELP_BOX,
        )]);
    }
    for line in shown {
        rows.push(vec![seg(format!(" {line} "), &Style::PLAIN)]);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    fn prompt(folder: &str, text: &str, running: bool, cols: usize) -> String {
        prompt_status(folder, text, &[], running, cols)
            .iter()
            .map(|s| s.text.as_str())
            .collect()
    }

    #[test]
    fn the_prompt_names_its_folder_and_keeps_room_for_the_command() {
        assert_eq!(prompt("~/r", "ls", false, 16), "~/r $ ls        ");
        assert!(prompt("~/r", "ls", true, 60).starts_with("~/r $ ls  running, Esc stops"));
        // A long folder keeps its end, a long line the end being typed; the row stays one row.
        let long = prompt("/a/very/long/path/to/scribe", &"x".repeat(80), false, 30);
        assert!(long.starts_with("…to/scribe $ …xxx"), "{long}");
        assert_eq!(text_width(&long), 30);
        // A folder's name cannot write to the terminal.
        assert!(!prompt("/a\n\x1b[2Jb", "", false, 40).contains(['\n', '\x1b']));
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("scribe-command-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // The folder as the shell reports it ($PWD keeps the path given, so a canonical one).
        std::fs::canonicalize(dir).unwrap()
    }

    fn run(command: &str, cwd: &Path, target: &str, oldpwd: Option<&Path>) -> CommandResult {
        let (tx, rx) = mpsc::channel();
        run_command(command, cwd, target, oldpwd, move |r| tx.send(r).unwrap()).unwrap();
        rx.recv_timeout(Duration::from_secs(10)).unwrap().unwrap()
    }

    #[test]
    fn output_lines_drop_the_final_newline_expand_tabs_and_keep_what_follows_a_return() {
        assert!(output_lines("").is_empty());
        assert_eq!(output_lines("one\ntwo\n"), ["one", "two"]);
        assert_eq!(output_lines("a\tb"), ["a    b"]);
        assert_eq!(output_lines("10%\r50%\r100%\n"), ["100%"]);
        assert!(!output_lines("\x1b]0;title\x07ok\x1b[2J")[0].contains('\x1b'));
    }

    #[test]
    fn the_status_shows_one_line_of_output_or_how_the_command_ended() {
        let ok = ChildExit::Code(0);
        assert_eq!(command_status(&ok, &["hello".into()]), "hello");
        assert_eq!(command_status(&ok, &[]), "done");
        assert_eq!(command_status(&ok, &["a".into(), "b".into()]), "done");
        assert_eq!(
            command_status(&ChildExit::Code(1), &["rm: x: No such file".into()]),
            "exit status 1: rm: x: No such file"
        );
        assert_eq!(command_status(&ChildExit::Code(2), &[]), "exit status 2");
        assert_eq!(
            command_status(&ChildExit::Signal("SIGTERM".into()), &[]),
            "stopped (SIGTERM)"
        );
    }

    #[test]
    fn runs_in_the_folder_with_f_set_and_a_hostile_name_stays_a_value() {
        let dir = scratch("hostile");
        let target = dir.join("x; touch pwned; $(touch pwned2)");
        std::fs::write(&target, "").unwrap();
        let r = run("pwd; rm \"$f\"", &dir, &target.to_string_lossy(), None);
        assert_eq!(r.exit, ChildExit::Code(0));
        assert!(output_lines(&r.output)[0].contains("scribe-command-hostile"));
        assert!(!target.exists());
        assert!(!dir.join("pwned").exists());
        assert!(!dir.join("pwned2").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn no_input_stderr_and_the_exit_status() {
        let dir = scratch("io");
        let r = run("read line || echo no-input", &dir, "", None);
        assert_eq!(
            (r.exit, r.output.as_str()),
            (ChildExit::Code(0), "no-input\n")
        );
        let r = run("echo oops >&2; exit 3", &dir, "", None);
        assert_eq!((r.exit, r.output.as_str()), (ChildExit::Code(3), "oops\n"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn reports_the_folder_after_a_cd_with_cd_minus_going_to_the_folder_given() {
        let dir = scratch("cd");
        let inner = dir.join("inner");
        std::fs::create_dir_all(&inner).unwrap();
        assert_eq!(run("true", &dir, "", None).folder, Some(dir.clone()));
        assert_eq!(run("cd inner", &dir, "", None).folder, Some(inner.clone()));
        assert_eq!(
            run("cd inner; exit 4", &dir, "", None).folder,
            Some(inner.clone())
        );
        assert_eq!(
            run("cd - >/dev/null", &dir, "", Some(&inner)).folder,
            Some(inner.clone())
        );
        // The folder report stays out of the output.
        assert_eq!(run("cd inner", &dir, "", None).output, "");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn does_not_wait_for_a_background_job_nor_show_it_scribes_variables() {
        let dir = scratch("job");
        let started = Instant::now();
        let r = run(
            "sleep 3 >/dev/null 2>&1 & echo \"${scribe_report-unset} ${scribe_oldpwd-unset}\"",
            &dir,
            "",
            Some(&dir),
        );
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(r.output, "unset unset\n");
        assert_eq!(r.folder, Some(dir.clone()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_folder_reached_through_a_symlink_is_kept_as_given() {
        let dir = scratch("link");
        let via = dir.join("self");
        std::os::unix::fs::symlink(&dir, &via).unwrap();
        assert_eq!(run("true", &via, "", None).folder, Some(via.clone()));
        assert!(!changed_folder(&dir, &via).unwrap());
        assert!(changed_folder(&dir, &dir.join("gone")).unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn stop_ends_the_command_and_what_it_started() {
        let dir = scratch("stop");
        let (tx, rx) = mpsc::channel();
        let running = run_command("sleep 30; echo late", &dir, "", None, move |r| {
            tx.send(r).unwrap()
        })
        .unwrap();
        thread::sleep(Duration::from_millis(100));
        let started = Instant::now();
        running.stop().unwrap();
        let r = rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_ne!(r.exit, ChildExit::Code(0));
        assert_eq!(r.output, "");
        // Stopping again after the end is harmless.
        running.stop().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_output_panel_keeps_the_last_lines_that_fit() {
        let lines: Vec<String> = (0..10).map(|i| format!("L{i}")).collect();
        let rows = output_rows("$ x", &lines, 8);
        let texts: Vec<String> = rows
            .iter()
            .map(|r| r.iter().map(|s| s.text.as_str()).collect())
            .collect();
        assert_eq!(
            texts,
            [
                " $ x ",
                " … 6 earlier lines",
                " L6 ",
                " L7 ",
                " L8 ",
                " L9 "
            ]
        );
        assert_eq!(
            output_title("ls\x1b", "done"),
            "$ ls  (done; any key closes)"
        );
    }
}
