// Browse mode: the explorer to the left of the document, opening the file under its cursor, the
// find-a-file and cd boxes, `h` / `l` to browse another folder, and the info strip (`m`).
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Instant, SystemTime};

use crate::explorer::commits::{CommitRow, span_of};
use crate::explorer::files::FileScope;
use crate::explorer::finder::{Finder, FinderKind, Listed};
use crate::explorer::icons::{file_icon, folder_icon_for};
use crate::explorer::load::Loaded;
use crate::explorer::meta::{META_ROWS, meta_line, meta_rows, read_meta};
use crate::explorer::modes::{self, View};
use crate::explorer::pane::{
    Explorer, ExplorerAction, Fetched, Ticket, line_count_segments, row_cells, row_style,
};
use crate::explorer::preview::{Content, Request, Target};
use crate::explorer::status::{ChangeList, Pathspec};
use crate::explorer::watch::Stale;
use crate::highlight::worker::BlockKey;
use crate::layout::{DiagramText, LayoutOptions, layout};
use crate::nav::changes::NoMarks;
use crate::nav::state::SavedPosition;
use crate::style::text::{
    Segment, Style, fit_tail, fit_text, pad_right, seg, segments_width, text_width,
    truncate_segments,
};
use crate::style::theme;
use crate::term::input::WheelDir;
use crate::ui::highlights::Asker;

use super::finder_box::{Geometry, Split, draw_panes, finder_geometry};
use super::{MULTI_CLICK, Mode, NOTE_MS, Outcome, Viewer, WHEEL_ROWS, one_line, place_box};

/// How long a background listing's failure stays on screen, as the run loop's git errors do.
const ERROR_NOTE_MS: u64 = 4000;
/// Cells left blank either side of the find box's preview, inside its pane.
const PREVIEW_MARGIN: usize = 1;

/// The explorer is `DEFAULT_WIDTH` wide, as Neovim's snacks explorer is, until `<` / `>`, a drag
/// of its border (or the config) set its width; always within `MIN_WIDTH` and what leaves the
/// document `DOCUMENT_MIN_COLS`. It hides below `EXPLORER_MIN_COLS`.
const DEFAULT_WIDTH: usize = 40;
const MIN_WIDTH: usize = 12;
const WIDTH_STEP: usize = 4;
const EXPLORER_MIN_COLS: usize = 50;
const DOCUMENT_MIN_COLS: usize = 30;
/// Beside the document from a window this wide; narrower, above it once the body has
/// `STACKED_FROM_ROWS` rows, taking `STACKED_SHARE` percent of them (its rule not counted).
const SIDE_FROM_COLS: usize = 80;
const STACKED_FROM_ROWS: usize = 20;
const STACKED_SHARE: usize = 40;

/// Where the explorer sits in the body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Arrangement {
    /// Hidden, or no room for it.
    None,
    /// Left of the document: its width, a `│` border after it.
    Side { cols: usize },
    /// Above the document, the window's width: its rows, a `─` rule under them.
    Stacked { rows: usize },
}
/// The mode bar and the info strip show only while they leave the tree at least this many rows.
const MIN_TREE_ROWS: usize = 8;

impl Viewer {
    /// Where the explorer sits: beside the document in a wide window, above it in a narrow and
    /// tall one, beside it again in a narrow and short one while it fits, else nowhere.
    pub(super) fn arrangement(&self) -> Arrangement {
        if self.explorer.is_none() || !self.explorer_shown {
            return Arrangement::None;
        }
        let rows = self.screen_rows();
        if self.cols < SIDE_FROM_COLS && rows >= STACKED_FROM_ROWS {
            return Arrangement::Stacked {
                rows: (rows - 1) * STACKED_SHARE / 100,
            };
        }
        if self.cols < EXPLORER_MIN_COLS {
            return Arrangement::None;
        }
        let width = self.explorer_width.unwrap_or(DEFAULT_WIDTH);
        Arrangement::Side {
            cols: self.clamp_explorer(width),
        }
    }

    /// Cells the explorer takes across (0: none, hidden, or the window is too small), border not
    /// counted; the window's width when stacked.
    pub(super) fn explorer_cols(&self) -> usize {
        match self.arrangement() {
            Arrangement::None => 0,
            Arrangement::Side { cols } => cols,
            Arrangement::Stacked { .. } => self.cols,
        }
    }

    /// Rows the explorer takes down, its mode bar and info strip included: the body beside the
    /// document, its share above it, the rule under it not counted.
    fn explorer_rows(&self) -> usize {
        match self.arrangement() {
            Arrangement::None => 0,
            Arrangement::Side { .. } => self.screen_rows(),
            Arrangement::Stacked { rows } => rows,
        }
    }

    /// The document's first screen row: past the stacked explorer and its rule, else 0.
    pub(super) fn doc_top(&self) -> usize {
        match self.arrangement() {
            Arrangement::Stacked { rows } => rows + 1,
            _ => 0,
        }
    }

    fn clamp_explorer(&self, width: usize) -> usize {
        width
            .min(self.cols.saturating_sub(1 + DOCUMENT_MIN_COLS))
            .max(MIN_WIDTH)
    }

    /// Rows the info strip takes under the tree (its rule and rows): 0 when off or too short.
    fn strip_rows(&self) -> usize {
        if !self.meta_shown || self.explorer_cols() == 0 {
            return 0;
        }
        let rows = META_ROWS + 1;
        if self.explorer_rows().saturating_sub(self.bar_rows() + rows) >= MIN_TREE_ROWS {
            rows
        } else {
            0
        }
    }

    /// Rows the mode bar takes under the tree: 1 in a git folder with room for it, else 0.
    fn bar_rows(&self) -> usize {
        let in_git = self.explorer.as_ref().is_some_and(|e| e.in_git());
        if !in_git || self.explorer_cols() == 0 || self.explorer_rows() <= MIN_TREE_ROWS {
            return 0;
        }
        1
    }

    /// Rows the explorer's tree takes: its rows, less the mode bar and the info strip.
    pub(super) fn explorer_height(&self) -> usize {
        self.explorer_rows()
            .saturating_sub(self.bar_rows() + self.strip_rows())
            .max(1)
    }

    /// Which of the explorer's views is on, from the state `c` and `d` keep.
    pub(super) fn view(&self) -> View {
        if self.git.head_marks {
            return View::Diff;
        }
        if self.explorer.as_ref().is_some_and(|e| e.showing_changes()) {
            return View::Changed;
        }
        View::All
    }

    /// The bar marks `a`, `c` and `d` only while they still mean these views.
    fn bar_shows_keys(&self) -> bool {
        !["a", "c", "d"]
            .iter()
            .any(|key| self.keys.contains_key(*key))
    }

    /// A click on the mode bar goes to that view.
    fn bar_click(&mut self, col: usize, now: Instant) -> Outcome {
        let view = self.view();
        let width = self.explorer_cols();
        let Some(wanted) = modes::view_at(col, view, width) else {
            return Outcome::Ignore;
        };
        self.set_view(wanted, now)
    }

    /// Go to `wanted` (`a`, `c`, `d` or a click on the bar); on the view that is on, nothing.
    fn set_view(&mut self, wanted: View, now: Instant) -> Outcome {
        if wanted == self.view() {
            return Outcome::Ignore;
        }
        match wanted {
            View::All => self.show_every_file(now),
            View::Changed => self.show_changes(now),
            View::Diff => self.show_diff(now),
        }
    }

    /// The tree got shorter or taller: keep the cursor in view.
    pub(super) fn keep_cursor_in_view(&mut self) {
        let height = self.explorer_height();
        if let Some(e) = self.explorer.as_mut()
            && let Some(row) = e.current()
        {
            e.select(&row.path, Some(height));
        }
    }

