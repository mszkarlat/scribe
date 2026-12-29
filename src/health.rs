// `scribe --health`: what scribe needs and what it uses, checked one by one. The checks are pure
// decisions on facts gathered in `gather_facts`, so each rule has a unit test.
use std::io::{self, IsTerminal, Read, Write};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::config::{config_path_from_env, load_config};
use crate::diagram::render::diagram_font;
use crate::nav::clipboard::clipboard_tool;
use crate::nav::editor::{editor_program, editor_string};
use crate::nav::shell::shell_command;
use crate::style::text::{Style, render_segments, seg};
use crate::term::caps::{Caps, GRAPHICS_QUERY, Probe, QUERY, ReplyKind};
use crate::term::input::{Key, KeyDecoder};

/// Ok: works. Warn: missing, and what is lost. Fail: scribe cannot run. Look: only your eyes can tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Ok,
    Warn,
    Fail,
    Look,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    pub name: &'static str,
    pub status: Status,
    pub detail: String,
}

fn check(name: &'static str, status: Status, detail: impl Into<String>) -> Check {
    Check {
        name,
        status,
        detail: detail.into(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigFacts {
    pub path: PathBuf,
    pub exists: bool,
    pub error: Option<String>,
    pub icons: bool,
}

/// A program the user chose, and where it was found on PATH (None: nowhere).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    pub command: String,
    pub found: Option<PathBuf>,
}

/// Everything the checks decide on, gathered once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Facts {
    pub config: ConfigFacts,
    pub git: Option<PathBuf>,
    pub editor: Program,
    /// None when no clipboard tool applies (another platform, or SCRIBE_CLIPBOARD=osc52).
    pub clipboard: Option<Program>,
    pub shell: Program,
    /// The family diagrams are drawn in, and whether it is the bundled subset.
    pub font: (String, bool),
    /// The terminal's name and answers; None when not run in a terminal.
    pub terminal: Option<(Option<String>, Caps)>,
}

/// The checks, in the order they are printed.
pub fn health_checks(f: &Facts) -> Vec<Check> {
    let mut checks = Vec::new();
    let path = f.config.path.display();
    checks.push(match (&f.config.error, f.config.exists) {
        (Some(error), _) => check(
            "config",
            Status::Fail,
            format!("{error} (scribe --config opens it)"),
        ),
        (None, false) => check(
            "config",
            Status::Ok,
            format!("none, the defaults apply (scribe --config writes {path})"),
        ),
        (None, true) => check("config", Status::Ok, path.to_string()),
    });
    checks.push(match &f.git {
        Some(git) => check("git", Status::Ok, git.display().to_string()),
        None => check(
            "git",
            Status::Warn,
            "not found: ignored files are not greyed, c / d / s need it, and finding a file walks every folder",
        ),
    });
    checks.push(match &f.editor.found {
        Some(found) => check(
            "editor",
            Status::Ok,
            format!("{} ({})", f.editor.command, found.display()),
        ),
        None => check(
            "editor",
            Status::Warn,
            format!(
                "\"{}\" not found: e and --config cannot open files (set $VISUAL or $EDITOR)",
                f.editor.command
            ),
        ),
    });
    checks.push(match &f.clipboard {
        None => check(
            "clipboard",
            Status::Warn,
            "no clipboard tool: copying relies on the terminal accepting OSC 52",
        ),
        Some(Program {
            command,
            found: None,
        }) => check(
            "clipboard",
            Status::Warn,
            format!("{command} not found: copying relies on the terminal accepting OSC 52"),
        ),
        Some(Program {
            found: Some(found), ..
        }) => check("clipboard", Status::Ok, found.display().to_string()),
    });
    checks.push(match &f.shell.found {
        Some(found) => check("shell", Status::Ok, found.display().to_string()),
        None => check(
            "shell",
            Status::Warn,
            format!("\"{}\" not found: ! cannot run commands", f.shell.command),
        ),
    });
    let (family, bundled) = &f.font;
    checks.push(if *bundled {
        check(
            "diagrams",
            Status::Warn,
            "no sans-serif font found: diagrams use the bundled DejaVu Sans subset (Latin, arrows, box drawing)",
        )
    } else {
        check("diagrams", Status::Ok, format!("drawn in {family}"))
    });
    match &f.terminal {
        None => checks.push(check(
            "terminal",
            Status::Warn,
            "not run in a terminal: run scribe --health in one to check images and colours",
        )),
        Some((name, caps)) => {
            let name = name.as_deref().unwrap_or("terminal");
            checks.push(if caps.graphics {
                check(
                    "images",
                    Status::Ok,
                    format!("{name} shows images: mermaid diagrams are drawn"),
                )
            } else {
                check(
                    "images",
                    Status::Warn,
                    format!("{name} has no Kitty graphics: mermaid diagrams are shown as text"),
                )
            });
            checks.push(match &caps.bg {
                Some(bg) => check(
                    "background",
                    Status::Ok,
                    format!("{bg}: the explorer is drawn darker"),
                ),
                None => check(
                    "background",
                    Status::Warn,
                    format!(
                        "{name} does not report its background: the explorer is not drawn darker"
                    ),
                ),
            });
        }
    }
    checks.push(if f.config.icons {
        check(
            "icons",
            Status::Look,
            "this should be a folder: \u{f07b}  (a box or nothing: use a Nerd Font, or set icons = false)",
        )
    } else {
        check("icons", Status::Ok, "off (icons = false)")
    });
    checks
}

/// 1 when scribe cannot run (any check failed), else 0.
pub fn health_exit_code(checks: &[Check]) -> u8 {
    if checks.iter().any(|c| c.status == Status::Fail) {
        1
    } else {
        0
    }
}

fn mark(status: Status) -> (&'static str, Style) {
    let style = |fg: u8, bold: bool| Style {
        fg: Some(fg),
        bold,
        ..Style::PLAIN
    };
    match status {
        Status::Ok => ("✓", style(2, false)),
        Status::Warn => ("!", style(3, true)),
        Status::Fail => ("✗", style(1, true)),
        Status::Look => ("?", style(6, true)),
    }
}

/// The report: one line per check, its mark coloured when `color`.
pub fn health_report(checks: &[Check], color: bool) -> String {
    let name_w = checks.iter().map(|c| c.name.len()).max().unwrap_or(0);
    checks
        .iter()
        .map(|c| {
            let (glyph, style) = mark(c.status);
            let segs = [
                seg(format!("  {glyph} "), &style),
                seg(format!("{:<name_w$}  {}", c.name, c.detail), &Style::PLAIN),
            ];
            render_segments(&segs, color)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Where `program` is: itself when it has a slash, else the first executable on PATH.
pub fn find_program(
    program: &str,
    path_var: Option<&str>,
    is_executable: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    if program.contains('/') {
        let path = PathBuf::from(program);
        return is_executable(&path).then_some(path);
    }
    path_var?
        .split(':')
        .filter(|dir| Path::new(dir).is_absolute())
        .map(|dir| Path::new(dir).join(program))
        .find(|path| is_executable(path))
}

fn executable(path: &Path) -> bool {
    let Ok(c) = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()) else {
        return false;
    };
    // SAFETY: a valid NUL-terminated path; access() only reads it.
    unsafe { libc::access(c.as_ptr(), libc::X_OK) == 0 }
}

/// Raw mode for the probe, restored when dropped (also on an early return).
struct RawMode;

impl RawMode {
    fn enter() -> io::Result<RawMode> {
        crossterm::terminal::enable_raw_mode()?;
        Ok(RawMode)
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        if let Err(e) = crossterm::terminal::disable_raw_mode() {
            eprintln!("scribe: cannot restore the terminal mode: {e}");
        }
    }
}

/// How long `--health` waits for the terminal's answers: longer than the viewer does, since
/// nothing waits on it, so a slow link (ssh) still answers in time.
const HEALTH_TIMEOUT_MS: u64 = 2000;

/// Ask the terminal what it can do, as the viewer does at startup (answered, or timed out).
/// Answers still on their way are discarded before the terminal goes back to the shell, which
/// would otherwise read them as typed text.
fn probe_terminal() -> io::Result<Caps> {
    let _raw = RawMode::enter()?;
    let caps = read_answers();
    // SAFETY: tcflush only discards input queued on this descriptor.
    unsafe { libc::tcflush(io::stdin().as_raw_fd(), libc::TCIFLUSH) };
    caps
}

fn read_answers() -> io::Result<Caps> {
    let mut stdout = io::stdout();
    // Wiped at once: a terminal that does not know the graphics query prints it as text.
    stdout.write_all(format!("{GRAPHICS_QUERY}\r\x1b[K{QUERY}").as_bytes())?;
    stdout.flush()?;
    let mut stdin = io::stdin();
    let fd = stdin.as_raw_fd();
    let start = Instant::now();
    let deadline = start + Duration::from_millis(HEALTH_TIMEOUT_MS);
    let mut probe = Probe::default();
    let mut decoder = KeyDecoder::default();
    let mut buf = [0u8; 4096];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(probe.result);
        }
        let mut poll = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd, for the duration of the call.
        let ready = unsafe { libc::poll(&mut poll, 1, left.as_millis() as i32) };
        if ready < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        if ready == 0 {
            return Ok(probe.result);
        }
        let n = stdin.read(&mut buf)?;
        if n == 0 {
            return Ok(probe.result);
        }
        let now = start.elapsed().as_millis() as u64;
        for key in decoder.feed_bytes(&buf[..n], now) {
            if let Key::Reply(seq) = key
                && probe.reply(&seq) == ReplyKind::Done
            {
                return Ok(probe.result);
            }
        }
    }
}

/// Look everything up: the config, the programs, the diagram font, and the terminal when there is one.
pub fn gather_facts() -> io::Result<Facts> {
    let path = config_path_from_env()?;
    let (error, icons) = match load_config(&path) {
        Ok(config) => (None, config.icons),
        Err(e) => (Some(e), true),
    };
    let env = |name: &str| std::env::var(name).ok();
    let path_var = env("PATH");
    let find = |program: &str| find_program(program, path_var.as_deref(), executable);
    let editor = editor_string(env("VISUAL").as_deref(), env("EDITOR").as_deref());
    let clipboard = clipboard_tool(env).map(|(tool, _)| Program {
        found: find(&tool),
        command: tool,
    });
    let shell = shell_command(env("SHELL").as_deref()).file;
    let in_terminal = io::stdin().is_terminal() && io::stdout().is_terminal();
    let terminal = if in_terminal {
        Some((env("TERM_PROGRAM"), probe_terminal()?))
    } else {
        None
    };
    Ok(Facts {
        config: ConfigFacts {
            exists: path.exists(),
            path,
            error,
            icons,
        },
        git: find("git"),
        editor: Program {
            found: find(&editor_program(&editor)),
            command: editor,
        },
        clipboard,
        shell: Program {
            found: find(&shell),
            command: shell,
        },
        font: diagram_font(),
        terminal,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> Facts {
        let found = |p: &str| Some(PathBuf::from(p));
        Facts {
            config: ConfigFacts {
                path: "/c/scribe/config.toml".into(),
                exists: true,
                error: None,
                icons: true,
            },
            git: found("/usr/bin/git"),
            editor: Program {
                command: "vim".into(),
                found: found("/usr/bin/vim"),
            },
            clipboard: Some(Program {
                command: "pbcopy".into(),
                found: found("/usr/bin/pbcopy"),
            }),
            shell: Program {
                command: "/bin/zsh".into(),
                found: found("/bin/zsh"),
            },
            font: ("Helvetica".into(), false),
            terminal: Some((
                Some("ghostty".into()),
                Caps {
                    graphics: true,
                    bg: Some("#1e1e2e".into()),
                    ..Caps::default()
                },
            )),
        }
    }

    fn status_of(checks: &[Check], name: &str) -> Status {
        checks
            .iter()
            .find(|c| c.name == name)
            .map(|c| c.status)
            .unwrap()
    }

    #[test]
    fn all_found_is_ok_with_the_icon_to_look_at() {
        let checks = health_checks(&facts());
        let names: Vec<&str> = checks.iter().map(|c| c.name).collect();
        assert_eq!(
            names,
            [
                "config",
                "git",
                "editor",
                "clipboard",
                "shell",
                "diagrams",
                "images",
                "background",
                "icons"
            ]
        );
        assert!(
            checks
                .iter()
                .all(|c| matches!(c.status, Status::Ok | Status::Look))
        );
        assert_eq!(health_exit_code(&checks), 0);
    }

    #[test]
    fn a_broken_config_fails_and_missing_programs_warn() {
        let mut f = facts();
        f.config.error = Some("config.toml: unknown setting \"x\"".into());
        f.git = None;
        f.editor.found = None;
        f.terminal = Some((None, Caps::default()));
        f.font = ("DejaVu Sans".into(), true);
        let checks = health_checks(&f);
        assert_eq!(status_of(&checks, "config"), Status::Fail);
        for name in ["git", "editor", "images", "background", "diagrams"] {
            assert_eq!(status_of(&checks, name), Status::Warn, "{name}");
        }
        assert_eq!(health_exit_code(&checks), 1);
    }

    #[test]
    fn finds_programs_on_path_or_by_their_own_path() {
        let exists = |p: &Path| p == Path::new("/b/git") || p == Path::new("/x/vi");
        assert_eq!(
            find_program("git", Some("rel:/a:/b"), exists),
            Some(PathBuf::from("/b/git"))
        );
        assert_eq!(
            find_program("/x/vi", None, exists),
            Some(PathBuf::from("/x/vi"))
        );
        assert_eq!(find_program("nope", Some("/a:/b"), exists), None);
    }

    #[test]
    fn the_report_lines_up_names_and_colours_only_when_asked() {
        let checks = [
            check("git", Status::Ok, "/usr/bin/git"),
            check("clipboard", Status::Warn, "x"),
        ];
        assert_eq!(
            health_report(&checks, false),
            "  ✓ git        /usr/bin/git\n  ! clipboard  x"
        );
        assert!(health_report(&checks, true).contains('\x1b'));
    }
}
