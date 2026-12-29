// The `!` prompt: run a shell command line in the folder being browsed, or that of a file opened
// with `o`, which the prompt names (`$f` the row under the explorer's cursor, else the file
// shown), its output in a panel, `cd` followed; Enter on an empty prompt hands the terminal to
// $SHELL. Tab completes programs and file names.
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::nav::command::{
    CommandResult, RunningCommand, changed_folder, command_status, output_lines, output_title,
    prompt_status,
};
use crate::nav::complete::{
    Candidate, command_candidates, complete_line, file_candidates, last_word,
};
use crate::nav::shell::{ShellPlace, shell_folder};
use crate::style::text::{Segment, sanitise};
use crate::term::child::ChildExit;

use super::browse::from_home;
use super::{Mode, Outcome, Viewer};

/// The prompt's state.
#[derive(Default)]
pub(crate) struct CommandState {
    pub text: String,
    pub matches: Vec<String>,
    /// The file picked in the find box (`o`): commands run in its folder until another file is
    /// shown or another folder browsed.
    pub opened: Option<PathBuf>,
    /// The command running, its line, and the folder it started in.
    pub running: Option<(RunningCommand, String, PathBuf)>,
    /// A finished command's output: its title and lines.
    pub output: Option<(String, Vec<String>)>,
    /// The programs on $PATH, read once for Tab.
    programs: Option<Vec<Candidate>>,
}

impl Viewer {
    pub(super) fn open_command(&mut self) -> Outcome {
        self.set_mode(Mode::Command);
        self.command.text.clear();
        self.command.matches.clear();
        Outcome::Paint
    }

    /// Where a command or shell starts: the folder of a file opened with `o` while it is
    /// shown, else the browsed folder, else the shown file's.
    fn command_folder(&self) -> PathBuf {
        if let Some(opened) = &self.command.opened
            && self.path.as_ref() == Some(opened)
            && let Some(folder) = opened.parent()
        {
            return folder.to_path_buf();
        }
        shell_folder(&ShellPlace {
            root: self.explorer_root(),
            shown: self.shown_absolute(),
            cwd: std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/")),
        })
    }

    fn shown_absolute(&self) -> Option<PathBuf> {
        self.path
            .as_ref()
            .map(|p| std::path::absolute(p).unwrap_or_else(|_| p.clone()))
    }