    fn explorer_has_keys(&self) -> bool {
        self.explorer_focused && self.explorer_cols() > 0
    }

    /// What the status bar calls the document: browse mode names it from the folder down.
    pub(super) fn shown_name(&self) -> String {
        if self.from_stdin {
            return "stdin".into();
        }
        let root = self.explorer.as_ref().map(|e| e.root().to_path_buf());
        match (&self.path, root) {
            (None, Some(root)) => format!(
                "{}/",
                root.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| root.display().to_string())
            ),
            (Some(path), Some(root)) => match path.strip_prefix(&root) {
                Ok(rel) => rel.display().to_string(),
                Err(_) => path.display().to_string(),
            },
            (Some(path), None) => path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| self.name.clone()),
            (None, None) => self.name.clone(),
        }
    }

    /// The file shown, for the run loop (watching, reloading, editing, remembering).
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Browse mode: show another file. Not a change to the file on screen, so no markers and no
    /// "updated"; what was tied to the old file's rows goes. A search stays and runs again.
    pub fn open(
        &mut self,
        path: PathBuf,
        loaded: Loaded,
        initial: Option<SavedPosition>,
        now: Instant,
    ) {
        // Relative links resolve from the file's own folder.
        self.link_base = std::path::absolute(&path).unwrap_or_else(|_| path.clone());
        self.replace_shown(Some(path), loaded);
        if let Some(pos) = initial {
            self.open_at(pos);
            self.notify(
                &format!("back at line {}, where you left off", pos.line),
                NOTE_MS,
                now,
            );
        }
        // The kept search counts from where the new file opened; a content search's file opens
        // at its first match.
        if let Some(query) = self.search.as_ref().map(|s| s.query.clone()) {
            self.set_matches(&query, true);
            self.reveal_grep_match();
        }
        if self.git.head_marks {
            self.load_base(now);
        }
    }

    /// Browse mode: show a notice with no file behind it (an empty folder, or nothing for `d` to
    /// show).
    pub fn open_notice(&mut self, loaded: Loaded) {
        self.replace_shown(None, loaded);
        if let Some(query) = self.search.as_ref().map(|s| s.query.clone()) {
            self.set_matches(&query, true);
        }
    }

    /// What `open` and `open_notice` share: the new text in, everything tied to the old one out.
    fn replace_shown(&mut self, path: Option<PathBuf>, loaded: Loaded) {
        // Where `show_with` read it from, by the same rule.
        self.git.shown_from = path
            .as_deref()
            .and_then(|p| self.committed_copy(p))
            .map(|c| c.rev);
        self.git.drop_landing_unless(path.as_deref());
        if self.command.opened != path {
            self.command.opened = None;
        }
        self.path = path;
        self.doc = loaded.doc;
        self.source = loaded.source;
        self.git.shown_notice = !loaded.text;
        self.git.base = None;
        self.clear_selection();
        self.changes = None;
        self.marks = None;
        self.change_current = None;
        self.no_marks = NoMarks::Unchanged;
        self.stop_flash();
        self.hoff.clear();
        self.click_source = None;
        self.last_click = None;
        self.number_typed.clear();
        // A note about the old file must not stand under the new one's name; one about the
        // folder stays.
        if !self.note.as_ref().is_some_and(|n| n.about_folder) {
            self.note = None;
        }
        if matches!(self.mode, Mode::Outline | Mode::Hints) {
            self.mode = Mode::Normal;
        }
        // Nothing of the old file may anchor the new one's position.
        self.lines.clear();
        self.top = 0;
        self.relayout(None);
    }

    /// Browsing a folder.
    pub fn browsing(&self) -> bool {
        self.explorer.is_some()
    }

    /// What git ignores landed (greyed in the explorer).
    pub fn take_ignored(
        &mut self,
        ticket: &Ticket,
        result: Result<Option<std::collections::HashSet<String>>, String>,
    ) -> Result<(), String> {
        let Some(explorer) = self.explorer.as_mut() else {
            return Ok(());
        };
        let taken = explorer.take_ignored(ticket, result);
        // Asked for again while this lookup ran (the folder changed): look once more.
        if explorer.take_ignored_again() {
            self.queue_ignored();
        }
        // The mode bar may have just appeared or gone.
        self.keep_cursor_in_view();
        taken.map(|_| ())
    }

    /// The browsed folder and what git ignores in it, when either changed since `seen` (a
    /// version): what the folder watcher follows.
    pub fn watch_scope_since(&self, seen: u64) -> Option<(u64, PathBuf, HashSet<String>)> {
        let explorer = self.explorer.as_ref()?;
        let version = explorer.watch_version();
        if version == seen {
            return None;
        }
        let root = explorer.root().to_path_buf();
        Some((version, root, explorer.ignored().clone()))
    }

    /// The first file to show when browsing begins (the README, else the first file).
    pub fn initial_file(&mut self) -> Option<PathBuf> {
        let height = self.explorer_height();
        let explorer = self.explorer.as_mut()?;
        let first = explorer.initial_file()?;
        explorer.select(&first, Some(height));
        Some(first)
    }

    /// Browse-mode keys; None when the key is not the explorer's (it then acts on the document).
    pub(super) fn browse_key(&mut self, name: &str, now: Instant) -> Option<Outcome> {
        self.explorer.as_ref()?;
        let focused = self.explorer_has_keys();
        let outcome = match name {
            "tab" => self.toggle_focus(now),
            "t" => self.toggle_explorer(now),
            "<" => self.resize_explorer(false, now),
            ">" => self.resize_explorer(true, now),
            "o" => self.open_finder(FinderKind::File, FileScope::Usual),
            "p" => self.open_projects(),
            "a" => self.set_view(View::All, now),
            "c" => self.set_view(View::Changed, now),
            "d" => self.set_view(View::Diff, now),
            "b" => self.open_commits(),
            "s" => self.open_grep(),
            "/" if focused => self.open_grep(),
            "l" if focused => self.open_finder(FinderKind::Folder, FileScope::Usual),
            "h" if focused => self.cd_up(now),
            // ← in the file moves the keys to the explorer, once no wide block is scrolled right
            // (it scrolls that back first). → on a file in the explorer moves them back.
            "left" if !focused && self.explorer_cols() > 0 && !self.scrolled_sideways() => {
                self.explorer_focused = true;
                self.clear_selection();
                Outcome::Paint
            }
            "r" if focused => {
                // `r` reads the folders again, and the file shown too.
                self.refresh_explorer();
                return Some(Outcome::Reload);
            }
            _ if focused => {
                let height = self.explorer_height();
                let action = self.explorer.as_mut()?.key(name, height)?;
                self.explorer_action(action, now)
            }
            _ => return None,
        };
        Some(outcome)
    }

    fn explorer_action(&mut self, action: ExplorerAction, now: Instant) -> Outcome {
        if action.focus_viewer {
            self.explorer_focused = false;
        }
        if let Some(dir) = action.step {
            return self.step_change(dir > 0, now);
        }
        match action.preview {
            Some(path) if Some(&path) != self.path.as_ref() => Outcome::Select(path),
            _ => Outcome::Paint,
        }
    }

    pub(super) fn explorer_click(&mut self, row: usize, col: usize) -> Outcome {
        if self.bar_rows() > 0 && row == self.explorer_height() {
            return self.bar_click(col, Instant::now());
        }
        // The status bar, or the info strip under the tree.
        if row >= self.explorer_height() || self.explorer.is_none() {
            return Outcome::Ignore;
        }
        self.explorer_focused = true;
        self.clear_selection();
        let (width, height) = (self.explorer_cols(), self.explorer_height());
        let Some(explorer) = self.explorer.as_mut() else {
            return Outcome::Ignore;
        };
        let action = explorer.click(row, col, width, height);
        self.explorer_action(action, Instant::now())
    }

    /// Tab: move the keys between the explorer and the document, showing the explorer if hidden.
    fn toggle_focus(&mut self, now: Instant) -> Outcome {
        if !self.explorer_shown {
            self.explorer_shown = true;
            self.explorer_focused = true;
            self.relayout(None);
            return Outcome::Paint;
        }
        if self.explorer_cols() == 0 {
            return self.say("the window is too narrow for the explorer", now);
        }
        self.explorer_focused = !self.explorer_focused;
        Outcome::Paint
    }

    /// `t`: hide or show the explorer; showing it gives it the keys.
    fn toggle_explorer(&mut self, now: Instant) -> Outcome {
        self.explorer_shown = !self.explorer_shown;
        self.explorer_focused = self.explorer_shown;
        self.clear_selection();
        // The document's pane changed width.
        self.relayout(None);
        if self.explorer_shown && self.explorer_cols() == 0 {
            return self.say("the window is too narrow for the explorer", now);
        }
        Outcome::Paint
    }

    /// `<` / `>`: narrow or widen the explorer by a step.
    fn resize_explorer(&mut self, wider: bool, now: Instant) -> Outcome {
        if let Arrangement::Stacked { .. } = self.arrangement() {
            return self.say(
                "the explorer is above the document: widen the window to resize it",
                now,
            );
        }
        let current = self.explorer_cols();
        if current == 0 {
            let why = if self.explorer_shown {
                "the window is too narrow for the explorer"
            } else {
                "press t to show the explorer"
            };
            return self.say(why, now);
        }
        let wanted = if wider {
            current + WIDTH_STEP
        } else {
            current.saturating_sub(WIDTH_STEP)
        };
        let next = self.clamp_explorer(wanted);
        if next == current {
            let edge = if wider {
                "as wide as it goes"
            } else {
                "as narrow as it goes"
            };
            return self.say(&format!("explorer {current} columns, {edge}"), now);
        }
        self.set_explorer_width(next, now)
    }

    fn set_explorer_width(&mut self, width: usize, now: Instant) -> Outcome {
        self.explorer_width = Some(width);
        self.clear_selection();
        self.relayout(None);
        self.say(&format!("explorer {width} columns"), now)
    }

    /// Whether a screen cell is on the explorer's border.
    pub(super) fn on_explorer_border(&self, row: usize, col: usize) -> bool {
        let Arrangement::Side { cols } = self.arrangement() else {
            return false;
        };
        col == cols && row < self.screen_rows()
    }

    /// The border is dragged to screen column `col`: it follows, as far as it goes.
    pub(super) fn drag_border(&mut self, col: usize, now: Instant) -> Outcome {
        // Hidden, stacked, or the window got too narrow, under the drag.
        let Arrangement::Side { cols: current } = self.arrangement() else {
            self.resizing = false;
            return Outcome::Ignore;
        };
        let next = self.clamp_explorer(col);
        if next == current {
            return Outcome::Ignore;
        }
        self.set_explorer_width(next, now)
    }

    /// Read the explorer's folders again (new and deleted files) and list every change again:
    /// after `r`, a shell or a command. The finder's file list goes stale (`refresh_tree`).
    pub fn refresh_explorer(&mut self) {
        self.refresh_tree(Some(Pathspec::All));
    }

    /// `refresh_explorer` for names that changed on disk: only the changes in the files `changes`
    /// covers are listed again (none: None). A file listing running keeps running; the open
    /// finder's files are listed again once it lands (`request_files`).
    pub fn refresh_tree(&mut self, changes: Option<Pathspec>) {
        let height = self.explorer_height();
        self.meta_cache.clear();
        if let Some(e) = self.explorer.as_mut() {
            e.refresh(height);
        }
        self.relist(changes);
    }

    /// After the folders were read again: if the explorer's cursor is on a file other than the
    /// one shown (the shown one was deleted, say), show it.
    pub fn sync_explorer(&mut self) -> Outcome {
        if self.explorer_cols() == 0 {
            return Outcome::Paint;
        }
        let row = self.explorer.as_mut().and_then(|e| e.current());
        match row {
            Some(row)
                if row.kind == crate::explorer::tree::RowKind::File
                    && Some(&row.path) != self.path.as_ref() =>
            {
                Outcome::Select(row.path)
            }
            _ => Outcome::Paint,
        }
    }

    /// Browse `root` instead, opened at its README (or first file).
    pub(super) fn reroot(&mut self, root: PathBuf) -> Outcome {
        // A picked commit may not be in another folder's repository: compare against HEAD there,
        // and a file shown as one had it is read from disk.
        let from_commit = self.reset_span();
        let height = self.explorer_height();
        let Some(explorer) = self.explorer.as_mut() else {
            return Outcome::Ignore;
        };
        if explorer.root() != root {
            self.previous_root = Some(explorer.root().to_path_buf());
        }
        explorer.set_root(root);
        self.command.opened = None;
        self.meta_cache.clear();
        let first = explorer.initial_file();
        if let Some(first) = &first {
            explorer.select(first, Some(height));
        }
        self.relist(Some(Pathspec::All));
        match first {
            Some(first) => {
                if Some(&first) == self.path.as_ref() && !from_commit {
                    Outcome::Paint
                } else {
                    Outcome::Select(first)
                }
            }
            None => Outcome::Paint,
        }
    }

    /// The explorer's root, for commands and their completion.
    pub(super) fn explorer_root(&self) -> Option<PathBuf> {
        self.explorer.as_ref().map(|e| e.root().to_path_buf())
    }

    /// `h`: browse the folder above.
    fn cd_up(&mut self, now: Instant) -> Outcome {
        let Some(root) = self.explorer_root() else {
            return Outcome::Ignore;
        };
        let Some(parent) = root.parent().map(Path::to_path_buf) else {
            return self.say("already at the top folder", now);
        };
        let outcome = self.reroot(parent.clone());
        self.say_browsing(&parent, now);
        outcome
    }

    pub(super) fn say_browsing(&mut self, folder: &Path, now: Instant) {
        let name = folder
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| folder.display().to_string());
        self.notify_folder(&format!("browsing {}/", one_line(&name)), NOTE_MS, now);
    }

    // ---- the info strip ----

    /// `m`: show or hide the info strip; with the explorer hidden, one `ls -la` line instead.
    pub(super) fn toggle_meta(&mut self, now: Instant) -> Outcome {
        if self.explorer_cols() == 0 {
            return self.meta_note(now);
        }
        self.meta_shown = !self.meta_shown;
        if self.meta_shown && self.strip_rows() == 0 {
            self.meta_shown = false;
            return self.say("the window is too short for the info strip", now);
        }
        self.keep_cursor_in_view();
        Outcome::Paint
    }

    /// A line as `ls -la` gives it, about the row under the explorer's cursor (with the keys),
    /// else the file shown.
    fn meta_note(&mut self, now: Instant) -> Outcome {
        let row = if self.explorer_has_keys() {
            self.explorer.as_mut().and_then(|e| e.current())
        } else {
            None
        };
        let path = match (row, &self.path) {
            (Some(row), _) => row.path,
            (None, Some(path)) => std::path::absolute(path).unwrap_or_else(|_| path.clone()),
            (None, None) => {
                return self.say(
                    if self.from_stdin {
                        "stdin is not a file"
                    } else {
                        "no file here"
                    },
                    now,
                );
            }
        };
        match read_meta(&path) {
            Ok(meta) => {
                let line = meta_line(&meta, SystemTime::now());
                self.notify(&line, 8000, now);
            }
            Err(e) => {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.notify(&format!("cannot read {}: {e}", one_line(&name)), 4000, now);
            }
        }
        Outcome::Paint
    }

    /// The info strip's rows, each `width` cells: a rule, then the details of the row under the cursor.
    fn meta_strip(&mut self, width: usize) -> Vec<Vec<Segment>> {
        let line = |text: &str, style: &Style| {
            let fitted = fit_text(&one_line(text), width.saturating_sub(1));
            let pad = " ".repeat(width.saturating_sub(1 + text_width(&fitted)));
            vec![seg(format!(" {fitted}{pad}"), style)]
        };
        let mut out = vec![vec![seg("─".repeat(width), &theme::EXPLORER_BORDER)]];
        let row = self.explorer.as_mut().and_then(|e| e.current());
        let texts: Vec<String> = match row {
            None => vec!["nothing here".into()],
            Some(row) => {
                let entry = self.meta_cache.entry(row.path.clone()).or_insert_with(|| {
                    read_meta(&row.path).map_err(|e| format!("cannot read: {e}"))
                });
                match entry {
                    Ok(meta) => meta_rows(meta, SystemTime::now()),
                    Err(e) => vec![e.clone()],
                }
            }
        };
        for (i, text) in texts.iter().enumerate() {
            out.push(line(
                text,
                if i == 0 {
                    &theme::EXPLORER_HEADER
                } else {
                    &Style::PLAIN
                },
            ));
        }
        while out.len() < META_ROWS + 1 {
            out.push(vec![seg(" ".repeat(width), &Style::PLAIN)]);
        }
        out
    }

    /// Put the explorer, its info strip and its border in front of each body row, or above the
    /// body with a rule under them when stacked.
    pub(super) fn prefix_explorer(&mut self, body: &mut Vec<Vec<Segment>>, height: usize) {
        let side = self.explorer_cols();
        if side == 0 {
            return;
        }
        let focused = self.explorer_has_keys();
        let tree_height = self.explorer_height();
        let shown = self.path.clone();
        let count = self.change_count();
        let Some(explorer) = self.explorer.as_mut() else {
            return;
        };
        let mut rows = explorer.render(side, tree_height, focused, shown.as_deref(), count);
        // Darker than the document, when the terminal said what its background is.
        let tint = theme::sidebar_background(self.background.as_deref())
            .ok()
            .flatten();
        let bar_row = (self.bar_rows() > 0).then_some(tree_height);
        if bar_row.is_some() {
            rows.push(modes::bar(
                self.view(),
                side,
                self.bar_shows_keys(),
                tint.as_ref(),
            ));
        }
        if self.strip_rows() > 0 {
            rows.append(&mut self.meta_strip(side));
        }
        let border_style = if focused {
            theme::EXPLORER_BORDER
        } else {
            theme::EXPLORER_BORDER_VIEWER
        };
        let explorer_rows = self.explorer_rows();
        let mut tinted: Vec<Vec<Segment>> = Vec::with_capacity(explorer_rows);
        for r in 0..explorer_rows {
            let mut row: Vec<Segment> = rows
                .get(r)
                .cloned()
                .unwrap_or_else(|| vec![seg(" ".repeat(side), &Style::PLAIN)]);
            // The bar tinted itself: the view that is on keeps the document's background.
            if let Some(tint) = &tint
                && Some(r) != bar_row
            {
                row = row
                    .into_iter()
                    .map(|s| seg(s.text, &s.style.merge(tint)))
                    .collect();
            }
            tinted.push(row);
        }
        while body.len() < height {
            body.push(Vec::new());
        }
        if let Arrangement::Stacked { .. } = self.arrangement() {
            tinted.push(vec![seg("─".repeat(side), &border_style)]);
            body.splice(0..0, tinted);
            return;
        }
        for (doc_row, mut row) in body.iter_mut().take(height).zip(tinted) {
            row.push(seg("│", &border_style));
            row.append(doc_row);
            *doc_row = row;
        }
    }

    // ---- finding a file or a folder ----

    /// The file or folder box, searching `scope` first (Tab switches).
    pub(super) fn open_finder(&mut self, kind: FinderKind, scope: FileScope) -> Outcome {
        let mut finder = Finder::new(kind);
        finder.scope = Some(scope);
        self.finder = Some(finder);
        self.set_mode(Mode::Finder);
        self.fill_finder()
    }

    /// `p`: the project box. The projects walked last are shown at once, and walked again in the
    /// background.
    fn open_projects(&mut self) -> Outcome {
        let mut finder = Finder::new(FinderKind::Project);
        if let Some(search) = self
            .projects
            .list()
            .and_then(|l| l.search(FinderKind::Project))
        {
            finder.set_list(Arc::clone(search));
        }
        self.finder = Some(finder);
        self.set_mode(Mode::Finder);
        self.projects.want();
        Outcome::ListProjects
    }

    /// For the run loop: a ticket for walking the project roots, when the box asked and no walk
    /// runs.
    pub fn request_projects(&mut self) -> Option<Ticket> {
        self.projects.request()
    }

    /// The projects a walk has found so far, for the project box while it has no list (or shows an
    /// earlier part of this one): never in place of a whole list from before.
    pub fn take_projects_so_far(&mut self, ticket: &Ticket, listed: Listed) {
        if !self.projects.is_listing(ticket) {
            return;
        }
        let Some(finder) = self.project_finder() else {
            return;
        };
        if finder.search.is_some() && !finder.growing {
            return;
        }
        let Some(search) = listed.search(FinderKind::Project) else {
            return;
        };
        finder.grow_list(Arc::clone(search), true);
    }

    /// A walk of the project roots ended: kept for the session, and shown in the open box.
    pub fn take_projects(&mut self, ticket: &Ticket, result: Result<Listed, String>) {
        let taken = self.projects.take(ticket, result);
        let held = self
            .projects
            .list()
            .and_then(|l| l.search(FinderKind::Project))
            .cloned();
        let Some(finder) = self.project_finder() else {
            return;
        };
        match (taken, held) {
            (Ok(true), Some(search)) => {
                if finder.growing {
                    finder.grow_list(search, false);
                } else {
                    finder.set_list(search);
                }
            }
            (Ok(_), _) => {}
            (Err(e), _) => {
                finder.error = Some(e);
                finder.growing = false;
            }
        }
    }

    /// The open box, when it is the project box.
    fn project_finder(&mut self) -> Option<&mut Finder> {
        self.finder
            .as_mut()
            .filter(|f| f.kind == FinderKind::Project)
    }

    /// Tab in the finder: search the other scope (the usual files or all), keeping the query.
    fn switch_finder_scope(&mut self) -> Outcome {
        let Some(finder) = self.finder.as_mut() else {
            return Outcome::Ignore;
        };
        if !finder.switch_scope() {
            return Outcome::Ignore;
        }
        self.fill_finder()
    }

    /// Hand the finder its scope's list when it is listed; ask the run loop to list it when it is
    /// not, or is stale (the stale list is shown meanwhile).
    fn fill_finder(&mut self) -> Outcome {
        let Some(finder) = self.finder.as_mut() else {
            return Outcome::Paint;
        };
        let Some(scope) = finder.scope else {
            return Outcome::Paint;
        };
        let Some(explorer) = self.explorer.as_ref() else {
            return Outcome::Paint;
        };
        let Some(listed) = explorer.files(scope) else {
            return Outcome::ListFiles;
        };
        let Some(search) = listed.search(finder.kind) else {
            return Outcome::ListFiles;
        };
        if finder.growing {
            finder.grow_list(Arc::clone(search), false);
        } else {
            finder.set_list(Arc::clone(search));
        }
        if explorer.files_stale(scope) {
            return Outcome::ListFiles;
        }
        Outcome::Paint
    }

    /// For the run loop: a ticket for listing the browsed folder's files in the open finder's
    /// scope, if one is needed (none is, while one runs, or after one failed: reopening the box
    /// tries again).
    pub fn request_files(&mut self) -> Option<(Ticket, PathBuf, FileScope, FinderKind)> {
        let finder = self.finder.as_ref().filter(|f| f.error.is_none())?;
        let (scope, kind) = (finder.scope?, finder.kind);
        let explorer = self.explorer.as_mut()?;
        let root = explorer.root().to_path_buf();
        Some((explorer.request_files(scope)?, root, scope, kind))
    }

    /// For the run loop: a ticket for listing a git work tree's usual files before the find box
    /// asks, so it opens filled. Once per folder: a stale list is listed again when the box opens
    /// (shown meanwhile), so files written steadily do not keep git running. Git alone lists them:
    /// a walk (outside git, or a folder git ignores) costs seconds for a box perhaps never opened.
    pub fn request_prefetch(&mut self) -> Option<(Ticket, PathBuf)> {
        let explorer = self.explorer.as_mut()?;
        let ticket = explorer.request_prefetch()?;
        Some((ticket, explorer.root().to_path_buf()))
    }

    /// The prefetch landed. None: git listed nothing (the folder is one it ignores), so nothing is
    /// kept and the box lists the folder when it opens. A failure is shown as a note: the box
    /// lists again when it opens, and shows the error there if it fails again.
    pub fn take_prefetch(
        &mut self,
        ticket: &Ticket,
        result: Result<Option<Listed>, String>,
        now: Instant,
    ) {
        match result {
            Ok(Some(listed)) => self.take_files(FileScope::Usual, ticket, Ok(listed)),
            Ok(None) => {
                self.release_prefetch(ticket);
            }
            Err(e) => {
                if self.release_prefetch(ticket) {
                    self.notify(&format!("cannot list the files: {e}"), ERROR_NOTE_MS, now);
                }
            }
        }
    }

    /// False when the prefetch was superseded (another folder browsed).
    fn release_prefetch(&mut self, ticket: &Ticket) -> bool {
        let Some(explorer) = self.explorer.as_mut() else {
            return false;
        };
        explorer.release_files(FileScope::Usual, ticket)
    }

    /// For the run loop: the listing held, when the open box needs it prepared for its kind (`o`
    /// after `l`, say), and a ticket for doing so.
    pub fn request_search(&mut self) -> Option<(Ticket, FileScope, FinderKind, Listed)> {
        let finder = self.finder.as_ref().filter(|f| f.error.is_none())?;
        let (scope, kind) = (finder.scope?, finder.kind);
        let (ticket, held) = self.explorer.as_mut()?.request_search(scope, kind)?;
        Some((ticket, scope, kind, held))
    }

    /// The files a walk has listed so far, for the open box while it waits: shown when it has no
    /// list yet or shows an earlier part of this one, never in place of a whole (stale) list. Not
    /// kept: a walk stopped half way leaves nothing that looks complete.
    pub fn take_files_so_far(&mut self, scope: FileScope, ticket: &Ticket, listed: Listed) {
        let Some(explorer) = self.explorer.as_ref() else {
            return;
        };
        if !explorer.is_listing(scope, ticket) {
            return;
        }
        let Some(finder) = self.finder.as_mut().filter(|f| f.scope == Some(scope)) else {
            return;
        };
        if finder.error.is_some() || (finder.search.is_some() && !finder.growing) {
            return;
        }
        let Some(search) = listed.search(finder.kind) else {
            return;
        };
        finder.grow_list(Arc::clone(search), true);
    }

    /// The listing landed; the open finder gets it when it searches that scope. If the folders were
    /// read again meanwhile, the next `request_files` lists them again.
    pub fn take_files(
        &mut self,
        scope: FileScope,
        ticket: &Ticket,
        result: Result<Listed, String>,
    ) {
        let Some(explorer) = self.explorer.as_mut() else {
            return;
        };
        let fetched = explorer.take_files(scope, ticket, result);
        // The commit box (no scope) lists commits, never files.
        let Some(finder) = self.finder.as_mut().filter(|f| f.scope == Some(scope)) else {
            return;
        };
        match fetched {
            Ok(Fetched::Shown) => {
                self.fill_finder();
            }
            Ok(_) => {}
            Err(e) => {
                finder.error = Some(e);
                finder.growing = false;
            }
        }
    }

    /// For the run loop: what to load for the preview, when the box shows one and its selection
    /// is not the one asked for last. With no preview pane, nothing is kept.
    pub fn request_preview(&mut self) -> Option<Request> {
        let shown = self
            .finder_box()
            .is_some_and(|g| !matches!(g.split, Split::ListOnly));
        let Some(target) = self.preview_target().filter(|_| shown) else {
            self.finder_preview.clear();
            if let Some(highlights) = &self.highlights {
                highlights.forget(Asker::Preview);
            }
            return None;
        };
        self.finder_preview.want(target)
    }

    /// Whether a preview is asked for: false once the box closes or shows no preview pane.
    pub fn preview_wanted(&self) -> bool {
        self.finder_preview.asked()
    }

    /// The open box's selection as the preview loads it: a project's path is absolute, a file's
    /// and a folder's relative to the browsed folder; in the commit box, what Enter would compare
    /// (the selected row, or the run from the mark to it).
    fn preview_target(&self) -> Option<Target> {
        let finder = self.finder.as_ref()?;
        let root = self.explorer_root()?;
        if finder.kind == FinderKind::Commit {
            let (newer, older) = finder.picked_rows()?;
            let span = span_of(newer, older);
            return Some(Target::Changes { root, span });
        }
        let rel = finder.selected()?;
        let target = match finder.kind {
            FinderKind::Project => Target::Folder(PathBuf::from(rel)),
            FinderKind::Folder => Target::Folder(root.join(rel)),
            FinderKind::File | FinderKind::Commit => Target::File(root.join(rel)),
        };
        Some(target)
    }

    /// The preview thread loaded a file, a folder or a list of changes: kept if it answers the
    /// newest request.
    pub fn take_preview(&mut self, request: Request, content: Content) -> bool {
        self.finder_preview.take(request, content)
    }

    /// The browsed folder changed on disk: the preview is loaded again when the folders were read
    /// again (a file or folder may be gone), a file's contents changed, or the work tree's changes
    /// may differ. Changes between two commits never do.
    pub fn preview_stale(&mut self, stale: &Stale) {
        let Some(root) = self.explorer_root() else {
            return;
        };
        let changed = |target: &Target| match target {
            Target::File(path) => {
                let rel = path.strip_prefix(&root).ok().and_then(Path::to_str);
                let covered = stale
                    .changes
                    .as_ref()
                    .zip(rel)
                    .is_some_and(|(changes, rel)| changes.covers(rel));
                stale.tree || covered
            }
            Target::Folder(_) => stale.tree,
            Target::Changes { span, .. } => {
                span.tip.is_none() && (stale.tree || stale.changes.is_some())
            }
        };
        self.finder_preview.forget(changed);
    }

    /// The open box over the body, with a preview pane when the screen has room for one.
    fn finder_box(&self) -> Option<Geometry> {
        finder_geometry(self.cols, self.screen_rows())
    }

    /// Whether the open box has a preview pane (when the screen has room for one).
    pub(super) fn shows_preview(&self) -> bool {
        self.mode == Mode::Finder
            && self
                .finder_box()
                .is_some_and(|g| g.preview_size().is_some())
    }

    /// Shift-↑ / ↓, or the wheel over the pane: scroll the preview, its heading kept.
    pub(super) fn scroll_preview(&mut self, delta: isize) -> Outcome {
        let Some((_, height)) = self.finder_box().and_then(|g| g.preview_size()) else {
            return Outcome::Ignore;
        };
        let room = height.saturating_sub(1);
        let max = self.finder_preview.len().saturating_sub(room);
        self.finder_preview.scroll(delta, max);
        Outcome::Paint
    }

    /// The wheel over the find box (1-based `x`, `y`): over the list it scrolls the list, the
    /// selection kept on screen (the preview follows it); over the preview's pane it scrolls the
    /// preview.
    pub(super) fn finder_wheel(&mut self, dir: WheelDir, x: usize, y: usize) -> Outcome {
        let delta = match dir {
            WheelDir::Down => WHEEL_ROWS,
            WheelDir::Up => -WHEEL_ROWS,
            WheelDir::Left | WheelDir::Right => return Outcome::Ignore,
        };
        let Some(geometry) = self.finder_box() else {
            return Outcome::Ignore;
        };
        let (col, row) = (x.saturating_sub(1), y.saturating_sub(1));
        if geometry.in_preview(col, row) {
            return self.scroll_preview(delta);
        }
        if geometry.list_row(col, row).is_none() {
            return Outcome::Ignore;
        }
        let visible = self.finder_visible();
        let Some(finder) = self.finder.as_mut() else {
            return Outcome::Ignore;
        };
        finder.scroll_by(delta, visible);
        Outcome::Paint
    }

    /// A click in the find box (0-based `col`, `row`): on a match, select it; on the selected
    /// match again within `MULTI_CLICK`, open it as Enter does. Anywhere else, nothing.
    pub(super) fn finder_click(&mut self, col: usize, row: usize, now: Instant) -> Outcome {
        let visible = self.finder_visible();
        let Some(pane_row) = self.finder_box().and_then(|g| g.list_row(col, row)) else {
            return Outcome::Ignore;
        };
        // The prompt row is the pane's first, the footer its last after the matches.
        if pane_row == 0 || pane_row > visible {
            return Outcome::Ignore;
        }
        let Some(finder) = self.finder.as_mut() else {
            return Outcome::Ignore;
        };
        // An error takes the first match's row, and there is no list to pick from.
        if finder.error.is_some() {
            return Outcome::Ignore;
        }
        let at = finder.scroll + pane_row - 1;
        if at >= finder.matches.len() {
            return Outcome::Ignore;
        }
        let again = self
            .finder_click
            .is_some_and(|(when, was)| was == at && now.duration_since(when) < MULTI_CLICK);
        if again && finder.sel == at {
            self.finder_click = None;
            return self.pick_found();
        }
        finder.sel = at;
        self.finder_click = Some((now, at));
        Outcome::Paint
    }

    /// The matches shown at once: the list's pane less its prompt and footer rows.
    fn finder_visible(&self) -> usize {
        let rows = self.finder_box().map_or(0, |g| g.list_size().1);
        rows.saturating_sub(2).max(1)
    }

    /// The finder's modal over the body: the list, and the preview in its pane.
    pub(super) fn draw_finder(&mut self, body: &mut Vec<Vec<Segment>>) {
        let Some(geometry) = self.finder_box() else {
            return;
        };
        let rows = self.finder_rows(geometry.list_size().0);
        let preview = match geometry.preview_size() {
            Some((width, height)) => self.preview_rows(width, height),
            None => Vec::new(),
        };
        place_box(
            body,
            draw_panes(&geometry, &rows, &preview),
            geometry.left,
            geometry.top,
            geometry.width,
        );
    }

    /// The preview pane's rows: a heading (dim), the path or what is compared, then the file's
    /// top laid out at the pane's width, a folder drawn as the explorer draws it, or the files a
    /// pick in the commit box would compare. Empty until the first load lands.
    fn preview_rows(&mut self, width: usize, height: usize) -> Vec<Vec<Segment>> {
        self.lay_out_preview(width);
        let Some(target) = self.finder_preview.shown() else {
            return Vec::new();
        };
        let name = one_line(&self.preview_heading(target));
        let room = width.saturating_sub(2 * PREVIEW_MARGIN).max(1);
        let heading = format!("{}{}", " ".repeat(PREVIEW_MARGIN), fit_tail(&name, room));
        let mut rows = vec![vec![seg(heading, &theme::FINDER_PATH)]];
        let room = height.saturating_sub(1);
        let len = self.finder_preview.len();
        // A narrower pane has fewer rows than were scrolled through: the last ones shown.
        let top = self.finder_preview.top().min(len.saturating_sub(room));
        let end = (top + room).min(len);
        if let Some(tree) = self.finder_preview.tree() {
            let icons = self.explorer.as_ref().is_some_and(Explorer::icons);
            rows.extend(
                tree[top..end]
                    .iter()
                    .map(|r| row_cells(r, "", &row_style(r), icons, false, width)),
            );
            return rows;
        }
        if let Some(list) = self.finder_preview.changes() {
            rows.extend((top..end).map(|i| change_row(list, i, width)));
            return rows;
        }
        let lines = self.finder_preview.rows();
        rows.extend(lines[top..end].iter().map(|line| line.segs.clone()));
        rows
    }

    /// The preview's heading: a project's path from home, a file's or folder's from the browsed
    /// folder, or what a pick in the commit box compares.
    fn preview_heading(&self, target: &Target) -> String {
        let path = match target {
            Target::Changes { span, .. } => {
                return match &span.label {
                    Some(label) => format!("changes in {label}"),
                    None => "changes against HEAD".to_string(),
                };
            }
            Target::File(path) | Target::Folder(path) => path,
        };
        let projects = self
            .finder
            .as_ref()
            .is_some_and(|f| f.kind == FinderKind::Project);
        match self.explorer_root() {
            _ if projects => from_home(&path.to_string_lossy(), self.home.as_deref()),
            Some(root) => path
                .strip_prefix(&root)
                .unwrap_or(path)
                .to_string_lossy()
                .into_owned(),
            None => path.to_string_lossy().into_owned(),
        }
    }

    /// Highlighting progressed: the preview, when its pane shows, is laid out again now rather
    /// than when next drawn.
    pub(super) fn refresh_preview(&mut self) {
        self.finder_preview.relayout();
        if self.mode != Mode::Finder {
            return;
        }
        let Some((width, _)) = self.finder_box().and_then(|g| g.preview_size()) else {
            return;
        };
        self.lay_out_preview(width);
    }

    /// Whether the find box's preview asked for the block `key` in its last layout.
    pub(super) fn preview_wants(&self, key: BlockKey) -> bool {
        self.highlights
            .as_ref()
            .is_some_and(|h| h.wants(Asker::Preview, key))
    }

    /// Lay the shown file out at `width`, unless its rows are already at that width: as the
    /// document is, but diagrams as text listings. The blocks not yet highlighted are asked for
    /// as the preview's, alongside the document's.
    fn lay_out_preview(&mut self, width: usize) {
        let highlights = self.highlights.as_ref();
        let Some(doc) = self.finder_preview.to_lay_out(width) else {
            return;
        };
        let lookup = |code: &str, lang: &str| highlights.and_then(|h| h.lookup(code, lang));
        let options = LayoutOptions {
            width,
            margin: PREVIEW_MARGIN,
            wrap: self.wrap,
            highlight: Some(&lookup),
            diagram: None,
            diagram_text: DiagramText::Listing,
        };
        let lines = layout(doc, &options);
        let requested = highlights.map(|h| h.request_missing(Asker::Preview));
        self.finder_preview.keep_rows(width, lines);
        if let Some(Err(e)) = requested {
            self.notify(
                &format!("highlighting stopped: {e}"),
                ERROR_NOTE_MS,
                Instant::now(),
            );
        }
    }

    /// Typing narrows the list; arrows (and Ctrl-N / Ctrl-P) move; Enter opens; Esc closes.
    pub(super) fn finder_key(&mut self, name: &str, ctrl: bool, alt: bool) -> Outcome {
        let page = self.finder_visible().saturating_sub(1).max(1) as isize;
        let Some(finder) = self.finder.as_mut() else {
            self.mode = Mode::Normal;
            return Outcome::Paint;
        };
        if ctrl {
            match name {
                "u" => finder.set_query(""),
                "n" => finder.move_by(1),
                "p" => finder.move_by(-1),
                _ => return Outcome::Ignore,
            }
            return Outcome::Paint;
        }
        match name {
            "escape" => {
                self.finder = None;
                self.mode = Mode::Normal;
                self.stop_listing_commits();
            }
            "enter" => return self.pick_found(),
            "tab" => return self.switch_finder_scope(),
            // Commit subjects are searched without spaces: Space marks an end of a run.
            " " if finder.kind == FinderKind::Commit => finder.toggle_mark(),
            "down" => finder.move_by(1),
            "up" => finder.move_by(-1),
            "pgdn" => finder.move_by(page),
            "pgup" => finder.move_by(-page),
            "backspace" => {
                let mut q = finder.query.clone();
                q.pop();
                finder.set_query(&q);
            }
            _ if alt || name.chars().count() != 1 => return Outcome::Ignore,
            _ => {
                let q = format!("{}{name}", finder.query);
                finder.set_query(&q);
            }
        }
        Outcome::Paint
    }

    /// Enter: show the selected file and give the keys to the viewer; or, in the cd box, browse
    /// the selected folder.
    fn pick_found(&mut self) -> Outcome {
        let Some(finder) = self.finder.take() else {
            return Outcome::Ignore;
        };
        self.mode = Mode::Normal;
        let now = Instant::now();
        if finder.kind == FinderKind::Commit {
            self.stop_listing_commits();
            return self.pick_commit(&finder, now);
        }
        // A project is browsed as `l` browses a folder: its README shown, as when browsing begins.
        if finder.kind == FinderKind::Project {
            let Some(path) = finder.selected().map(PathBuf::from) else {
                return Outcome::Paint;
            };
            let outcome = self.reroot(path.clone());
            self.say_browsing(&path, now);
            return outcome;
        }
        let (Some(rel), Some(root)) = (finder.selected().map(str::to_string), self.explorer_root())
        else {
            return Outcome::Paint;
        };
        let path = root.join(&rel);
        if finder.kind == FinderKind::Folder {
            let outcome = self.reroot(path.clone());
            self.say_browsing(&path, now);
            return outcome;
        }
        self.command.opened = Some(path.clone());
        // A file with no changes, picked while only changed files are listed: list every file.
        let unchanged = self
            .explorer
            .as_ref()
            .is_some_and(|e| e.showing_changes() && e.change_of(&path).is_none());
        if unchanged {
            self.show_every_file(now);
        }
        // Likewise a file without the content search's text: the search ends.
        let unmatched = self
            .explorer
            .as_ref()
            .is_some_and(|e| e.grep_query().is_some() && e.count_of(&path).is_none());
        if unmatched {
            self.end_grep(now);
        }
        let height = self.explorer_height();
        let found = self
            .explorer
            .as_mut()
            .is_some_and(|e| e.select(&path, Some(height)));
        if !found {
            // A file made after its folder was read is not in the tree yet: read the folders
            // again (which lists again what was listed), then look once more.
            self.refresh_explorer();
            if let Some(explorer) = self.explorer.as_mut() {
                explorer.select(&path, Some(height));
            }
        }
        self.explorer_action(
            ExplorerAction {
                preview: Some(path),
                focus_viewer: true,
                step: None,
            },
            now,
        )
    }

    /// The finder's list, `inner` cells wide: the prompt and count, the matches, a footer.
    fn finder_rows(&mut self, inner: usize) -> Vec<Vec<Segment>> {
        let visible = self.finder_visible();
        let home = self.home.clone();
        let Some(finder) = self.finder.as_mut() else {
            return Vec::new();
        };
        finder.keep_visible(visible);
        let finder = &*finder;
        let line = |text: &str, style: &Style| {
            let fitted = fit_text(text, inner);
            vec![seg(
                format!(
                    "{fitted}{}",
                    " ".repeat(inner.saturating_sub(text_width(&fitted)))
                ),
                style,
            )]
        };
        let folders = finder.kind == FinderKind::Folder;
        let projects = finder.kind == FinderKind::Project;
        let noun = match finder.kind {
            FinderKind::File => "files",
            FinderKind::Folder => "folders",
            FinderKind::Commit => "commits",
            FinderKind::Project => "projects",
        };
        let count = match (&finder.error, finder.list()) {
            (Some(_), _) => "failed".to_string(),
            (None, Some(list)) => {
                let limit = if list.partial { ", capped" } else { "" };
                let (found, listed) = finder.counts();
                let more = if finder.growing { ", listing…" } else { "" };
                format!("{found}/{listed} {noun}{limit}{more}")
            }
            (None, None) => format!("listing {noun}…"),
        };
        let all = finder.scope == Some(FileScope::All);
        let label = match (finder.kind, all) {
            (FinderKind::Commit, _) => " diff: ",
            (FinderKind::Project, _) => " project: ",
            (FinderKind::Folder, false) => " cd: ",
            (FinderKind::Folder, true) => " cd (+ignored): ",
            (FinderKind::File, false) => " find: ",
            (FinderKind::File, true) => " find (+ignored): ",
        };
        let room = inner
            .saturating_sub(text_width(label) + 1 + 1 + text_width(&count) + 2)
            .max(1);
        let prompt = format!("{label}{}", fit_tail(&one_line(&finder.query), room));
        let gap = inner
            .saturating_sub(text_width(&prompt) + 1 + text_width(&count) + 1)
            .max(1);
        let mut rows = vec![vec![
            seg(prompt, &theme::HELP_BOX),
            seg(" ", &Style::PLAIN),
            seg(format!("{}{count} ", " ".repeat(gap)), &theme::HELP_BOX),
        ]];
        let icons = self.explorer.as_ref().is_some_and(|e| e.icons());
        let (scroll, sel) = (finder.scroll, finder.sel);
        for k in 0..visible {
            if k == 0
                && finder.matches.is_empty()
                && let Some(e) = &finder.error
            {
                rows.push(line(&format!(" {}", one_line(e)), &theme::HELP_BOX));
                continue;
            }
            match (finder.list(), finder.matches.get(scroll + k)) {
                (Some(list), Some(&m)) => {
                    let selected = scroll + k == sel;
                    let segs = match finder.row(m) {
                        Some(row) => commit_row(row, range_marker(finder, m), selected),
                        None if projects => {
                            let shown = from_home(&list.paths[m], home.as_deref());
                            found_row(&shown, true, icons, selected)
                        }
                        None => found_row(&list.paths[m], folders, icons, selected),
                    };
                    rows.push(fit_row(segs, inner));
                }
                _ => rows.push(line("", &theme::HELP_BOX)),
            }
        }
        let footer = match (finder.kind, all) {
            (FinderKind::Commit, _) => " ↑/↓ move  Space mark one end  Enter diff  Esc close",
            (FinderKind::Project, _) => " ↑/↓ move  Enter browse it  Esc close",
            (FinderKind::Folder, false) => {
                " ↑/↓ move  Enter browse it  Tab also ignored  Esc close"
            }
            (FinderKind::Folder, true) => {
                " ↑/↓ move  Enter browse it  Tab usual folders  Esc close"
            }
            (FinderKind::File, false) => " ↑/↓ move  Enter open  Tab also ignored  Esc close",
            (FinderKind::File, true) => " ↑/↓ move  Enter open  Tab usual files  Esc close",
        };
        // With matches listed the error takes the footer, never a match's row.
        match &finder.error {
            Some(e) if !finder.matches.is_empty() => {
                rows.push(line(&format!(" {}", one_line(e)), &theme::HELP_BOX));
            }
            _ => rows.push(line(footer, &theme::HELP_BOX)),
        }
        rows
    }
}

