// The hand-off to a shell (`!` with nothing typed): which shell, which folder it starts in, and
// how to word the outcome.
use std::path::{Path, PathBuf};

use crate::term::child::ChildExit;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellCommand {
    /// The program to run: $SHELL, or `sh` when it is unset or blank.
    pub file: String,
    /// Its basename, for messages.
    pub name: String,
}

pub fn shell_command(shell: Option<&str>) -> ShellCommand {
    let file = shell
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("sh")
        .to_string();
    let name = file.rsplit('/').next().unwrap_or(&file).to_string();
    ShellCommand { file, name }
}

/// What the explorer row under the cursor is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorKind {
    Dir,
    File,
    /// A folder that could not be read.
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellPlace {
    /// The explorer row under the cursor, when the explorer has the keys.
    pub cursor: Option<(PathBuf, CursorKind)>,
    /// The absolute path of the file shown, if any.
    pub shown: Option<PathBuf>,
    /// The folder being browsed, in browse mode.
    pub root: Option<PathBuf>,
    pub cwd: PathBuf,
}

fn parent(path: &Path) -> PathBuf {
    path.parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// The folder a shell or command starts in: the folder under the explorer's cursor (a file's or
/// an unreadable folder's parent), else the shown file's folder, else the browsed folder, else
/// the working folder.
pub fn shell_folder(place: &ShellPlace) -> PathBuf {
    if let Some((path, kind)) = &place.cursor {
        return if *kind == CursorKind::Dir {
            path.clone()
        } else {
            parent(path)
        };
    }
    if let Some(shown) = &place.shown {
        return parent(shown);
    }
    place.root.clone().unwrap_or_else(|| place.cwd.clone())
}

/// The status after the shell returns, or None for a normal exit. A shell's exit status is that
/// of its last command, so a non-zero status is not reported as a failure.
pub fn shell_outcome(cmd: &ShellCommand, exit: &ChildExit) -> Option<String> {
    match exit {
        ChildExit::Failed(error) => {
            Some(format!("could not start shell \"{}\": {error}", cmd.name))
        }
        ChildExit::Signal(signal) => Some(format!("shell \"{}\" was killed ({signal})", cmd.name)),
        ChildExit::Code(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_shell_or_sh_when_it_is_unset_or_blank() {
        assert_eq!(
            shell_command(Some("/bin/zsh")),
            ShellCommand {
                file: "/bin/zsh".into(),
                name: "zsh".into()
            }
        );
        assert_eq!(
            shell_command(Some("  ")),
            ShellCommand {
                file: "sh".into(),
                name: "sh".into()
            }
        );
        assert_eq!(
            shell_command(None),
            ShellCommand {
                file: "sh".into(),
                name: "sh".into()
            }
        );
    }

    fn place() -> ShellPlace {
        ShellPlace {
            cursor: None,
            shown: None,
            root: None,
            cwd: "/work".into(),
        }
    }

    #[test]
    fn starts_under_the_cursor_or_in_the_parent_of_a_file_or_an_unreadable_folder() {
        let at = |path: &str, kind| ShellPlace {
            cursor: Some((path.into(), kind)),
            shown: Some("/r/a.md".into()),
            ..place()
        };
        assert_eq!(
            shell_folder(&at("/r/docs", CursorKind::Dir)),
            Path::new("/r/docs")
        );
        assert_eq!(
            shell_folder(&at("/r/docs/a.md", CursorKind::File)),
            Path::new("/r/docs")
        );
        assert_eq!(
            shell_folder(&at("/r/locked", CursorKind::Error)),
            Path::new("/r")
        );
    }

    #[test]
    fn falls_back_to_the_shown_file_then_the_browsed_folder_then_the_working_folder() {
        assert_eq!(
            shell_folder(&ShellPlace {
                shown: Some("/r/docs/a.md".into()),
                root: Some("/r".into()),
                ..place()
            }),
            Path::new("/r/docs")
        );
        assert_eq!(
            shell_folder(&ShellPlace {
                root: Some("/r".into()),
                ..place()
            }),
            Path::new("/r")
        );
        assert_eq!(shell_folder(&place()), Path::new("/work"));
    }

    #[test]
    fn says_nothing_for_an_exit_status_and_reports_a_start_failure_or_a_kill() {
        let cmd = shell_command(Some("/bin/zsh"));
        assert_eq!(shell_outcome(&cmd, &ChildExit::Code(0)), None);
        assert_eq!(shell_outcome(&cmd, &ChildExit::Code(1)), None);
        assert_eq!(
            shell_outcome(&cmd, &ChildExit::Failed("spawn ENOENT".into())).as_deref(),
            Some("could not start shell \"zsh\": spawn ENOENT")
        );
        assert_eq!(
            shell_outcome(&cmd, &ChildExit::Signal("SIGKILL".into())).as_deref(),
            Some("shell \"zsh\" was killed (SIGKILL)")
        );
    }
}