    /// `$f`: the explorer row under the cursor (when the explorer has the keys), else the file
    /// shown (when it is inside the browsed folder), else empty.
    fn command_target(&mut self) -> String {
        let focused = self.explorer_focused && self.explorer_cols() > 0;
        let cursor = if focused {
            self.explorer.as_mut().and_then(|e| e.current())
        } else {
            None
        };
        let root = self.explorer_root();
        cursor
            .map(|row| row.path)
            .or_else(|| {
                self.shown_absolute()
                    .filter(|s| root.as_ref().is_none_or(|r| s.starts_with(r)))
            })
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// The status bar while the prompt is open or its command runs, led by the folder it runs in.
    pub(super) fn command_status_bar(&self) -> Vec<Segment> {
        let folder = match &self.command.running {
            Some((_, _, started)) => started.clone(),
            None => self.command_folder(),
        };
        prompt_status(
            &from_home(&folder.to_string_lossy(), self.home.as_deref()),
            &self.command.text,
            &self.command.matches,
            self.command.running.is_some(),
            self.cols,
        )
    }

    pub(super) fn command_key(
        &mut self,
        name: &str,
        ctrl: bool,
        alt: bool,
        now: Instant,
    ) -> Outcome {
        self.command.matches.clear();
        match name {
            "escape" => {
                self.mode = Mode::Normal;
                Outcome::Paint
            }
            "tab" => {
                self.complete();
                Outcome::Paint
            }
            "enter" => {
                self.mode = Mode::Normal;
                let line = self.command.text.trim().to_string();
                let folder = self.command_folder();
                if line.is_empty() {
                    return Outcome::Shell(folder);
                }
                match std::fs::metadata(&folder) {
                    Ok(meta) if meta.is_dir() => {}
                    Ok(_) => {
                        self.notify(&format!("not a folder: {}", folder.display()), 4000, now);
                        return Outcome::Paint;
                    }
                    Err(e) => {
                        self.notify(&format!("cannot run here: {e}"), 4000, now);
                        return Outcome::Paint;
                    }
                }
                Outcome::RunCommand {
                    line,
                    folder,
                    target: self.command_target(),
                }
            }
            "backspace" => {
                self.command.text.pop();
                Outcome::Paint
            }
            "u" if ctrl => {
                self.command.text.clear();
                Outcome::Paint
            }
            _ if ctrl || alt || name.chars().count() != 1 => Outcome::Ignore,
            _ => {
                self.command.text.push_str(name);
                Outcome::Paint
            }
        }
    }

    /// Tab: complete the last word, a program name for the first word, else a file name.
    fn complete(&mut self) {
        let Some(word) = last_word(&self.command.text) else {
            return;
        };
        let folder = self.command_folder();
        let candidates = if word.command && !word.value.contains('/') {
            if self.command.programs.is_none() {
                match command_candidates(std::env::var("PATH").ok().as_deref()) {
                    Ok(list) => self.command.programs = Some(list),
                    Err(e) => {
                        self.command.matches = vec![format!("cannot complete: {e}")];
                        return;
                    }
                }
            }
            self.command.programs.clone().unwrap_or_default()
        } else {
            let home = std::env::var_os("HOME").map(PathBuf::from);
            match file_candidates(&word, &folder, home.as_deref()) {
                Ok(list) => list,
                Err(e) => {
                    self.command.matches = vec![format!("cannot complete: {e}")];
                    return;
                }
            }
        };
        let completed = complete_line(&self.command.text, &word, &candidates);
        self.command.text = completed.line;
        self.command.matches = completed.matches;
    }

    /// For the run loop: the previous root, where `cd -` goes.
    pub fn previous_root(&self) -> Option<&Path> {
        self.previous_root.as_deref()
    }

    /// The command started: keep its handle so Esc can stop it; the prompt says it runs.
    pub fn command_started(&mut self, running: RunningCommand, line: String, folder: PathBuf) {
        self.command.running = Some((running, line, folder));
        self.mode = Mode::Command;
    }

    /// The command could not start.
    pub fn command_failed_to_start(&mut self, error: &str, now: Instant) {
        self.notify(
            &command_status(&ChildExit::Failed(error.to_string()), &[]),
            4000,
            now,
        );
    }

    pub(super) fn stop_command(&mut self, now: Instant) -> Outcome {
        if let Some((running, _, _)) = &self.command.running
            && let Err(e) = running.stop()
        {
            self.notify(&format!("cannot stop the command: {e}"), 4000, now);
        }
        Outcome::Paint
    }

    /// Stop a running command (on quit).
    pub fn stop_running_command(&self) -> std::io::Result<()> {
        match &self.command.running {
            Some((running, _, _)) => running.stop(),
            None => Ok(()),
        }
    }

    /// The command ended: follow its `cd` when browsing, read the folders again, show its output
    /// (a panel for several lines) and say how it went. `Select`: the re-root opens a file.
    pub fn command_finished(
        &mut self,
        result: Result<CommandResult, String>,
        now: Instant,
    ) -> Outcome {
        let Some((_, line, started)) = self.command.running.take() else {
            return Outcome::Ignore;
        };
        self.mode = Mode::Normal;
        let result = match result {
            Ok(r) => r,
            Err(note) => {
                self.notify(&note, 4000, now);
                self.refresh_explorer();
                return Outcome::Paint;
            }
        };
        let mut note: Option<String> = None;
        let outcome;
        let moved = match (&result.folder, &result.exit) {
            (Some(ended), exit) if !matches!(exit, ChildExit::Signal(_)) => {
                match changed_folder(&started, ended) {
                    Ok(moved) => moved.then(|| ended.clone()),
                    Err(e) => {
                        note = Some(format!("cannot follow the cd: {e}"));
                        None
                    }
                }
            }
            _ => None,
        };
        match moved {
            Some(ended) if self.explorer.is_some() => {
                outcome = self.reroot(ended.clone());
                let name = ended
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| ended.display().to_string());
                note = Some(format!("browsing {}/", super::one_line(&name)));
            }
            Some(_) => {
                note = Some("cd is followed only when browsing a folder".into());
                self.refresh_explorer();
                outcome = self.sync_explorer();
            }
            None => {
                self.refresh_explorer();
                outcome = self.sync_explorer();
            }
        }
        let lines = output_lines(&result.output);
        let mut status = command_status(&result.exit, &lines);
        if let Some(n) = &note {
            status = format!("{status} · {n}");
        }
        if lines.len() > 1 {
            self.command.output = Some((output_title(&line, &status), lines));
            self.set_mode(Mode::Output);
        }
        self.notify(&sanitise(&status), 4000, now);
        // The run loop also reads the file shown again, when the command changed it.
        outcome
    }
}