/// An absolute path as the project box and the `!` prompt show it: the home folder as `~`.
pub(super) fn from_home(path: &str, home: Option<&Path>) -> String {
    let Some(home) = home.and_then(Path::to_str) else {
        return path.to_string();
    };
    match path.strip_prefix(home) {
        Some("") => "~".to_string(),
        Some(rest) if rest.starts_with('/') => format!("~{rest}"),
        _ => path.to_string(),
    }
}

/// One match in the finder: its icon (in its colour), the folder it is in (dim) and its name
/// (plain; in blue for a folder, as the tree draws it). The selected row is inverted whole, its
/// icon included: a colour inverted would paint the cell, not the glyph.
fn found_row(path: &str, folder: bool, icons: bool, selected: bool) -> Vec<Segment> {
    let (parent, name) = match path.rfind('/') {
        Some(at) => (&path[..at + 1], &path[at + 1..]),
        None => ("", path),
    };
    let name_style = if folder {
        theme::EXPLORER_DIR
    } else {
        theme::FINDER_NAME
    };
    let mut segs = vec![seg(" ", &Style::PLAIN)];
    if icons {
        let icon = if folder {
            folder_icon_for(name, false)
        } else {
            file_icon(name)
        };
        let style = match icon.color {
            Some(color) => Style {
                fg: Some(color),
                ..Style::PLAIN
            },
            None => Style::PLAIN,
        };
        segs.push(seg(format!("{} ", icon.glyph), &style));
    }
    segs.push(seg(one_line(parent), &theme::FINDER_PATH));
    segs.push(seg(one_line(name), &name_style));
    if !selected {
        return segs;
    }
    segs.into_iter()
        .map(|s| seg(s.text, &theme::OUTLINE_SELECTED))
        .collect()
}

/// What the commit box draws before row `i`: with one end of a run marked, `●` on both ends (the
/// marked row and the selected one, each included in the run) and `│` on the rows between them.
fn range_marker(finder: &Finder, i: usize) -> &'static str {
    if finder.mark().is_none() {
        return " ";
    }
    match finder.picked_range() {
        Some((newer, older)) if i == newer || i == older => "●",
        Some((newer, older)) if (newer..=older).contains(&i) => "│",
        _ => " ",
    }
}

/// One row of the commit box: its marker, then a commit's short hash dim, when and its subject
/// (sanitised: a subject may hold anything), or the work tree's. The selected row is inverted
/// whole.
fn commit_row(row: &CommitRow, marker: &str, selected: bool) -> Vec<Segment> {
    let (first, rest) = match row {
        CommitRow::WorkTree => ("work tree".to_string(), "uncommitted changes".to_string()),
        CommitRow::Commit(commit) => (
            commit.short().to_string(),
            one_line(&format!("{} {}", commit.when, commit.subject)),
        ),
    };
    let segs = vec![
        seg(format!(" {marker} "), &Style::PLAIN),
        seg(format!("{first} "), &theme::FINDER_PATH),
        seg(rest, &theme::FINDER_NAME),
    ];
    if !selected {
        return segs;
    }
    segs.into_iter()
        .map(|s| seg(s.text, &theme::OUTLINE_SELECTED))
        .collect()
}

/// Row `i` of the commit box's preview, `width` cells: a changed file's letter in its colour, its
/// path (cut at the front to keep the name) and the lines it adds and removes; past the files, a
/// note that the list was cut short.
fn change_row(list: &ChangeList, i: usize, width: usize) -> Vec<Segment> {
    let margin = " ".repeat(PREVIEW_MARGIN);
    let Some(file) = list.files.get(i) else {
        let note = format!("{margin}more changes not listed");
        return fit_row(vec![seg(note, &theme::EXPLORER_NOTE)], width);
    };
    let letter = seg(
        format!("{margin}{} ", file.kind.letter()),
        &theme::explorer_status(file.kind),
    );
    let counts = file.lines.map(line_count_segments).unwrap_or_default();
    let room = width
        .saturating_sub(text_width(&letter.text))
        .saturating_sub(segments_width(&counts))
        .saturating_sub(PREVIEW_MARGIN);
    let path = seg(fit_tail(&one_line(&file.path), room), &theme::FINDER_NAME);
    let mut segs = vec![letter, path];
    segs.extend(counts);
    fit_row(segs, width)
}

/// A row cut with '…' or padded to exactly `width` cells, the padding in the last segment's style
/// so a selected row's bar spans the box.
fn fit_row(segs: Vec<Segment>, width: usize) -> Vec<Segment> {
    let pad = segs.last().map(|s| s.style.clone()).unwrap_or(Style::PLAIN);
    if segments_width(&segs) <= width {
        return pad_right(segs, width, &pad);
    }
    let mut cut = truncate_segments(&segs, width.saturating_sub(1));
    cut.push(seg("…", &pad));
    pad_right(cut, width, &pad)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::explorer::test_repo::test_commit;

    fn text(segs: &[Segment]) -> String {
        segs.iter().map(|s| s.text.as_str()).collect()
    }

    #[test]
    fn a_match_shows_its_icon_only_with_icons_on() {
        let with = found_row("src/main.rs", false, true, false);
        assert_eq!(
            text(&with),
            format!(" {} src/main.rs", file_icon("main.rs").glyph)
        );
        assert_eq!(with.last().map(|s| &s.style), Some(&theme::FINDER_NAME));
        assert_eq!(
            text(&found_row("src/main.rs", false, false, false)),
            " src/main.rs"
        );
    }

    #[test]
    fn the_count_reads_found_over_listed_and_says_when_capped() {
        use crate::document::parse_markdown;
        use crate::explorer::files::{FileList, ListedFrom};
        let count = |partial: bool| {
            let mut v = Viewer::new(
                parse_markdown(""),
                String::new(),
                "doc.md",
                PathBuf::from("/tmp/doc.md"),
                80,
                24,
                None,
            );
            let files = FileList {
                folders: Vec::new(),
                paths: vec!["a.md".to_string(), "b.md".to_string()],
                from: ListedFrom::Walk,
                partial,
            };
            let listed = Listed::new(files, FinderKind::File);
            let mut finder = Finder::new(FinderKind::File);
            finder.set_list(Arc::clone(listed.search(FinderKind::File).expect("ready")));
            v.finder = Some(finder);
            text(&v.finder_rows(60)[0]).trim_end().to_string()
        };
        assert!(count(false).ends_with(" 2/2 files"), "{}", count(false));
        assert!(
            count(true).ends_with(" 2/2 files, capped"),
            "{}",
            count(true)
        );
    }

    #[test]
    fn a_run_of_commits_has_a_dot_at_both_ends() {
        let mut finder = Finder::new(FinderKind::Commit);
        finder.set_commits(vec![
            test_commit('a', "alpha"),
            test_commit('b', "bravo"),
            test_commit('c', "charlie"),
        ]);
        let markers =
            |finder: &Finder| -> Vec<&str> { (0..4).map(|i| range_marker(finder, i)).collect() };
        assert_eq!(markers(&finder), [" ", " ", " ", " "]);
        finder.move_by(3);
        finder.toggle_mark();
        assert_eq!(markers(&finder), [" ", " ", " ", "●"]);
        finder.move_by(-2);
        assert_eq!(markers(&finder), [" ", "●", "│", "●"]);
    }
}
