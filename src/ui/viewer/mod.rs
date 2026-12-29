// The viewer's state: the laid-out document, the top row, the mode and the status note; keys
// change it and `frame` draws it as rows of segments. No terminal I/O here (see ui/run.rs).
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::diagram::kitty::placeholder_image;
use crate::diagram::service::DiagramService;
use crate::diagram::worker::Finished;
use crate::document::Doc;
use crate::highlight::worker::Progress;
use crate::layout::{DiagramFn, DiagramStatus, DiagramText, LayoutOptions, Line, LineKind, layout};
use crate::nav::anchor::{Anchor, anchor_at, exact_lines, top_for};
use crate::nav::changes::{
    ChangeMarks, ChangeNote, MarkKind, NoMarks, change_marks, change_status, mark_glyph,
    mark_is_addition, no_marks_message, step_message, step_target, summarize, where_of,
};
use crate::nav::diff::{Hunk, diff_lines, map_old_line};
use crate::nav::gutter::{
    MAX_GOTO_DIGITS, gutter_cols, gutter_text, line_count, row_numbers, row_of_line,
};
use crate::nav::links::{
    Hint, Target, assign_hints, describe_target, hint_count, hint_prompt, resolve_target,
};
use crate::nav::numbers::{
    DigitResult, LineMatch, feed_digit, label_width, missing_message, numbering_status,
    place_labels, typing_prompt,
};
use crate::nav::outline::{
    Heading, anchor_ids, current_heading, heading_count, headings, next_heading, prev_heading,
};
use crate::nav::row::{HScroll, Mark, RowOptions, render_row, row_overflow, scroll_width};
use crate::nav::search::{Match, find_matches, first_from, match_status};
use crate::nav::select::{Pos, Selection, copied_message, line_range, selection_text, word_at};
use crate::nav::state::SavedPosition;
use crate::style::cells::to_cells;
use crate::style::text::{
    Segment, Style, fit_tail, fit_text, sanitise, seg, segments_width, text_width,
};
use crate::style::theme;
use crate::term::input::{Key, MouseAction, WheelDir};

use super::highlights::{Asker, Highlights};
use crate::explorer::finder::Finder;
use crate::explorer::meta::Meta;
use crate::explorer::modes;
use crate::explorer::pane::Explorer;
use crate::explorer::projects::Projects;
use crate::nav::command::output_rows;

mod browse;
use browse::Arrangement;
mod command;
mod finder_box;
mod finder_preview;
mod git;

pub use git::{CommittedFile, Job};

/// Shown when Esc has nothing to dismiss: Esc never quits, so say which keys do.
pub const ESC_HINT: &str = "press q to quit";
/// Layout margin, cells each side.
const MARGIN: usize = 2;
/// How long a status note shows by default.
pub const NOTE_MS: u64 = 2000;

/// One heading of the help and its keys, as (keys, what they do). The widest key plus the longest
/// description must keep the box within 80 columns (a test checks it).
const HELP: &[(&str, &[(&str, &str)])] = &[
    (
        "Move",
        &[
            ("j k ↓ ↑", "scroll one line"),
            ("J K", "half page, down / up"),
            ("space PgDn PgUp", "page, down / up (also Ctrl-F / Ctrl-B)"),
            ("g G Home End", "top / bottom"),
            (": number Enter", "go to a source line, :50 for line 50"),
            ("L", "line numbers on / off"),
            ("O [ ]", "outline (in the file); previous / next heading"),
            ("w", "no-wrap: code and tables keep their width"),
            ("h l ← →", "no-wrap: scroll the topmost wide block sideways"),
        ],
    ),
    (
        "Search",
        &[
            ("/ n N", "search; next / previous match"),
            ("1-999", "during a search: type a match's number to jump"),
        ],
    ),
    (
        "Links and copying",
        &[
            ("f", "number the links on screen, type one to open it"),
            ("C", "copy the whole file (its text as on disk)"),
            (
                "drag, 2 / 3 clicks",
                "select text / a word / a line; copied",
            ),
        ],
    ),
    (
        "Changes",
        &[
            ("F", "follow mode: jump to the end on every change"),
            ("z", "jump mode: scroll to the change on every change"),
            (
                "{ }, mouse fwd/back",
                "previous / next change (the current one on grey)",
            ),
            ("r", "reload the file (explorer: the folders too)"),
            ("a", "folder: list every file (leaves c / d)"),
            ("c", "folder: list only the files changed in git"),
            ("d", "folder: as c, each file shown as a diff"),
            ("b", "folder: c / d for one commit or a run of them"),
        ],
    ),
    (
        "Folder",
        &[
            ("Tab", "move the keys between the explorer and the file"),
            ("t", "hide / show the explorer"),
            ("< >, drag border", "narrow / widen the explorer"),
            ("o", "find a file by name or path (Tab: also ignored)"),
            ("p", "find a git project and browse it"),
            ("Shift-↑ ↓, wheel", "find box: scroll the preview"),
            (
                "click, 2 clicks",
                "find boxes (o p l b): select / pick a match",
            ),
            ("wheel over the list", "find boxes: scroll the list"),
            ("s /", "search file contents (/ in the explorer)"),
            (
                "→ Enter space",
                "explorer: open / close a folder, or enter a file",
            ),
            ("←", "explorer: close a folder, or go to its parent"),
            ("l h", "explorer: cd into a folder below / cd .."),
        ],
    ),
    (
        "File",
        &[
            ("e", "edit the file in $VISUAL / $EDITOR at this line"),
            ("m", "permissions, owner, size, date (explorer: strip)"),
            ("!", "run a command ($f: the path); Enter alone: shell"),
        ],
    ),
    (
        "General",
        &[
            ("?", "toggle this help"),
            (
                "Esc",
                "clear a number, selection, search, c / d, marks, box",
            ),
            ("q Ctrl-C", "quit"),
        ],
    ),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Help,
    /// Typing a search (`/`).
    Search,
    /// Typing a line number to go to (`:`).
    Goto,
    Outline,
    /// Link numbers on screen, waiting for one to be typed (`f`).
    Hints,
    /// The find box: a file (`o`), a folder (`l` in the explorer), a project (`p`) or a commit
    /// (`b`).
    Finder,
    /// Typing a `!` command.
    Command,
    /// A command's output in a panel; any key closes it.
    Output,
}

/// What a key asks of the caller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Something may have changed: paint.
    Paint,
    /// Nothing changed.
    Ignore,
    Quit,
    /// `r`: read the file again and show it (`reloaded`).
    Reload,
    /// `e`: hand the terminal to the editor at `edit_line`.
    Edit,
    /// Put this text on the clipboard (the note saying so is already set).
    Copy(String),
    /// Hand this checked URL or real path to the desktop (the note is already set).
    Open(String),
    /// Browse mode: show this file (the explorer's cursor landed on it).
    Select(PathBuf),
    /// Browse mode: show this notice in place of the file (`d` with nothing to show).
    Notice(&'static str),
    /// Browse mode: list the browsed folder's files (for the finder) in the background.
    ListFiles,
    /// Walk the project roots for the project box, in the background.
    ListProjects,
    /// Run a `!` command line in `folder`, `$f` being `target`.
    RunCommand {
        line: String,
        folder: PathBuf,
        target: String,
    },
    /// Enter on an empty `!` prompt: hand the terminal to $SHELL in `folder`.
    Shell(PathBuf),
}

/// A frame: the body rows from the top, then the status bar.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub body: Vec<Vec<Segment>>,
    pub status: Vec<Segment>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Follow {
    Off,
    On,
    /// The reader scrolled up while following: F resumes.
    Paused,
}

enum NoteText {
    Plain(String),
    /// A content change, worded when drawn: once the change is scrolled into view "below" goes.
    Change(ChangeNote),
}

struct Note {
    text: NoteText,
    until: Instant,
    /// About the folder browsed ("browsing sub/"), not the file: it outlives a file opening.
    about_folder: bool,
}

struct Search {
    query: String,
    matches: Vec<Match>,
    /// Line → indices of the matches on it.
    by_line: HashMap<usize, Vec<usize>>,
    current: usize,
}

struct OutlineBox {
    items: Vec<Heading>,
    sel: usize,
    scroll: usize,
}

#[derive(Clone, Copy)]
struct Click {
    at: Instant,
    line: usize,
    col: usize,
    count: u8,
}

/// How long a change is highlighted.
const FLASH: Duration = Duration::from_millis(1500);
/// Clicks closer together than this on the same spot count as a double or triple click.
const MULTI_CLICK: Duration = Duration::from_millis(400);
/// Cells per `h` / `l` press, and per horizontal wheel notch.
const HSTEP: usize = 8;
const WHEEL_HSTEP: usize = 4;
/// Rows per vertical wheel notch: the document, the explorer and the find box's preview.
const WHEEL_ROWS: isize = 3;
/// Dragging past the top or bottom scrolls one row this often (terminals report only motion).
const EDGE_TICK: Duration = Duration::from_millis(50);

pub struct Viewer {
    doc: Doc,
    /// The text `doc` was parsed from: changes are diffed against it.
    source: String,
    /// What the status bar calls the document.
    name: String,
    /// Relative links resolve from this file's folder (stdin: the working folder).
    link_base: PathBuf,
    lines: Vec<Line>,
    /// Bumped at each layout: hint numbers depend on it.
    layout_gen: u64,
    top: usize,
    mode: Mode,
    note: Option<Note>,
    cols: usize,
    rows: usize,
    wrap: bool,
    /// Highlighted code blocks, when a highlight thread runs.
    highlights: Option<Highlights>,
    /// Diagram images, once the terminal said it shows them; and what a fence without one shows.
    diagrams: Option<DiagramService>,
    diagram_text: DiagramText,
    follow: Follow,
    /// Jump mode (`z`): every change scrolls into view.
    jump: bool,
    /// The last change's hunks, kept as source lines and mapped onto rows at every layout.
    changes: Option<Vec<Hunk>>,
    marks: Option<ChangeMarks>,
    /// The rows the last change touched, highlighted until `flash_until`.
    flash_hunks: Option<Vec<Hunk>>,
    flash_marks: Option<ChangeMarks>,
    flash_until: Option<Instant>,
    /// The change `{` / `}` last went to.
    change_current: Option<usize>,
    no_marks: NoMarks,
    search: Option<Search>,
    /// The search being typed.
    prompt: String,
    /// A search-result number partly typed.
    number_typed: String,
    /// The line number being typed after `:`.
    goto: String,
    /// `L`'s choice for this run; None until pressed: on for code files, off for markdown.
    numbers_choice: Option<bool>,
    /// The number column's width (0: hidden) and each row's number, set by every layout.
    number_cols: usize,
    row_numbers: Vec<Option<usize>>,
    outline: Option<OutlineBox>,
    hints: Vec<Hint>,
    hint_typed: String,
    /// What the hint numbers were made for (`view_key`).
    hints_for: String,
    selection: Option<Selection>,
    dragging: bool,
    /// The pointer moved during the press: a release copies.
    dragged: bool,
    last_click: Option<Click>,
    /// The find box's last click: when, and the match it selected (its place in the matches). A
    /// second click on it within `MULTI_CLICK` opens it.
    finder_click: Option<(Instant, usize)>,
    /// The source line of the last click: `e` opens there while it is on screen.
    click_source: Option<usize>,
    last_pointer: (usize, usize),
    /// Dragging past an edge: the direction and when the next row scrolls.
    edge: Option<(isize, Instant)>,
    /// No-wrap mode: how far each wide block is scrolled sideways, and how far it can go.
    hoff: HashMap<String, usize>,
    block_overflow: HashMap<Option<u32>, usize>,
    /// The file shown; None for stdin, or browse mode before a file is picked.
    path: Option<PathBuf>,
    /// The text came from stdin.
    from_stdin: bool,
    /// Browse mode: the explorer, whether it shows, whether it has the keys, its set width.
    explorer: Option<Explorer>,
    explorer_shown: bool,
    explorer_focused: bool,
    explorer_width: Option<usize>,
    /// The explorer's border is being dragged.
    resizing: bool,
    /// The info strip under the tree (`m`), and what it has looked up.
    meta_shown: bool,
    meta_cache: HashMap<PathBuf, Result<Meta, String>>,
    finder: Option<Finder>,
    /// The file box's preview: the file asked for and the newest load kept.
    finder_preview: finder_preview::FinderPreview,
    /// The project box's list, walked once a session and again each time it opens.
    projects: Projects,
    /// The home folder, shown as `~` in the project box and the `!` prompt.
    home: Option<PathBuf>,
    /// The terminal's background, for the explorer's darker tint.
    background: Option<String>,
    /// `d`'s row tints, from the terminal's background; None when it did not say.
    diff_tints: Option<theme::DiffTints>,
    /// The status bar's background; None when the terminal did not report its own.
    status_surface: Option<Style>,
    /// The change `{` / `}` last went to, laid under its rows: a faint surface over the
    /// terminal's background, or `theme::CHANGE_CURRENT` when it did not say.
    current_change: Style,
    /// The folder browsed before the last re-root (`cd -`).
    previous_root: Option<PathBuf>,
    command: command::CommandState,
    git: git::GitState,
    /// Source lines whose highlighting arrived off screen since the last layout.
    highlight_skipped: Option<(usize, usize)>,
    /// Config `max-width`: the widest the document is laid out.
    max_width: Option<usize>,
    /// Config `[keys]`: the key pressed → the built-in key it acts as (normal mode and the explorer).
    keys: HashMap<String, String>,
}

/// A name for the status bar: sanitised, line breaks and tabs shown as `?`.
fn one_line(name: &str) -> String {
    sanitise(name).replace(['\t', '\n', '\r'], "?")
}

/// HH:MM:SS, local time.
pub fn clock() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let seconds = now as libc::time_t;
    // SAFETY: an all-zero `tm` is a valid value of the C struct.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: localtime_r reads `seconds` and writes only into `tm`, which outlives the call.
    let filled = unsafe { !libc::localtime_r(&seconds, &mut tm).is_null() };
    if !filled {
        return "--:--:--".to_string();
    }
    format!("{:02}:{:02}:{:02}", tm.tm_hour, tm.tm_min, tm.tm_sec)
}

impl Viewer {
    pub fn new(
        doc: Doc,
        source: String,
        name: &str,
        link_base: PathBuf,
        cols: usize,
        rows: usize,
        highlights: Option<Highlights>,
    ) -> Viewer {
        let mut viewer = Viewer {
            doc,
            source,
            name: name.to_string(),
            link_base,
            lines: Vec::new(),
            layout_gen: 0,
            top: 0,
            mode: Mode::Normal,
            note: None,
            cols,
            rows,
            wrap: true,
            highlights,
            diagrams: None,
            diagram_text: DiagramText::Source,
            follow: Follow::Off,
            jump: false,
            changes: None,
            marks: None,
            flash_hunks: None,
            flash_marks: None,
            flash_until: None,
            change_current: None,
            no_marks: NoMarks::Unchanged,
            search: None,
            prompt: String::new(),
            number_typed: String::new(),
            goto: String::new(),
            numbers_choice: None,
            number_cols: 0,
            row_numbers: Vec::new(),
            outline: None,
            hints: Vec::new(),
            hint_typed: String::new(),
            hints_for: String::new(),
            selection: None,
            dragging: false,
            dragged: false,
            last_click: None,
            finder_click: None,
            click_source: None,
            last_pointer: (0, 0),
            edge: None,
            hoff: HashMap::new(),
            block_overflow: HashMap::new(),
            path: None,
            from_stdin: false,
            explorer: None,
            explorer_shown: true,
            explorer_focused: false,
            explorer_width: None,
            resizing: false,
            meta_shown: false,
            meta_cache: HashMap::new(),
            finder: None,
            finder_preview: finder_preview::FinderPreview::default(),
            projects: Projects::default(),
            home: None,
            background: None,
            diff_tints: None,
            status_surface: None,
            current_change: theme::CHANGE_CURRENT,
            previous_root: None,
            command: command::CommandState::default(),
            git: git::GitState::default(),
            highlight_skipped: None,
            max_width: None,
            keys: HashMap::new(),
        };
        viewer.relayout(None);
        viewer
    }

    /// The file shown, its text's origin and the explorer; set once after `new`.
    pub fn set_source_of(
        &mut self,
        path: Option<PathBuf>,
        from_stdin: bool,
        explorer: Option<Explorer>,
        explorer_width: Option<usize>,
    ) {
        self.path = path;
        self.from_stdin = from_stdin;
        self.explorer_focused = explorer.is_some();
        self.explorer = explorer;
        self.explorer_width = explorer_width;
        // The explorer narrows the document's pane; without one the layout stands.
        if self.explorer.is_some() {
            self.relayout(None);
        }
    }

    /// The terminal's background colour, from the probe.
    pub fn set_background(&mut self, bg: Option<String>) {
        let tints = match theme::diff_tints(bg.as_deref()) {
            Ok(tints) => tints,
            Err(e) => {
                self.notify(
                    &format!("background colour ignored: {e}"),
                    4000,
                    Instant::now(),
                );
                None
            }
        };
        // The same colour `diff_tints` read: a bad one was reported just above.
        self.status_surface = theme::status_surface(bg.as_deref()).ok().flatten();
        self.current_change = theme::current_change(bg.as_deref())
            .ok()
            .flatten()
            .unwrap_or(theme::CHANGE_CURRENT);
        self.background = bg;
        // `d` lays the old lines out red without a tint, in their colours with one.
        let relayout = self.git.head_marks && tints != self.diff_tints;
        self.diff_tints = tints;
        if relayout {
            self.relayout(None);
        }
    }

    /// The document's pane: its first screen column and its width.
    fn pane_left(&self) -> usize {
        self.explorer_edge() + self.number_cols
    }

    /// The first screen column past the explorer and its border; 0 with it stacked above.
    fn explorer_edge(&self) -> usize {
        match self.arrangement() {
            Arrangement::Side { cols } => cols + 1,
            _ => 0,
        }
    }

    /// The number column's width for the file shown, at the current window size.
    fn wanted_number_cols(&self) -> usize {
        let shown = self
            .numbers_choice
            .unwrap_or_else(|| git::is_bare_code(&self.doc));
        if !shown {
            return 0;
        }
        let pane = self.cols.saturating_sub(self.explorer_edge());
        gutter_cols(line_count(&self.source), pane)
    }

    fn pane_cols(&self) -> usize {
        self.cols.saturating_sub(self.pane_left())
    }

    /// The width the document is laid out at: the pane, capped by the config's `max-width`.
    fn layout_width(&self) -> usize {
        match self.max_width {
            Some(max) => self.pane_cols().min(max),
            None => self.pane_cols(),
        }
    }

    /// The config's preferences: start wrapped or not, the layout width cap, and key remaps.
    pub fn configure(
        &mut self,
        wrap: bool,
        max_width: Option<usize>,
        keys: HashMap<String, String>,
    ) {
        let relayout = (wrap, max_width) != (self.wrap, self.max_width);
        self.wrap = wrap;
        self.max_width = max_width;
        self.keys = keys;
        if relayout {
            self.relayout(None);
        }
    }

    /// The home folder, which the project box and the `!` prompt show as `~`.
    pub fn set_home(&mut self, home: Option<PathBuf>) {
        self.home = home;
    }

    /// Rows above the status bar: the explorer's and the document's.
    fn screen_rows(&self) -> usize {
        self.rows.saturating_sub(1).max(1)
    }

    /// Rows of the document's pane: the screen's, less the explorer stacked above it.
    fn body_height(&self) -> usize {
        self.screen_rows().saturating_sub(self.doc_top()).max(1)
    }

    fn max_top(&self) -> usize {
        self.lines.len().saturating_sub(self.body_height())
    }

    /// Lay the document out again, keeping the same content at the top (its source line moved by
    /// `map_line` across an edit), at the end in follow mode, and the markers, search, outline
    /// and hints carried onto the new rows.
    fn relayout(&mut self, map_line: Option<&dyn Fn(usize) -> usize>) {
        self.refresh_source_doc();
        self.highlight_skipped = None;
        let anchor = anchor_at(&self.lines, self.top).map(|a| match map_line {
            Some(map) => Anchor {
                line: map(a.line),
                ..a
            },
            None => a,
        });
        let before = (self.lines.len(), self.layout_width());
        self.number_cols = self.wanted_number_cols();
        let highlights = self.highlights.as_ref();
        let lookup = |code: &str, lang: &str| highlights.and_then(|h| h.lookup(code, lang));
        let diagrams = self.diagrams.as_ref();
        let status = |source: &str, cols: usize| match diagrams {
            Some(d) => d.status(source, cols),
            None => DiagramStatus::Pending,
        };
        let options = LayoutOptions {
            width: self.layout_width(),
            margin: MARGIN,
            wrap: self.wrap,
            highlight: Some(&lookup),
            diagram: diagrams.is_some().then_some(&status as &DiagramFn),
            diagram_text: self.diagram_text,
        };
        if let Some(d) = diagrams {
            d.begin_layout();
        }
        let doc = self.layout_doc();
        let mut lines = layout(doc, &options);
        // A layout told "not tried" for fences once a timed-out one is gone runs once more.
        if diagrams.is_some_and(DiagramService::end_layout) {
            if let Some(d) = diagrams {
                d.begin_layout();
            }
            lines = layout(doc, &options);
            if let Some(d) = diagrams {
                d.end_layout();
            }
        }
        // Before the anchor is looked up: the removed rows are part of what is on screen. Before
        // the misses are sent: the old file's highlighting is one of them.
        let removed = self.removed_view(&lines, &lookup);
        let requested = highlights.map(|h| h.request_missing(Asker::Document));
        self.git.removed_at = None;
        let mut head_marks = None;
        match removed {
            Some(view) => {
                self.lines = view.lines;
                self.git.removed_at = Some(view.edit_at);
                head_marks = Some(view.marks);
            }
            None => self.lines = lines,
        }
        self.row_numbers = row_numbers(&self.lines);
        self.layout_gen += 1;
        if let Some(anchor) = anchor {
            self.top = top_for(&self.lines, &anchor);
        }
        self.top = self.top.min(self.max_top());
        // Follow mode stays at the end through every layout: file change, highlight, resize, r.
        if self.follow == Follow::On {
            self.top = self.max_top();
        }
        self.marks = match head_marks {
            Some(marks) => Some(marks),
            None => self.changes.as_ref().map(|h| change_marks(&self.lines, h)),
        };
        self.flash_marks = self
            .flash_hunks
            .as_ref()
            .map(|h| change_marks(&self.lines, h));
        self.compute_overflow();
        // A selection is held by line index: kept only if the lines it points at did not move.
        if (self.lines.len(), self.layout_width()) != before {
            self.clear_selection();
        }
        if let Some(query) = self.search.as_ref().map(|s| s.query.clone()) {
            self.set_matches(&query, false);
        }
        self.refresh_outline();
        self.sync_hints();
        if let Some(Err(e)) = requested {
            self.notify(&format!("highlighting stopped: {e}"), 4000, Instant::now());
        }
    }

    /// The outline box after a layout: the same heading stays selected (by text and level, the
    /// nearest such), not the same index; with no headings left the box closes.
    fn refresh_outline(&mut self) {
        if self.mode != Mode::Outline {
            return;
        }
        let Some(old) = self.outline.take() else {
            return;
        };
        let items = headings(&self.lines);
        if items.is_empty() {
            self.mode = Mode::Normal;
            return;
        }
        let was = old.items.get(old.sel);
        let mut sel = old.sel.min(items.len() - 1);
        let mut best = usize::MAX;
        for (k, h) in items.iter().enumerate() {
            if was.is_some_and(|w| w.text == h.text && w.level == h.level)
                && k.abs_diff(old.sel) < best
            {
                best = k.abs_diff(old.sel);
                sel = k;
            }
        }
        self.outline = Some(OutlineBox {
            items,
            sel,
            scroll: old.scroll,
        });
    }

    /// Diagrams as images through `service`, or (None) shown as `text`: after the probe.
    pub fn set_diagrams(&mut self, service: Option<DiagramService>, text: DiagramText) {
        self.diagrams = service;
        self.diagram_text = text;
        // Only diagram rows change: a big document without any is not laid out again.
        if self.lines.iter().any(|l| l.kind == LineKind::Diagram) {
            self.relayout(None);
        }
    }

    /// A finished render; true when the document should be laid out again.
    pub fn take_diagram(&mut self, finished: Finished, now: Instant) -> bool {
        let Some(d) = &self.diagrams else {
            return false;
        };
        let changed = d.take_finished(finished);
        if let Some(problem) = d.take_problem() {
            self.notify(&problem, 4000, now);
        }
        changed
    }

    /// Image transmissions and deletions to write before the next frame. An image is sent once
    /// its rows come within a screen of the view, so it is in the terminal before it scrolls in,
    /// and deleted once they are more than two screens away (the gap keeps scrolling back and
    /// forth from sending it again and again).
    pub fn pending_sequences(&self) -> String {
        let Some(diagrams) = &self.diagrams else {
            return String::new();
        };
        let height = self.body_height();
        let near = self.images_in_rows(self.top.saturating_sub(height), self.top + 2 * height);
        let kept = self.images_in_rows(self.top.saturating_sub(2 * height), self.top + 3 * height);
        diagrams.pending_sequences(&near, &kept)
    }

    /// The images whose placeholder rows lie in `from..to`.
    fn images_in_rows(&self, from: usize, to: usize) -> HashSet<u32> {
        let to = to.min(self.lines.len());
        let from = from.min(to);
        self.lines[from..to]
            .iter()
            .flat_map(|line| line.segs.iter())
            .filter_map(placeholder_image)
            .collect()
    }

    /// Deletions of this process's images, to write on leaving the terminal; they are sent
    /// again on return.
    pub fn delete_sent_images(&self) -> String {
        self.diagrams
            .as_ref()
            .map(DiagramService::delete_sent)
            .unwrap_or_default()
    }

    /// Whether diagrams are drawn as images.
    pub fn shows_images(&self) -> bool {
        self.diagrams.is_some()
    }

    /// Lay out again with what has been highlighted since: the document, and the find box's
    /// preview when it shows, so the run loop's timing of a refresh counts both.
    pub fn refresh(&mut self) {
        self.relayout(None);
        self.refresh_preview();
    }

    /// The highlight thread's progress; true when the document should be laid out again.
    pub fn take_highlight(&mut self, progress: Progress, now: Instant) -> bool {
        // A file shown whole as code: a chunk wholly off screen waits for the next layout (the
        // last chunk always makes one), so a big file colouring in does not re-lay out under the
        // keys. Its source lines are the chunk's lines, counted from 1. A chunk of a block the find
        // box's preview asked for is laid out, wherever it falls in the document.
        let off_screen = match &progress {
            Progress::Lines {
                key,
                from,
                lines,
                done,
            } if !done
                && !self.preview_wants(*key)
                && self.laid_out_bare_code()
                && !lines.is_empty() =>
            {
                let (first, last) = self.visible_code_lines();
                let (chunk_first, chunk_last) = (*from + 1, *from + lines.len());
                let off = chunk_last < first || chunk_first > last;
                if off {
                    self.highlight_skipped = Some(match self.highlight_skipped {
                        Some((a, b)) => (a.min(chunk_first), b.max(chunk_last)),
                        None => (chunk_first, chunk_last),
                    });
                }
                off
            }
            _ => false,
        };
        let Some(highlights) = self.highlights.as_mut() else {
            return false;
        };
        match highlights.take(progress) {
            Ok(changed) => changed && !off_screen,
            Err(e) => {
                self.notify(&format!("highlighting stopped on a line: {e}"), 4000, now);
                true
            }
        }
    }

    /// In a file shown whole as code: the first and last source lines on screen. A code row's
    /// line is how many code lines start at or above it (soft-wrap continuations and `d`'s removed
    /// rows do not start one).
    fn visible_code_lines(&self) -> (usize, usize) {
        let starts = |rows: &[Line]| {
            rows.iter()
                .filter(|l| l.source.is_some() && l.code.is_some_and(|c| !c.cont))
                .count()
        };
        let top = self.top.min(self.lines.len());
        let end = (self.top + self.body_height()).min(self.lines.len());
        let first = starts(&self.lines[..=top.min(self.lines.len().saturating_sub(1))]).max(1);
        let last = first.max(starts(&self.lines[..end]));
        (first, last)
    }

    /// Highlighting skipped as off screen has come on screen (a scroll): the run loop lays the
    /// document out again, so it shows coloured.
    pub fn skipped_highlight_on_screen(&mut self) -> bool {
        let Some((from, to)) = self.highlight_skipped else {
            return false;
        };
        let (first, last) = self.visible_code_lines();
        if to < first || from > last {
            return false;
        }
        self.highlight_skipped = None;
        true
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        if (cols, rows) == (self.cols, self.rows) {
            return;
        }
        self.cols = cols;
        self.rows = rows;
        self.relayout(None);
        // The explorer may have moved above the document, or beside it, and changed height.
        self.keep_cursor_in_view();
    }

    /// Open at a remembered position.
    pub fn open_at(&mut self, pos: SavedPosition) {
        let anchor = Anchor {
            line: pos.line,
            row: pos.row,
            rows: pos.rows,
            lead: 0,
        };
        self.top = top_for(&self.lines, &anchor).min(self.max_top());
    }

    /// Where the reader is, to remember; None at the very top.
    pub fn top_position(&self) -> Option<SavedPosition> {
        if self.top == 0 {
            return None;
        }
        let a = anchor_at(&self.lines, self.top)?;
        Some(SavedPosition {
            line: a.line,
            row: a.row,
            rows: a.rows,
        })
    }

    /// The text on screen, as it was read: what a reload or an edit is compared with.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// The line `e` opens at: the last click if that line is still on screen, else the source
    /// line at the top of the screen.
    pub fn edit_line(&self) -> usize {
        let end = (self.top + self.body_height()).min(self.lines.len());
        if let Some(clicked) = self.click_source {
            let exact = exact_lines(&self.lines);
            if (self.top..end).any(|i| self.edit_line_of(i, &exact) == Some(clicked)) {
                return clicked;
            }
        }
        // A screen of removed rows at the end has no current line below it: the line they followed.
        anchor_at(&self.lines, self.top)
            .map(|a| a.line)
            .or_else(|| self.removed_line(self.top))
            .unwrap_or(1)
    }

    /// The line `e` opens at for row `i`: its source line, or for a removed row the line it sat
    /// above.
    fn edit_line_of(&self, i: usize, exact: &[Option<usize>]) -> Option<usize> {
        exact[i].or_else(|| self.removed_line(i))
    }

    fn removed_line(&self, i: usize) -> Option<usize> {
        self.git.removed_at.as_ref()?.get(&i).copied()
    }

    pub fn notify(&mut self, text: &str, ms: u64, now: Instant) {
        self.note = Some(Note {
            text: NoteText::Plain(text.to_string()),
            until: now + Duration::from_millis(ms),
            about_folder: false,
        });
    }

    /// A note about the folder browsed, which stays when a file of it opens.
    pub fn notify_folder(&mut self, text: &str, ms: u64, now: Instant) {
        self.notify(text, ms, now);
        if let Some(note) = self.note.as_mut() {
            note.about_folder = true;
        }
    }

    /// When something on screen changes by itself: the status note, the change flash, or the
    /// next row of a drag past the edge.
    pub fn next_expiry(&self) -> Option<Instant> {
        [
            self.note.as_ref().map(|n| n.until),
            self.flash_until,
            self.edge.map(|(_, at)| at),
            self.git.grep_due.as_ref().map(|(at, _)| *at),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// Act on what is due; true when something changed.
    pub fn expire(&mut self, now: Instant) -> bool {
        let mut changed = false;
        if self.note.as_ref().is_some_and(|n| n.until <= now) {
            self.note = None;
            changed = true;
        }
        if self.flash_until.is_some_and(|until| until <= now) {
            self.stop_flash();
            changed = true;
        }
        if let Some((dir, at)) = self.edge
            && at <= now
        {
            changed |= self.edge_tick(dir, now);
        }
        changed |= self.grep_tick(now);
        changed
    }

    fn stop_flash(&mut self) {
        self.flash_hunks = None;
        self.flash_marks = None;
        self.flash_until = None;
    }

    /// New content from disk (the watcher, or `r`): show it, in jump mode go to the change
    /// (unless mid-interaction), flash the rows it touched, and say so.
    pub fn apply_content(
        &mut self,
        doc: Doc,
        source: String,
        lead: &str,
        short: &str,
        now: Instant,
    ) {
        let busy = self.interacting();
        let hunks = self.take_content(doc, source);
        if !hunks.is_empty() {
            if !busy {
                self.jump_to_change();
            }
            self.flash_until = Some(now + FLASH);
        }
        self.notify_change(lead, short, &hunks, 3000, now);
    }

    /// A prompt, an overlay, link hints, a partly typed number or a drag (of a selection or the
    /// explorer's border) is in progress.
    fn interacting(&self) -> bool {
        self.mode != Mode::Normal || !self.number_typed.is_empty() || self.dragging || self.resizing
    }

    /// Show new content: diff it against what is on screen, lay out with the reading anchor
    /// carried across the edit, and replace the markers. Identical content leaves the markers
    /// alone. The hunks ([] for no change).
    pub fn take_content(&mut self, doc: Doc, source: String) -> Vec<Hunk> {
        let hunks = diff_lines(&self.source, &source);
        self.doc = doc;
        self.source = source;
        self.clear_selection();
        if hunks.is_empty() {
            self.relayout(None);
            return hunks;
        }
        // A line number from the old content may now point at other text.
        self.click_source = None;
        self.changes = Some(hunks.clone());
        // In `d` the markers show everything the file differs from HEAD by (none when nothing does).
        let against_head = self.against_head(&self.source);
        if let Some(head) = &against_head {
            self.changes = (!head.is_empty()).then(|| head.clone());
        }
        self.flash_hunks = Some(hunks.clone());
        self.change_current = None;
        let map = |line: usize| map_old_line(&hunks, line);
        self.relayout(Some(&map));
        if against_head.as_ref().is_some_and(Vec::is_empty) {
            self.no_marks = NoMarks::SameAsHead;
        } else if self.marks.as_ref().is_none_or(|m| m.targets.is_empty()) {
            self.no_marks = NoMarks::NothingShown;
        }
        hunks
    }

    /// The status note for a content change, worded from the hunks and fitted when drawn.
    pub fn notify_change(
        &mut self,
        lead: &str,
        short: &str,
        hunks: &[Hunk],
        ms: u64,
        now: Instant,
    ) {
        let summary = if hunks.is_empty() {
            None
        } else {
            Some(summarize(hunks))
        };
        let note = ChangeNote {
            lead: lead.to_string(),
            short: short.to_string(),
            summary,
            place: "",
        };
        self.note = Some(Note {
            text: NoteText::Change(note),
            until: now + Duration::from_millis(ms),
            about_folder: false,
        });
    }

    /// Jump mode: bring the first change into view, a third of the way down, unless part of it
    /// already is on screen.
    fn jump_to_change(&mut self) {
        if !self.jump || self.interacting() {
            return;
        }
        if self.marks.as_ref().is_none_or(|m| m.targets.is_empty()) {
            return;
        }
        self.change_current = Some(0);
        self.reveal_target(0);
    }

    fn reveal_target(&mut self, index: usize) {
        let Some(t) = self
            .marks
            .as_ref()
            .and_then(|m| m.targets.get(index))
            .copied()
        else {
            return;
        };
        let h = self.body_height();
        if t.last < self.top || t.first >= self.top + h {
            self.set_top(t.first as isize - (h / 3) as isize);
        }
    }

    fn clear_changes(&mut self) {
        self.changes = None;
        self.marks = None;
        self.change_current = None;
        self.no_marks = NoMarks::Cleared;
        self.stop_flash();
    }

    /// `{` / `}`: go to the previous / next change, wrapping around; in `d`, on to the previous /
    /// next file instead (`step_past_edge`).
    fn step_change(&mut self, forward: bool, now: Instant) -> Outcome {
        let targets = self
            .marks
            .as_ref()
            .map(|m| m.targets.clone())
            .unwrap_or_default();
        let step = step_target(
            &targets,
            self.change_current,
            self.top,
            self.body_height(),
            forward,
        );
        let at_edge = step.is_none_or(|(_, wrapped)| wrapped);
        if at_edge && self.steps_across_files() {
            return self.step_past_edge(forward, now);
        }
        let Some((index, wrapped)) = step else {
            return self.say(no_marks_message(self.no_marks), now);
        };
        self.change_current = Some(index);
        self.reveal_target(index);
        self.say(&step_message(index, targets.len(), wrapped, forward), now)
    }

    fn toggle_follow(&mut self, now: Instant) -> Outcome {
        if self.follow == Follow::On {
            self.follow = Follow::Off;
            return self.say("follow off", now);
        }
        self.follow = Follow::On;
        self.top = self.max_top();
        // The reload behaviours are exclusive: following the end turns jump-to-change off.
        if self.jump {
            self.jump = false;
            return self.say("follow on, jump to change off", now);
        }
        self.say("follow on", now)
    }

    fn toggle_jump(&mut self, now: Instant) -> Outcome {
        if self.jump {
            self.jump = false;
            return self.say("jump to change off", now);
        }
        self.jump = true;
        if self.follow != Follow::Off {
            self.follow = Follow::Off;
            return self.say("jump to change on, follow off", now);
        }
        self.say("jump to change on", now)
    }

    /// Set the top row, clamped. Scrolling up while following pauses follow mode.
    fn set_top(&mut self, top: isize) {
        self.top = top.clamp(0, self.max_top() as isize) as usize;
        if self.follow == Follow::On && self.top < self.max_top() {
            self.follow = Follow::Paused;
        }
    }

    fn scroll_to(&mut self, top: isize) -> Outcome {
        self.set_top(top);
        Outcome::Paint
    }

    /// Bring line `i` on screen a third of the way down, unless it already is.
    fn reveal_line(&mut self, i: usize) {
        let h = self.body_height();
        if i < self.top || i >= self.top + h {
            self.set_top(i as isize - (h / 3) as isize);
        }
    }

    /// Switch modes; any mode but normal ends a drag (nothing is copied).
    fn set_mode(&mut self, mode: Mode) {
        if mode != Mode::Normal && self.dragging {
            self.clear_selection();
        }
        if mode != Mode::Normal {
            self.resizing = false;
        }
        self.mode = mode;
    }

    pub fn handle(&mut self, key: &Key, now: Instant) -> Outcome {
        let outcome = match key {
            Key::Wheel { dir, x, y, .. } => self.wheel(*dir, usize::from(*x), usize::from(*y)),
            Key::Mouse {
                action,
                button,
                x,
                y,
                ..
            } => self.mouse(*action, *button, usize::from(*x), usize::from(*y), now),
            Key::Paste(text) => self.paste(text),
            Key::Key {
                name, shift: true, ..
            } if self.shows_preview() && matches!(name.as_str(), "up" | "down") => {
                self.scroll_preview(if name == "down" { 1 } else { -1 })
            }
            Key::Key {
                name, ctrl, alt, ..
            } => self.key(name, *ctrl, *alt, now),
            Key::Reply(_) => Outcome::Ignore,
        };
        self.sync_hints();
        outcome
    }

    fn wheel(&mut self, dir: WheelDir, x: usize, y: usize) -> Outcome {
        if self.mode == Mode::Finder {
            return self.finder_wheel(dir, x, y);
        }
        if matches!(self.mode, Mode::Help | Mode::Outline | Mode::Output) {
            return Outcome::Ignore;
        }
        if x.saturating_sub(1) < self.explorer_edge() || y.saturating_sub(1) < self.doc_top() {
            // Over the explorer (or its rule): scroll its list.
            if matches!(dir, WheelDir::Up | WheelDir::Down) {
                let height = self.explorer_height();
                if let Some(e) = self.explorer.as_mut() {
                    e.wheel(
                        if dir == WheelDir::Down {
                            WHEEL_ROWS
                        } else {
                            -WHEEL_ROWS
                        },
                        height,
                    );
                }
            }
            return Outcome::Paint;
        }
        // The numbered links would scroll away.
        if self.mode == Mode::Hints {
            self.mode = Mode::Normal;
        }
        if matches!(dir, WheelDir::Left | WheelDir::Right) {
            let i = self.top + y.saturating_sub(1 + self.doc_top());
            let delta = if dir == WheelDir::Right {
                WHEEL_HSTEP as isize
            } else {
                -(WHEEL_HSTEP as isize)
            };
            if !self.wrap && self.lines.get(i).is_some_and(|l| l.scroll_from.is_some()) {
                self.hscroll_block(i, delta);
            }
            return Outcome::Paint;
        }
        let top = self.top as isize;
        self.scroll_to(if dir == WheelDir::Down {
            top + WHEEL_ROWS
        } else {
            top - WHEEL_ROWS
        })
    }

    fn key(&mut self, name: &str, ctrl: bool, alt: bool, now: Instant) -> Outcome {
        // While a command runs, Esc and Ctrl-C stop it and nothing else acts.
        if self.command.running.is_some() {
            if name == "escape" || (ctrl && name == "c") {
                return self.stop_command(now);
            }
            return Outcome::Ignore;
        }
        if ctrl && name == "c" {
            return Outcome::Quit;
        }
        match self.mode {
            Mode::Finder => return self.finder_key(name, ctrl, alt),
            Mode::Command => return self.command_key(name, ctrl, alt, now),
            Mode::Output => {
                self.command.output = None;
                self.mode = Mode::Normal;
                return Outcome::Paint;
            }
            Mode::Help => {
                self.mode = Mode::Normal;
                return Outcome::Paint;
            }
            Mode::Search => return self.search_key(name, ctrl, alt, now),
            Mode::Goto => return self.goto_key(name, ctrl, alt, now),
            Mode::Outline => return self.outline_key(name),
            Mode::Hints => return self.hint_key(name, ctrl, alt, now),
            Mode::Normal => {}
        }
        // Ctrl-F and Ctrl-B page as in Vim: they act as PgDn and PgUp.
        if ctrl && !alt {
            match name {
                "f" => return self.key("pgdn", false, false, now),
                "b" => return self.key("pgup", false, false, now),
                _ => {}
            }
        }
        // A remapped key acts as the key it stands for, but not with Ctrl or Alt.
        let remapped = if alt || ctrl {
            None
        } else {
            self.keys.get(name).cloned()
        };
        let name = remapped.as_deref().unwrap_or(name);
        let digit = !alt && !ctrl && name.len() == 1 && name.as_bytes()[0].is_ascii_digit();
        if !self.number_typed.is_empty() && !digit {
            // A partly typed number: Esc cancels only the number; any other key cancels it and
            // then acts, except `e`, which never starts the editor from a half-typed number.
            self.number_typed.clear();
            if name == "escape" || name == "e" {
                return Outcome::Paint;
            }
        }
        if digit {
            return self.number_key(name.chars().next().unwrap_or('0'), now);
        }
        // Alt and Ctrl plus a letter are not the plain letter (Ctrl-Q must not quit).
        if alt || ctrl {
            return Outcome::Ignore;
        }
        if let Some(outcome) = self.browse_key(name, now) {
            return outcome;
        }
        let top = self.top as isize;
        let h = self.body_height() as isize;
        match name {
            "q" => Outcome::Quit,
            "escape" => {
                // The content search goes first: its list was narrowed last, and the document's
                // search with it.
                if self
                    .explorer
                    .as_ref()
                    .is_some_and(|e| e.grep_query().is_some())
                {
                    return self.end_grep(now);
                }
                if self.selection.is_some() || self.search.is_some() {
                    self.clear_selection();
                    self.clear_search();
                    return Outcome::Paint;
                }
                // Leaving `c` / `d` comes before the markers: in `d` they are the mode's own.
                if self.explorer.as_ref().is_some_and(|e| e.showing_changes()) {
                    return self.show_every_file(now);
                }
                if self.changes.is_some() {
                    self.clear_changes();
                    return Outcome::Paint;
                }
                // Esc only dismisses; with nothing left to dismiss it says how to quit instead.
                self.say(ESC_HINT, now)
            }
            "j" | "down" => self.scroll_to(top + 1),
            "k" | "up" => self.scroll_to(top - 1),
            "J" => self.scroll_to(top + h / 2),
            "K" => self.scroll_to(top - h / 2),
            " " | "pgdn" => self.scroll_to(top + h),
            "pgup" => self.scroll_to(top - h),
            "g" | "home" => self.scroll_to(0),
            "G" | "end" => self.scroll_to(self.max_top() as isize),
            ":" => {
                self.goto.clear();
                self.set_mode(Mode::Goto);
                Outcome::Paint
            }
            "L" => self.toggle_numbers(now),
            "?" => {
                self.set_mode(Mode::Help);
                Outcome::Paint
            }
            "F" => self.toggle_follow(now),
            "z" => self.toggle_jump(now),
            // The mouse's back button (mouse4) steps down the file, forward (mouse5) up.
            "}" | "back" => self.step_change(true, now),
            "{" | "forward" => self.step_change(false, now),
            "r" => Outcome::Reload,
            "e" => {
                // Shown as git has it: the editor would open the copy on disk (or make a new file)
                // behind the one shown.
                let committed = self.path.as_ref().and_then(|p| self.committed_copy(p));
                match committed {
                    Some(file) if file.deleted => {
                        return self.say("deleted: shown as committed, read-only", now);
                    }
                    Some(_) => return self.say("shown as committed: read-only", now),
                    None => {}
                }
                Outcome::Edit
            }
            "C" => self.copy_all(now),
            "/" => {
                self.git.search_target = git::SearchTarget::Document;
                self.set_mode(Mode::Search);
                self.prompt.clear();
                Outcome::Paint
            }
            "n" => self.step(true, now),
            "N" => self.step(false, now),
            "O" => self.open_outline(now),
            "o" => self.say("o finds a file when browsing a folder (scribe DIR)", now),
            "p" => self.say("p finds a project when browsing a folder (scribe DIR)", now),
            "[" => self.jump_heading(false, now),
            "]" => self.jump_heading(true, now),
            "f" => self.open_hints(now),
            "w" => self.toggle_wrap(now),
            "h" | "left" => self.hscroll_key(-(HSTEP as isize), now),
            "l" | "right" => self.hscroll_key(HSTEP as isize, now),
            "m" => self.toggle_meta(now),
            "!" => self.open_command(),
            "a" => self.say(
                "a lists every file when browsing a folder (scribe DIR)",
                now,
            ),
            "c" => self.say(
                "c lists changed files when browsing a folder (scribe DIR)",
                now,
            ),
            "d" => self.say(
                "d marks changes against git when browsing a folder (scribe DIR)",
                now,
            ),
            "b" => self.say(
                "b picks commits for d to show when browsing a folder (scribe DIR)",
                now,
            ),
            "s" => self.say(
                "s searches file contents when browsing a folder (scribe DIR)",
                now,
            ),
            _ => Outcome::Ignore,
        }
    }

    fn say(&mut self, text: &str, now: Instant) -> Outcome {
        self.notify(text, NOTE_MS, now);
        Outcome::Paint
    }

    // ---- line numbers and `:N` ----

    fn toggle_numbers(&mut self, now: Instant) -> Outcome {
        let was_on = self
            .numbers_choice
            .unwrap_or_else(|| git::is_bare_code(&self.doc));
        let on = !was_on;
        self.numbers_choice = Some(on);
        self.clear_selection();
        self.relayout(None);
        if on && self.number_cols == 0 {
            return self.say("line numbers on, hidden: the pane is too narrow", now);
        }
        self.say(
            if on {
                "line numbers on"
            } else {
                "line numbers off"
            },
            now,
        )
    }

    fn goto_key(&mut self, name: &str, ctrl: bool, alt: bool, now: Instant) -> Outcome {
        match name {
            "escape" => {
                self.mode = Mode::Normal;
                Outcome::Paint
            }
            "enter" => {
                self.mode = Mode::Normal;
                self.go_to_typed_line(now)
            }
            "backspace" => {
                self.goto.pop();
                Outcome::Paint
            }
            _ if ctrl || alt => Outcome::Ignore,
            _ if name.len() == 1
                && name.as_bytes()[0].is_ascii_digit()
                && self.goto.len() < MAX_GOTO_DIGITS =>
            {
                self.goto.push_str(name);
                Outcome::Paint
            }
            _ => Outcome::Ignore,
        }
    }

    /// Put the typed source line at the top of the screen; past the end, go to the last line.
    fn go_to_typed_line(&mut self, now: Instant) -> Outcome {
        if self.goto.is_empty() {
            return Outcome::Paint;
        }
        let line = match self.goto.parse::<usize>() {
            Ok(line) => line,
            Err(e) => return self.say(&format!("not a line number: {e}"), now),
        };
        let last = line_count(&self.source).max(1);
        self.set_top(row_of_line(&self.lines, line.min(last)) as isize);
        if line > last {
            return self.say(&format!("line {line} is past the end: went to {last}"), now);
        }
        self.say(&format!("line {}", line.max(1)), now)
    }

    // ---- mouse: wheel, selection and copying ----

    /// The document position under a screen cell (0-based), clamped to the document; None below
    /// its end unless `clamp`.
    fn pos_at(&self, row: usize, col: usize, clamp: bool) -> Option<Pos> {
        let r = row.min(self.body_height() - 1);
        let mut i = self.top + r;
        if i >= self.lines.len() {
            if !clamp || self.lines.is_empty() {
                return None;
            }
            i = self.lines.len() - 1;
        }
        Some(Pos {
            line: i,
            col: self.doc_col(i, col),
        })
    }

    /// A screen column as a column of the line's full text (no-wrap rows are scrolled).
    fn doc_col(&self, i: usize, col: usize) -> usize {
        match self.lines[i].scroll_from {
            Some(from) if !self.wrap && col >= from => col + self.offset_of(i),
            _ => col,
        }
    }

    fn mouse(
        &mut self,
        action: MouseAction,
        button: u8,
        x: usize,
        y: usize,
        now: Instant,
    ) -> Outcome {
        if button != 0 {
            return Outcome::Ignore;
        }
        let (row, screen_col) = (y.saturating_sub(1), x.saturating_sub(1));
        // A release always ends a drag, in any mode.
        if action == MouseAction::Release {
            self.resizing = false;
            return self.release(now);
        }
        if self.mode == Mode::Finder && action == MouseAction::Press {
            return self.finder_click(screen_col, row, now);
        }
        if self.mode != Mode::Normal {
            return Outcome::Ignore;
        }
        // The explorer's border. A press starts over: the last release may have been lost.
        if action == MouseAction::Press {
            self.resizing = self.on_explorer_border(row, screen_col);
        }
        if self.resizing {
            return match action {
                MouseAction::Drag => self.drag_border(screen_col, now),
                _ => Outcome::Ignore,
            };
        }
        // The document's pane: the explorer (browse mode) is to its left, or above it. A drag
        // from the document up over a stacked explorer goes on selecting, scrolling up.
        let doc_top = self.doc_top();
        let over_explorer = screen_col < self.explorer_edge() || row < doc_top;
        if over_explorer && action == MouseAction::Press {
            if self.dragging {
                return Outcome::Ignore;
            }
            return self.explorer_click(row, screen_col);
        }
        if screen_col < self.explorer_edge() {
            return Outcome::Ignore;
        }
        let row = row.saturating_sub(doc_top);
        // Over the number column counts as the row's first cell.
        let col = screen_col.saturating_sub(self.pane_left());
        if action == MouseAction::Press && self.explorer.is_some() {
            self.explorer_focused = false;
        }
        self.last_pointer = (row, col);
        if action == MouseAction::Press {
            // The status bar.
            if row >= self.body_height() {
                return Outcome::Ignore;
            }
            let Some(pos) = self.pos_at(row, col, false) else {
                self.clear_selection();
                return Outcome::Paint;
            };
            let repeat = self.last_click.filter(|c| {
                now.duration_since(c.at) < MULTI_CLICK
                    && c.line == pos.line
                    && c.col.abs_diff(pos.col) <= 1
            });
            let count = repeat.map(|c| (c.count % 3) + 1).unwrap_or(1);
            self.last_click = Some(Click {
                at: now,
                line: pos.line,
                col: pos.col,
                count,
            });
            self.click_source = exact_lines(&self.lines)[pos.line];
            self.selection = Some(Selection {
                anchor: pos,
                head: pos,
            });
            self.dragged = false;
            let line = &self.lines[pos.line];
            if count == 2 {
                if let Some((s, e)) = word_at(&to_cells(&line.segs), pos.col) {
                    self.selection = Some(Selection {
                        anchor: Pos {
                            line: pos.line,
                            col: s,
                        },
                        head: Pos {
                            line: pos.line,
                            col: e - 1,
                        },
                    });
                    self.dragged = true;
                }
            } else if count == 3 && line.width > MARGIN {
                self.selection = Some(Selection {
                    anchor: Pos {
                        line: pos.line,
                        col: MARGIN,
                    },
                    head: Pos {
                        line: pos.line,
                        col: line.width - 1,
                    },
                });
                self.dragged = true;
            }
            self.dragging = true;
            return Outcome::Paint;
        }
        if !self.dragging || self.selection.is_none() {
            return Outcome::Ignore;
        }
        self.extend_to(row, col);
        // Past the top or bottom edge: keep scrolling while the pointer stays there.
        let dir: isize = if row == 0 && self.top > 0 {
            -1
        } else if row >= self.body_height() {
            1
        } else {
            0
        };
        match (dir, self.edge) {
            (0, _) => self.edge = None,
            (d, Some((current, _))) if d == current => {}
            (d, _) => {
                self.edge_tick(d, now);
            }
        }
        Outcome::Paint
    }

    /// One row of a drag past the edge; true when it scrolled.
    fn edge_tick(&mut self, dir: isize, now: Instant) -> bool {
        if !self.dragging || self.mode != Mode::Normal {
            self.edge = None;
            return false;
        }
        let was = self.top;
        self.set_top(self.top as isize + dir);
        if self.top == was {
            self.edge = None;
            return false;
        }
        let (row, col) = self.last_pointer;
        self.extend_to(row, col);
        self.edge = Some((dir, now + EDGE_TICK));
        true
    }

    fn extend_to(&mut self, row: usize, col: usize) {
        let Some(sel) = self.selection else { return };
        let Some(pos) = self.pos_at(row, col, true) else {
            return;
        };
        self.selection = Some(Selection {
            anchor: sel.anchor,
            head: pos,
        });
        if pos != sel.anchor {
            self.dragged = true;
        }
    }

    fn release(&mut self, now: Instant) -> Outcome {
        if !self.dragging {
            return Outcome::Ignore;
        }
        self.dragging = false;
        self.edge = None;
        match self.selection {
            Some(sel) if self.dragged && self.mode == Mode::Normal => {
                let text = selection_text(&self.lines, &sel, MARGIN);
                self.copy(text, "", now)
            }
            _ => {
                // A plain click: clear, copy nothing.
                self.clear_selection();
                Outcome::Paint
            }
        }
    }

    fn clear_selection(&mut self) {
        self.selection = None;
        self.dragging = false;
        self.edge = None;
    }

    /// `C`: copy the whole file as it is on disk (the source, not the rendered text).
    fn copy_all(&mut self, now: Instant) -> Outcome {
        if self.source.is_empty() {
            return self.say("nothing to copy", now);
        }
        let source = self.source.clone();
        self.copy(source, "the whole file, ", now)
    }

    /// Ask for `text` on the clipboard and say how much.
    fn copy(&mut self, text: String, what: &str, now: Instant) -> Outcome {
        let message = copied_message(&text);
        let note = if text.is_empty() || what.is_empty() {
            message
        } else {
            format!("copied {what}{}", message.trim_start_matches("copied "))
        };
        self.notify(&note, NOTE_MS, now);
        if text.is_empty() {
            Outcome::Paint
        } else {
            Outcome::Copy(text)
        }
    }

    // ---- search ----

    /// Pasted text goes into the search prompt (its first line) and nowhere else: never keys.
    fn paste(&mut self, text: &str) -> Outcome {
        if self.mode != Mode::Search {
            return Outcome::Ignore;
        }
        let first = text.split('\n').next().unwrap_or("").replace('\t', " ");
        self.prompt.push_str(&sanitise(&first));
        if self.git.search_target == git::SearchTarget::Grep {
            self.schedule_grep(Instant::now());
        }
        Outcome::Paint
    }

    fn search_key(&mut self, name: &str, ctrl: bool, alt: bool, now: Instant) -> Outcome {
        let grep = self.git.search_target == git::SearchTarget::Grep;
        let outcome = self.prompt_key(name, ctrl, alt, grep, now);
        // Any edit of a content search's text searches again once typing pauses.
        let edited = matches!(name, "backspace")
            || (ctrl && name == "u")
            || (!ctrl && !alt && name.chars().count() == 1);
        if grep && self.mode == Mode::Search && edited {
            self.schedule_grep(now);
        }
        outcome
    }

    fn prompt_key(
        &mut self,
        name: &str,
        ctrl: bool,
        alt: bool,
        grep: bool,
        now: Instant,
    ) -> Outcome {
        match name {
            "escape" => {
                // In a content search the files found so far stay listed (Esc again ends it).
                self.git.grep_due = None;
                self.mode = Mode::Normal;
                Outcome::Paint
            }
            "enter" if grep => {
                self.mode = Mode::Normal;
                self.submit_grep(now)
            }
            "enter" => {
                self.mode = Mode::Normal;
                let query = self.prompt.clone();
                if query.is_empty() {
                    self.clear_search();
                    return Outcome::Paint;
                }
                self.set_matches(&query, true);
                if self.search.as_ref().is_some_and(|s| s.matches.is_empty()) {
                    self.clear_search();
                    return self.say(&match_status(&query, 0, 0), now);
                }
                self.reveal()
            }
            "backspace" => {
                self.prompt.pop();
                Outcome::Paint
            }
            "u" if ctrl => {
                self.prompt.clear();
                Outcome::Paint
            }
            _ if ctrl || alt || name.chars().count() != 1 => Outcome::Ignore,
            _ => {
                self.prompt.push_str(name);
                Outcome::Paint
            }
        }
    }

    /// (Re)compute the matches; `fresh` picks the first match from the top of the screen.
    fn set_matches(&mut self, query: &str, fresh: bool) {
        let matches = find_matches(&self.lines, query);
        let mut by_line: HashMap<usize, Vec<usize>> = HashMap::new();
        for (i, m) in matches.iter().enumerate() {
            by_line.entry(m.line).or_default().push(i);
        }
        let mut current = first_from(&matches, self.top).unwrap_or(0);
        if !fresh
            && let Some(old) = &self.search
            && let Some(prev) = matches.get(old.current)
            && prev.line >= self.top
            && prev.line < self.top + self.body_height()
        {
            // After a layout, the same ordinal if it still exists and is on screen.
            current = old.current;
        }
        // A partly typed number is kept only while the labels keep their width.
        let old_count = self.search.as_ref().map(|s| s.matches.len()).unwrap_or(0);
        if label_width(matches.len()) != label_width(old_count)
            || self.number_typed.len() >= label_width(matches.len())
        {
            self.number_typed.clear();
        }
        self.search = Some(Search {
            query: query.to_string(),
            matches,
            by_line,
            current,
        });
    }

    fn clear_search(&mut self) {
        self.search = None;
        self.number_typed.clear();
    }

    /// A digit in normal mode: type a search-result number; the jump happens on its last digit.
    fn number_key(&mut self, digit: char, now: Instant) -> Outcome {
        let Some(count) = self
            .search
            .as_ref()
            .map(|s| s.matches.len())
            .filter(|&n| n > 0)
        else {
            return Outcome::Ignore;
        };
        match feed_digit(&self.number_typed, digit, count) {
            DigitResult::Ignored => {
                self.number_typed.clear();
                self.say("use n / N to step", now)
            }
            DigitResult::Pending(typed) => {
                self.number_typed = typed;
                Outcome::Paint
            }
            DigitResult::Missing(typed) => {
                self.number_typed.clear();
                self.say(&missing_message(&typed, count), now)
            }
            DigitResult::Jump(index) => {
                self.number_typed.clear();
                if let Some(s) = self.search.as_mut() {
                    s.current = index;
                }
                self.reveal()
            }
        }
    }

    fn step(&mut self, forward: bool, now: Instant) -> Outcome {
        let Some(s) = self.search.as_ref() else {
            return self.say("no search: press / to search", now);
        };
        let n = s.matches.len();
        if n == 0 {
            let message = match_status(&s.query, 0, 0);
            return self.say(&message, now);
        }
        let old = s.current;
        let next = if forward {
            (old + 1) % n
        } else {
            (old + n - 1) % n
        };
        if let Some(s) = self.search.as_mut() {
            s.current = next;
        }
        self.reveal();
        if n > 1 && forward && next < old {
            return self.say("search wrapped to the top", now);
        }
        if n > 1 && !forward && next > old {
            return self.say("search wrapped to the bottom", now);
        }
        Outcome::Paint
    }

    /// Scroll the current match into view, vertically and (in no-wrap mode) sideways.
    fn reveal(&mut self) -> Outcome {
        let Some(m) = self
            .search
            .as_ref()
            .and_then(|s| s.matches.get(s.current))
            .copied()
        else {
            return Outcome::Paint;
        };
        self.reveal_line(m.line);
        if let Some(from) = self.lines[m.line].scroll_from.filter(|_| !self.wrap) {
            let off = self.offset_of(m.line);
            let avail = scroll_width(from, self.pane_cols(), MARGIN);
            if m.start < from + off || m.end > from + off + avail {
                let max = self
                    .block_overflow
                    .get(&self.lines[m.line].block)
                    .copied()
                    .unwrap_or(0);
                let key = self.block_key(m.line);
                self.hoff
                    .insert(key, max.min(m.start.saturating_sub(from + 4)));
            }
        }
        Outcome::Paint
    }

    // ---- outline and headings ----

    fn open_outline(&mut self, now: Instant) -> Outcome {
        let items = headings(&self.lines);
        if items.is_empty() {
            return self.say("no headings in this document", now);
        }
        let sel = current_heading(&items, self.reading_top()).unwrap_or(0);
        self.outline = Some(OutlineBox {
            items,
            sel,
            scroll: 0,
        });
        self.set_mode(Mode::Outline);
        Outcome::Paint
    }

    fn outline_key(&mut self, name: &str) -> Outcome {
        let page = self.body_height().saturating_sub(4).max(1);
        let Some(o) = self.outline.as_mut() else {
            self.mode = Mode::Normal;
            return Outcome::Paint;
        };
        let last = o.items.len() - 1;
        match name {
            "j" | "down" => o.sel = (o.sel + 1).min(last),
            "k" | "up" => o.sel = o.sel.saturating_sub(1),
            "pgdn" | " " | "d" => o.sel = (o.sel + page).min(last),
            "pgup" | "b" | "u" => o.sel = o.sel.saturating_sub(page),
            "g" | "home" => o.sel = 0,
            "G" | "end" => o.sel = last,
            "enter" => {
                let line = o.items[o.sel].line;
                self.mode = Mode::Normal;
                return self.scroll_to(line as isize);
            }
            "escape" | "o" | "q" => self.mode = Mode::Normal,
            _ => return Outcome::Ignore,
        }
        // Scroll the list only as far as keeps the selection in view.
        let visible = o.items.len().min(page).max(1);
        if o.sel < o.scroll {
            o.scroll = o.sel;
        }
        if o.sel >= o.scroll + visible {
            o.scroll = o.sel + 1 - visible;
        }
        Outcome::Paint
    }

    /// The first non-blank line on screen: a heading below only blank lines counts as at the top.
    fn reading_top(&self) -> usize {
        let mut i = self.top;
        while i + 1 < self.lines.len()
            && self.lines[i].kind == LineKind::Blank
            && i + 1 < self.top + self.body_height()
        {
            i += 1;
        }
        i
    }

    fn jump_heading(&mut self, forward: bool, now: Instant) -> Outcome {
        let hs = headings(&self.lines);
        if hs.is_empty() {
            return self.say("no headings in this document", now);
        }
        let at = self.reading_top();
        let target = if forward {
            next_heading(&hs, at)
        } else {
            prev_heading(&hs, at)
        };
        match target {
            Some(h) if !(forward && self.top >= self.max_top()) => self.scroll_to(h.line as isize),
            _ => self.say(
                if forward {
                    "no next heading"
                } else {
                    "no previous heading"
                },
                now,
            ),
        }
    }

    // ---- link hints ----

    fn open_hints(&mut self, now: Instant) -> Outcome {
        let hints = self.hints_on_screen();
        if hints.is_empty() {
            return self.say("no links on screen", now);
        }
        self.hints = hints;
        self.hint_typed.clear();
        self.hints_for = self.view_key();
        self.set_mode(Mode::Hints);
        Outcome::Paint
    }

    /// What the hint numbers depend on: the top row, the layout, and the sideways offsets.
    fn view_key(&self) -> String {
        let mut offsets: Vec<_> = self.hoff.iter().collect();
        offsets.sort();
        format!("{}|{}|{}|{offsets:?}", self.top, self.layout_gen, self.wrap)
    }

    /// Hint mode only: if the view changed since the links were numbered, number the links now
    /// on screen, or close hint mode when there are none; a partly typed number goes if the
    /// numbers changed. So a number never opens a link that is not on screen.
    fn sync_hints(&mut self) {
        if self.mode != Mode::Hints {
            return;
        }
        let key = self.view_key();
        if key == self.hints_for {
            return;
        }
        let was: Vec<(String, Arc<str>)> = self
            .hints
            .iter()
            .map(|h| (h.label.clone(), h.url.clone()))
            .collect();
        self.hints = self.hints_on_screen();
        self.hints_for = key;
        if self.hints.is_empty() {
            self.mode = Mode::Normal;
            self.hint_typed.clear();
            return;
        }
        let now: Vec<(String, Arc<str>)> = self
            .hints
            .iter()
            .map(|h| (h.label.clone(), h.url.clone()))
            .collect();
        if now != was || self.hint_typed.len() >= self.hints[0].label.len() {
            self.hint_typed.clear();
        }
    }

    fn hints_on_screen(&self) -> Vec<Hint> {
        assign_hints(&self.lines, self.top, self.body_height(), |i, start| {
            self.cell_visible(i, start)
        })
    }

    fn hint_key(&mut self, name: &str, ctrl: bool, alt: bool, now: Instant) -> Outcome {
        self.sync_hints();
        if self.mode != Mode::Hints {
            return Outcome::Paint;
        }
        if name == "backspace" && !self.hint_typed.is_empty() {
            self.hint_typed.pop();
            return Outcome::Paint;
        }
        let digit = name.len() == 1 && name.as_bytes()[0].is_ascii_digit() && !ctrl && !alt;
        if !digit {
            self.mode = Mode::Normal;
            return Outcome::Paint;
        }
        self.hint_typed.push_str(name);
        let digits = self.hints[0].label.len();
        if self.hint_typed.len() < digits {
            return Outcome::Paint;
        }
        self.mode = Mode::Normal;
        let typed = std::mem::take(&mut self.hint_typed);
        let Some(url) = self
            .hints
            .iter()
            .find(|h| h.label == typed)
            .map(|h| h.url.clone())
        else {
            return self.say(&format!("no link {typed}"), now);
        };
        self.open_link(&url, now)
    }

    fn open_link(&mut self, url: &str, now: Instant) -> Outcome {
        match resolve_target(url, &self.link_base) {
            Target::Anchor(id) => {
                let hs = headings(&self.lines);
                let ids = anchor_ids(&hs);
                match ids.iter().position(|a| *a == id.to_lowercase()) {
                    Some(k) => self.scroll_to(hs[k].line as isize),
                    None => self.say(&format!("no heading for #{id}"), now),
                }
            }
            Target::Refused { target, reason } => {
                self.notify(&format!("not opened ({reason}): {target}"), 4000, now);
                Outcome::Paint
            }
            Target::Open(target) => {
                self.notify(
                    &format!("opening {}", describe_target(&target)),
                    NOTE_MS,
                    now,
                );
                Outcome::Open(target)
            }
        }
    }

    // ---- no-wrap mode ----

    fn toggle_wrap(&mut self, now: Instant) -> Outcome {
        self.wrap = !self.wrap;
        self.clear_selection();
        self.relayout(None);
        if self.wrap {
            return self.say("wrap on", now);
        }
        let wide = self.block_overflow.values().filter(|&&v| v > 0).count();
        self.say(
            if wide > 0 {
                "no-wrap: h / l scroll a wide block sideways"
            } else {
                "no-wrap (every block fits the pane)"
            },
            now,
        )
    }

    /// The key a block's sideways offset is kept under: it survives a layout.
    fn block_key(&self, i: usize) -> String {
        let line = &self.lines[i];
        match line.source {
            Some(source) => format!("{}:{:?}", source.start, line.kind),
            None => format!("b{:?}:{:?}", line.block, line.kind),
        }
    }

    fn compute_overflow(&mut self) {
        self.block_overflow.clear();
        if self.wrap {
            return;
        }
        for l in &self.lines {
            if l.scroll_from.is_none() {
                continue;
            }
            let o = row_overflow(l, self.pane_cols(), MARGIN);
            let entry = self.block_overflow.entry(l.block).or_insert(0);
            *entry = (*entry).max(o);
        }
    }

    fn offset_of(&self, i: usize) -> usize {
        let max = self
            .block_overflow
            .get(&self.lines[i].block)
            .copied()
            .unwrap_or(0);
        max.min(self.hoff.get(&self.block_key(i)).copied().unwrap_or(0))
    }

    fn cell_visible(&self, i: usize, col: usize) -> bool {
        let Some(from) = self.lines[i]
            .scroll_from
            .filter(|&f| !self.wrap && col >= f)
        else {
            return col < self.pane_cols();
        };
        let off = self.offset_of(i);
        let avail = scroll_width(from, self.pane_cols(), MARGIN);
        col >= from + off && col < from + off + avail
    }

    /// `h` / `l`: scroll the topmost block on screen that is wider than the pane.
    fn hscroll_key(&mut self, delta: isize, now: Instant) -> Outcome {
        if self.wrap {
            return self.say("sideways scrolling needs no-wrap mode: press w", now);
        }
        let end = (self.top + self.body_height()).min(self.lines.len());
        let wide = (self.top..end).find(|&i| {
            let line = &self.lines[i];
            line.scroll_from.is_some()
                && self.block_overflow.get(&line.block).copied().unwrap_or(0) > 0
        });
        match wide {
            Some(i) => {
                self.hscroll_block(i, delta);
                Outcome::Paint
            }
            None => self.say("no wide code block or table on screen", now),
        }
    }

    /// Whether a wide block on screen is scrolled right (← then scrolls it rather than leaving).
    pub(super) fn scrolled_sideways(&self) -> bool {
        if self.wrap {
            return false;
        }
        let end = (self.top + self.body_height()).min(self.lines.len());
        (self.top..end).any(|i| self.lines[i].scroll_from.is_some() && self.offset_of(i) > 0)
    }

    fn hscroll_block(&mut self, i: usize, delta: isize) {
        let max = self
            .block_overflow
            .get(&self.lines[i].block)
            .copied()
            .unwrap_or(0);
        if max == 0 {
            return;
        }
        let next = (self.offset_of(i) as isize + delta).clamp(0, max as isize) as usize;
        let key = self.block_key(i);
        self.hoff.insert(key, next);
    }

    // ---- drawing ----

    /// Row `i` as drawn, with every overlay the state calls for.
    fn row(&self, i: usize, flashing: bool) -> Vec<Segment> {
        let line = &self.lines[i];
        let mut marks: Vec<Mark> = Vec::new();
        let current = self
            .change_current
            .and_then(|c| self.marks.as_ref()?.targets.get(c).copied());
        let on_current = current.is_some_and(|t| i >= t.first && i <= t.last);
        // Under the search and selection, so those stay readable during the flash.
        if flashing
            && self.flash_marks.as_ref().and_then(|m| m.rows.get(&i)) == Some(&MarkKind::Change)
            && line.width > 0
        {
            marks.push(Mark {
                start: 0,
                end: line.width,
                style: theme::CHANGE_FLASH,
            });
        }
        if on_current && line.width > 0 {
            marks.push(Mark {
                start: 0,
                end: line.width,
                style: self.current_change.clone(),
            });
        }
        let on_line: Vec<usize> = self
            .search
            .as_ref()
            .and_then(|s| s.by_line.get(&i).cloned())
            .unwrap_or_default();
        if let Some(s) = &self.search {
            for &mi in &on_line {
                let m = s.matches[mi];
                let style = if mi == s.current {
                    theme::SEARCH_CURRENT
                } else {
                    theme::SEARCH_MATCH
                };
                marks.push(Mark {
                    start: m.start,
                    end: m.end,
                    style,
                });
            }
        }
        let selected = self.selection.as_ref().and_then(|sel| line_range(sel, i));
        if let Some((start, end)) = selected {
            let end = end.min(line.width);
            if end > start {
                marks.push(Mark {
                    start,
                    end,
                    style: theme::SELECTION,
                });
            }
        }
        let hints: Vec<(usize, String)> = if self.mode == Mode::Hints {
            self.hints
                .iter()
                .filter(|h| h.line == i)
                .map(|h| (h.start, h.label.clone()))
                .collect()
        } else {
            Vec::new()
        };
        // Link-hint mode hides the numbers: one set at a time.
        let labels: Vec<(usize, String)> = match &self.search {
            Some(s) if self.mode != Mode::Hints => {
                let line_matches: Vec<LineMatch> = on_line
                    .iter()
                    .map(|&mi| LineMatch {
                        index: mi,
                        start: s.matches[mi].start,
                        end: s.matches[mi].end,
                    })
                    .collect();
                place_labels(&line_matches, s.matches.len(), |a, b| {
                    (a..b).all(|c| self.cell_visible(i, c))
                })
                .into_iter()
                .map(|p| (p.start, p.label))
                .collect()
            }
            _ => Vec::new(),
        };
        let kind = self.marks.as_ref().and_then(|m| m.rows.get(&i)).copied();
        // `d`'s added and removed rows, when the terminal gave a background to tint.
        let side = kind.and_then(|k| {
            let tints = self.diff_tints.as_ref()?;
            match k {
                MarkKind::Added => Some(&tints.added),
                MarkKind::Removed => Some(&tints.removed),
                _ => None,
            }
        });
        let gutter = kind.map(|kind| {
            if let Some(side) = side {
                return (mark_glyph(kind), side.gutter.clone());
            }
            let base = if mark_is_addition(kind) {
                theme::CHANGE_MARK
            } else {
                theme::DELETE_MARK
            };
            (
                mark_glyph(kind),
                Style {
                    bold: on_current,
                    ..base
                },
            )
        });
        let fill = side.map(|s| (s.row.clone(), self.pane_cols()));
        let hscroll = (!self.wrap && line.scroll_from.is_some()).then(|| HScroll {
            offset: self.offset_of(i),
            cols: self.pane_cols(),
            margin: MARGIN,
        });
        let options = RowOptions {
            gutter,
            fill,
            marks,
            hints,
            hint_style: theme::HINT,
            labels,
            label_style: theme::MATCH_LABEL,
            label_selected_style: theme::MATCH_LABEL_SELECTED,
            selected,
            hscroll,
            scroll_mark_style: theme::SCROLL_MARK,
        };
        render_row(line, &options)
    }

    pub fn frame(&mut self, now: Instant) -> Frame {
        let h = self.body_height();
        let flashing = self.flash_until.is_some_and(|until| until > now);
        let end = (self.top + h).min(self.lines.len());
        let mut body: Vec<Vec<Segment>> = (self.top..end).map(|i| self.row(i, flashing)).collect();
        if self.mode == Mode::Outline
            && let Some(o) = &self.outline
        {
            draw_box(
                &mut body,
                &outline_rows(o, self.pane_cols(), h),
                self.pane_cols(),
                h,
            );
        }
        // The help sits in the document's pane, the explorer in view, unless it is too wide for it.
        let help = (self.mode == Mode::Help).then(help_rows);
        let help_fits = help.as_ref().is_some_and(|rows| {
            rows.iter().map(|r| segments_width(r)).max().unwrap_or(0) + 2 <= self.pane_cols()
        });
        if let Some(rows) = help.as_ref().filter(|_| help_fits) {
            draw_box(&mut body, rows, self.pane_cols(), h);
        }
        self.prefix_numbers(&mut body);
        self.prefix_explorer(&mut body, h);
        // Over the whole body from here: the explorer may be stacked above the document.
        let screen = self.screen_rows();
        if let Some(rows) = help.as_ref().filter(|_| !help_fits) {
            draw_box(&mut body, rows, self.cols, screen);
        }
        if self.mode == Mode::Output
            && let Some((title, lines)) = &self.command.output
        {
            draw_box(
                &mut body,
                &output_rows(title, lines, screen),
                self.cols,
                screen,
            );
        }
        if self.mode == Mode::Finder && self.finder.is_some() {
            self.draw_finder(&mut body);
        }
        let status = self.status_bar(now);
        let status = match &self.status_surface {
            Some(surface) => on_surface(status, surface),
            None => status,
        };
        Frame { body, status }
    }

    /// The number column before each body row; blank past the document's end.
    fn prefix_numbers(&self, body: &mut [Vec<Segment>]) {
        if self.number_cols == 0 {
            return;
        }
        for (r, row) in body.iter_mut().enumerate() {
            let i = self.top + r;
            let cell = if i < self.lines.len() {
                let number = self.row_numbers.get(i).copied().flatten();
                seg(gutter_text(number, self.number_cols), &theme::LINE_NUMBER)
            } else {
                seg(" ".repeat(self.number_cols), &Style::PLAIN)
            };
            row.insert(0, cell);
        }
    }

    fn status_bar(&self, now: Instant) -> Vec<Segment> {
        let cols = self.cols;
        if self.mode == Mode::Goto {
            let text = format!(":{}", self.goto);
            let rest = cols.saturating_sub(text_width(&text) + 1);
            return vec![
                seg(text, &theme::STATUS_KEY),
                seg(" ", &Style::PLAIN),
                seg(" ".repeat(rest), &theme::STATUS_BAR),
            ];
        }
        if self.mode == Mode::Search {
            // The end of a long query (where the typing happens) stays on screen; the plain cell
            // is the cursor.
            let label = match self.git.search_target {
                git::SearchTarget::Grep => "grep: ",
                git::SearchTarget::Document => "/",
            };
            let text = format!(
                "{label}{}",
                fit_tail(&self.prompt, cols.saturating_sub(label.len() + 1))
            );
            let rest = cols.saturating_sub(text_width(&text) + 1);
            return vec![
                seg(text, &theme::STATUS_KEY),
                seg(" ", &Style::PLAIN),
                seg(" ".repeat(rest), &theme::STATUS_BAR),
            ];
        }
        let max_top = self.max_top();
        let pct = if max_top == 0 {
            100
        } else {
            ((self.top as f64 / max_top as f64) * 100.0).round() as usize
        };
        if self.mode == Mode::Command {
            return self.command_status_bar();
        }
        let name = format!(" {} ", one_line(&self.shown_name()));
        let follow = match self.follow {
            Follow::On => " FOLLOW ",
            Follow::Paused => " follow paused ",
            Follow::Off => "",
        };
        let view = modes::tag(self.view(), self.git.span.label.as_deref());
        let jump = if self.jump { " JUMP " } else { "" };
        let nowrap = if self.wrap { "" } else { " NOWRAP " };
        let found = match &self.search {
            Some(s) => {
                let status = if s.matches.is_empty() {
                    "no matches".to_string()
                } else {
                    match_status(&s.query, s.matches.len(), s.current)
                };
                let too_many = numbering_status(s.matches.len());
                let too_many = if too_many.is_empty() {
                    String::new()
                } else {
                    format!(", {too_many}")
                };
                format!(" /{} {status}{too_many} ", fit_text(&s.query, 20))
            }
            None => String::new(),
        };
        let right = format!(" {pct}%  ?:help  q:quit ");
        let fixed = [
            name.as_str(),
            view.as_str(),
            follow,
            jump,
            nowrap,
            found.as_str(),
            right.as_str(),
        ]
        .iter()
        .map(|t| text_width(t))
        .sum::<usize>();
        let mut note = match &self.note {
            Some(n) if n.until > now => match &n.text {
                NoteText::Plain(text) => text.clone(),
                NoteText::Change(change) => {
                    // In `d` the save's own rows (gone with the flash), else the markers.
                    let marks = if self.git.head_marks {
                        &self.flash_marks
                    } else {
                        &self.marks
                    };
                    let place = match marks {
                        Some(m) if change.summary.is_some() => {
                            where_of(&m.targets, self.top, self.body_height())
                        }
                        _ => "",
                    };
                    let worded = ChangeNote {
                        place,
                        ..change.clone()
                    };
                    change_status(&worded, cols.saturating_sub(fixed + 2))
                }
            },
            _ => String::new(),
        };
        if self.mode == Mode::Hints {
            note = hint_prompt(hint_count(&self.hints), &self.hint_typed);
        } else if let Some(s) = self
            .search
            .as_ref()
            .filter(|_| !self.number_typed.is_empty())
        {
            note = typing_prompt(&self.number_typed, s.matches.len());
        }
        // Notes quote link targets and anchors from the document: nothing in them reaches the
        // terminal raw.
        let note = one_line(&note);
        let msg = if note.is_empty() {
            String::new()
        } else {
            format!(" {note} ")
        };
        let gap = cols.saturating_sub(fixed + text_width(&msg));
        // Past the width the painter cuts the row by cells, never inside a character.
        vec![
            seg(name, &theme::STATUS_KEY),
            seg(view, &theme::STATUS_TAG),
            seg(follow, &theme::STATUS_KEY),
            seg(jump, &theme::STATUS_KEY),
            seg(nowrap, &theme::STATUS_KEY),
            seg(found, &theme::STATUS_KEY),
            seg(msg, &theme::STATUS_BAR),
            seg(" ".repeat(gap), &theme::STATUS_BAR),
            seg(right, &theme::STATUS_BAR),
        ]
    }
}

/// The status bar on its own surface: what was inverted takes it, and a prompt's cursor (the one
/// plain cell) is inverted so it still shows. The tag keeps its colour.
fn on_surface(row: Vec<Segment>, surface: &Style) -> Vec<Segment> {
    row.into_iter()
        .map(|s| {
            let style = if s.style.inverse {
                Style {
                    inverse: false,
                    ..s.style.merge(surface)
                }
            } else if s.style == Style::PLAIN {
                theme::STATUS_BAR
            } else {
                s.style
            };
            seg(s.text, &style)
        })
        .collect()
}

/// The outline box's rows: a title, the headings indented by level (the selected one inverted),
/// scrolled so the selection shows, and a footer.
fn outline_rows(o: &OutlineBox, cols: usize, height: usize) -> Vec<Vec<Segment>> {
    let visible = o.items.len().min(height.saturating_sub(4)).max(1);
    let scroll = o.scroll.min(o.items.len() - visible);
    let title = format!("outline: {}", heading_count(o.items.len()));
    let more = if o.items.len() > visible {
        format!("  {}-{} of {}", scroll + 1, scroll + visible, o.items.len())
    } else {
        String::new()
    };
    let footer = "j/k move  Enter jump  Esc close";
    let labels: Vec<String> = o
        .items
        .iter()
        .map(|h| format!("{}{}", "  ".repeat(usize::from(h.level) - 1), h.text))
        .collect();
    let widest = labels.iter().map(|l| text_width(l)).max().unwrap_or(0);
    let inner = (cols.saturating_sub(2)).min(
        text_width(&format!("{title}{more}"))
            .max(text_width(footer))
            .max(widest)
            + 2,
    );
    let pad = |t: String| {
        let w = text_width(&t);
        format!("{t}{}", " ".repeat(inner.saturating_sub(w)))
    };
    let mut rows = vec![vec![seg(
        pad(fit_text(&format!(" {title}{more}"), inner)),
        &theme::HELP_BOX,
    )]];
    for (k, label) in labels.iter().enumerate().skip(scroll).take(visible) {
        let text = pad(format!(" {}", fit_text(label, inner.saturating_sub(2))));
        let level = usize::from(o.items[k].level);
        let style = if k == o.sel {
            theme::OUTLINE_SELECTED
        } else {
            theme::HEADING
                .get(level - 1)
                .cloned()
                .unwrap_or(Style::PLAIN)
        };
        rows.push(vec![seg(text, &style)]);
    }
    rows.push(vec![seg(
        pad(fit_text(&format!(" {footer}"), inner)),
        &theme::HELP_BOX,
    )]);
    rows
}

/// The help's rows: each group's heading, then its keys, the key column as wide as the widest key.
fn help_rows() -> Vec<Vec<Segment>> {
    let key_w = HELP
        .iter()
        .flat_map(|(_, keys)| keys.iter().map(|(k, _)| text_width(k)))
        .max()
        .unwrap_or(0);
    let mut rows = Vec::new();
    for (title, keys) in HELP {
        rows.push(vec![seg(format!(" {title}"), &theme::HELP_HEADING)]);
        for (k, d) in *keys {
            let pad = " ".repeat(key_w - text_width(k));
            rows.push(vec![seg(format!("  {k}{pad}   {d}  "), &theme::HELP_BOX)]);
        }
    }
    rows
}

/// Draw `rows` in a box centred over the body; the box's rows replace the body rows they cover.
fn draw_box(body: &mut Vec<Vec<Segment>>, rows: &[Vec<Segment>], cols: usize, height: usize) {
    if cols < 4 {
        return;
    }
    let widest = rows.iter().map(|r| segments_width(r)).max().unwrap_or(0);
    let inner_w = (cols - 2).min(widest);
    let w = inner_w + 2;
    let frame = &theme::HELP_BOX;
    let mut boxed: Vec<Vec<Segment>> = vec![vec![seg(format!("╭{}╮", "─".repeat(inner_w)), frame)]];
    for r in rows {
        let mut line = vec![seg("│", frame)];
        let mut used = 0;
        for s in r {
            let fit: String =
                crate::style::text::truncate_segments(std::slice::from_ref(s), inner_w - used)
                    .into_iter()
                    .map(|t| t.text)
                    .collect();
            used += text_width(&fit);
            line.push(seg(fit, &s.style));
        }
        line.push(seg(" ".repeat(inner_w - used), &Style::PLAIN));
        line.push(seg("│", frame));
        boxed.push(line);
    }
    boxed.push(vec![seg(format!("╰{}╯", "─".repeat(inner_w)), frame)]);
    let left = (cols - w) / 2;
    let top_row = height.saturating_sub(boxed.len()) / 2;
    place_box(body, boxed, left, top_row, w);
}

/// Lay `boxed` (rows `width` cells wide) over the body from cell `left` of row `top`; the body
/// grows to reach it.
fn place_box(
    body: &mut Vec<Vec<Segment>>,
    boxed: Vec<Vec<Segment>>,
    left: usize,
    top: usize,
    width: usize,
) {
    for (i, line) in boxed.into_iter().enumerate() {
        let r = top + i;
        while body.len() <= r {
            body.push(Vec::new());
        }
        body[r] = overlay_row(&body[r], &line, left, width);
    }
}

/// `under` with `over` (`width` cells) laid on it from cell `left`: what is either side stays.
fn overlay_row(under: &[Segment], over: &[Segment], left: usize, width: usize) -> Vec<Segment> {
    use crate::style::cells::{slice_cells, to_cells, to_segments};
    let mut cells = to_cells(under);
    // A short row is padded, so the box lands at `left`.
    if cells.len() < left + width {
        let pad = " ".repeat(left + width - cells.len());
        cells.extend(to_cells(&[seg(pad, &Style::PLAIN)]));
    }
    let mut out = slice_cells(&cells, 0, left);
    out.extend(to_cells(over));
    out.extend(slice_cells(&cells, left + width, cells.len()));
    to_segments(&out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::parse_markdown;
    use crate::explorer::status::Pathspec;
    use crate::explorer::test_repo::{temp_repo, test_commit};

    fn viewer(lines: usize) -> Viewer {
        let source: String = (0..lines).map(|i| format!("Paragraph {i}.\n\n")).collect();
        Viewer::new(
            parse_markdown(&source),
            source.clone(),
            "doc.md",
            PathBuf::from("/tmp/doc.md"),
            80,
            24,
            None,
        )
    }

    fn row_text(row: &[Segment]) -> String {
        row.iter().map(|s| s.text.as_str()).collect()
    }

    #[test]
    fn the_status_bar_takes_its_surface_and_keeps_the_tag_and_the_cursor_visible() {
        let surface = Style {
            bg_sgr: Some("48;2;9;9;9".into()),
            ..Style::PLAIN
        };
        let row = on_surface(
            vec![
                seg("name", &theme::STATUS_KEY),
                seg(" DIFF ", &theme::STATUS_TAG),
                seg(" ", &Style::PLAIN),
                seg("rest", &theme::STATUS_BAR),
            ],
            &surface,
        );
        assert!(!row[0].style.inverse && row[0].style.bold);
        assert_eq!(row[0].style.bg_sgr, surface.bg_sgr);
        assert_eq!(row[1].style, theme::STATUS_TAG);
        assert!(row[2].style.inverse);
        assert_eq!(row[3].style, surface);
    }

    fn mouse_at(v: &mut Viewer, action: MouseAction, x: u16, now: Instant) -> Outcome {
        let key = Key::Mouse {
            action,
            button: 0,
            x,
            y: 3,
            mods: Default::default(),
        };
        v.handle(&key, now)
    }

    /// 80 columns, the explorer 30 of them: its border is at x = 31.
    fn browsing_viewer(name: &str) -> Viewer {
        let (root, _git) = temp_repo(name);
        let mut v = viewer(40);
        let explorer = Explorer::new(root.clone(), false);
        v.set_source_of(Some(root.join("a.md")), false, Some(explorer), Some(30));
        v
    }

    #[test]
    fn the_explorer_is_40_columns_by_default_as_in_neovim() {
        let (root, _git) = temp_repo("default-width");
        let mut v = viewer(40);
        let explorer = Explorer::new(root.clone(), false);
        v.set_source_of(Some(root.join("a.md")), false, Some(explorer), None);
        assert_eq!(v.explorer_cols(), 40);
        // Too short to stack: beside the document still.
        v.resize(60, 15);
        assert_eq!(v.explorer_cols(), 29, "the document keeps 30 columns");
    }

    #[test]
    fn a_narrow_tall_window_stacks_the_explorer_above_the_document() {
        let now = Instant::now();
        let mut v = browsing_viewer("stacked");
        v.resize(60, 30);
        // 29 body rows: 11 for the explorer, its rule, 17 for the document at full width.
        assert_eq!(v.arrangement(), Arrangement::Stacked { rows: 11 });
        assert_eq!((v.doc_top(), v.body_height(), v.pane_cols()), (12, 17, 60));
        let body = v.frame(now).body;
        assert_eq!(body.len(), 29);
        assert_eq!(row_text(&body[11]), "─".repeat(60));
        // The document's top margin, then its first paragraph.
        assert!(row_text(&body[13]).contains("Paragraph 0."));
        assert!(
            body.iter().all(|row| !row_text(row).contains('│')),
            "no side border"
        );
        // Too short to stack, or wide enough: beside it again.
        v.resize(60, 15);
        assert_eq!(v.arrangement(), Arrangement::Side { cols: 29 });
        v.resize(80, 30);
        assert_eq!(v.arrangement(), Arrangement::Side { cols: 30 });
        assert_eq!(v.doc_top(), 0);
    }

    #[test]
    fn a_stacked_explorer_takes_clicks_and_the_wheel_above_its_rule() {
        let now = Instant::now();
        let mut v = browsing_viewer("stacked-mouse");
        v.resize(60, 30);
        let mouse = |action: MouseAction, y: u16| Key::Mouse {
            action,
            button: 0,
            x: 10,
            y,
            mods: Default::default(),
        };
        let press = |y: u16| mouse(MouseAction::Press, y);
        v.handle(&press(15), now);
        assert!(!v.explorer_focused, "a click on the document");
        assert_eq!(v.selection.map(|s| s.anchor.line), Some(2), "its third row");
        v.handle(&mouse(MouseAction::Release, 15), now);
        v.handle(&press(2), now);
        assert!(v.explorer_focused, "a click on the explorer");
        let wheel = |y: u16| Key::Wheel {
            dir: WheelDir::Down,
            x: 10,
            y,
            mods: Default::default(),
        };
        v.handle(&wheel(5), now);
        assert_eq!(v.top, 0, "the wheel over the explorer leaves the document");
        v.handle(&wheel(20), now);
        assert_eq!(v.top, WHEEL_ROWS as usize);
        // No border to drag or width to change.
        assert!(!v.on_explorer_border(3, 30));
        v.handle(&Key::named(">"), now);
        assert_eq!(v.explorer_cols(), 60);
    }

    #[test]
    fn dragging_the_explorer_border_sets_its_width_within_the_limits() {
        use MouseAction::{Drag, Press, Release};
        let now = Instant::now();
        let mut v = browsing_viewer("border-drag");
        assert_eq!(mouse_at(&mut v, Press, 31, now), Outcome::Ignore);
        assert_eq!(mouse_at(&mut v, Drag, 41, now), Outcome::Paint);
        assert_eq!(v.explorer_cols(), 40);
        assert_eq!(mouse_at(&mut v, Drag, 41, now), Outcome::Ignore, "no move");
        mouse_at(&mut v, Drag, 80, now);
        assert_eq!(v.explorer_cols(), 49, "the document keeps 30 columns");
        mouse_at(&mut v, Drag, 1, now);
        assert_eq!(v.explorer_cols(), 12);
        mouse_at(&mut v, Release, 1, now);
        mouse_at(&mut v, Drag, 41, now);
        assert_eq!(v.explorer_cols(), 12, "the release ended it");
        assert!(v.selection.is_none());
    }

    #[test]
    fn only_a_press_on_the_border_resizes_and_a_prompt_or_hiding_ends_it() {
        use MouseAction::{Drag, Press, Release};
        let now = Instant::now();
        let mut v = browsing_viewer("border-other");
        for x in [30, 32, 40] {
            mouse_at(&mut v, Press, x, now);
            mouse_at(&mut v, Drag, 20, now);
            mouse_at(&mut v, Drag, 45, now);
            mouse_at(&mut v, Release, 45, now);
            assert_eq!(v.explorer_cols(), 30, "pressed at {x}");
        }
        // Help opened and closed with the button still down.
        mouse_at(&mut v, Press, 31, now);
        v.handle(&Key::named("?"), now);
        v.handle(&Key::named("escape"), now);
        mouse_at(&mut v, Drag, 41, now);
        assert_eq!(v.explorer_cols(), 30);
        mouse_at(&mut v, Release, 41, now);
        // The explorer hidden and shown again under the drag.
        mouse_at(&mut v, Press, 31, now);
        v.handle(&Key::named("t"), now);
        mouse_at(&mut v, Drag, 41, now);
        v.handle(&Key::named("t"), now);
        mouse_at(&mut v, Drag, 41, now);
        assert_eq!(v.explorer_cols(), 30);
    }

    /// The commits job `b` queued: its generation.
    fn commits_generation(v: &mut Viewer) -> u64 {
        v.take_jobs()
            .iter()
            .find_map(|j| match j {
                git::Job::Commits { generation, .. } => Some(*generation),
                _ => None,
            })
            .expect("b lists the commits")
    }

    /// Browse `root` and answer the ignored-paths lookup with `found` (None: not a work tree).
    fn browsed_with_ignored(root: &std::path::Path, found: Option<HashSet<String>>) -> Viewer {
        use crate::explorer::pane::Explorer;
        let mut v = viewer(5);
        let explorer = Explorer::new(root.to_path_buf(), false);
        v.set_source_of(Some(root.join("a.md")), false, Some(explorer), Some(30));
        // As the run loop does when browsing starts.
        v.queue_ignored();
        let ticket = v
            .take_jobs()
            .into_iter()
            .find_map(|job| match job {
                git::Job::Ignored { ticket, .. } => Some(ticket),
                _ => None,
            })
            .expect("the lookup is queued");
        v.take_ignored(&ticket, Ok(found)).expect("taken");
        v
    }

    #[test]
    fn commands_run_in_the_browsed_folder_and_the_prompt_names_it() {
        let (root, _git) = temp_repo("command-folder");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("sub/in.md"), "# In\n").unwrap();
        let mut v = browsed_with_ignored(&root, Some(HashSet::new()));
        v.set_home(Some(root.clone()));
        let now = Instant::now();
        let run = |v: &mut Viewer| {
            v.handle(&Key::named("!"), now);
            let bar: String = v.status_bar(now).iter().map(|s| s.text.as_str()).collect();
            v.handle(&Key::named("x"), now);
            match v.handle(&Key::named("enter"), now) {
                Outcome::RunCommand { folder, target, .. } => (bar, folder, target),
                _ => panic!("the command runs"),
            }
        };
        // The cursor on a subfolder: `$f` is it, the command runs in the folder browsed.
        v.explorer_focused = true;
        v.explorer.as_mut().unwrap().select(&root.join("sub"), None);
        let (bar, folder, target) = run(&mut v);
        assert!(bar.starts_with("~ $ "), "{bar}");
        assert_eq!(folder, root);
        assert_eq!(target, root.join("sub").to_string_lossy());
        // Browsing another folder moves commands there.
        v.reroot(root.join("sub"));
        let (bar, folder, _) = run(&mut v);
        assert!(bar.starts_with("~/sub $ "), "{bar}");
        assert_eq!(folder, root.join("sub"));
    }

    #[test]
    fn a_work_trees_files_are_listed_before_the_find_box_opens() {
        use crate::explorer::files::{FileList, FileScope, ListedFrom};
        use crate::explorer::finder::{FinderKind, Listed};
        let (root, _git) = temp_repo("prefetch");
        let mut v = browsed_with_ignored(&root, Some(HashSet::new()));
        let (ticket, listed_root) = v.request_prefetch().expect("a work tree is prefetched");
        assert_eq!(listed_root, root);
        assert!(v.request_prefetch().is_none(), "one listing at a time");
        // The box opened while it runs waits for it, and is filled when it lands.
        v.handle(&Key::named("o"), Instant::now());
        assert!(
            v.request_files().is_none(),
            "the prefetch is the box's listing"
        );
        let files = FileList {
            folders: Vec::new(),
            paths: vec!["a.md".to_string(), "b.md".to_string()],
            from: ListedFrom::Git,
            partial: false,
        };
        v.take_files(
            FileScope::Usual,
            &ticket,
            Ok(Listed::new(files, FinderKind::File)),
        );
        let shown = v.finder.as_ref().and_then(|f| f.list());
        assert_eq!(shown.map(|l| l.paths.len()), Some(2));
        // Held, even stale: the box lists it again when opened, the prefetch never does.
        v.refresh_tree(None);
        assert!(v.request_prefetch().is_none());
    }

    #[test]
    fn a_prefetch_that_brings_no_list_keeps_nothing_and_is_not_tried_again() {
        use crate::explorer::files::FileScope;
        let (root, _git) = temp_repo("prefetch-nothing");
        let note = |v: &Viewer| match v.note.as_ref().map(|n| &n.text) {
            Some(NoteText::Plain(text)) => text.clone(),
            _ => String::new(),
        };
        // Git listed nothing (a folder it ignores): nothing held, the box lists the folder itself.
        let mut v = browsed_with_ignored(&root, Some(HashSet::from([".".to_string()])));
        let (ticket, _) = v.request_prefetch().expect("prefetched");
        v.take_prefetch(&ticket, Ok(None), Instant::now());
        assert!(
            v.explorer
                .as_ref()
                .unwrap()
                .files(FileScope::Usual)
                .is_none()
        );
        assert!(v.request_prefetch().is_none(), "once per folder");
        assert_eq!(note(&v), "");
        v.handle(&Key::named("o"), Instant::now());
        assert!(v.request_files().is_some(), "the box lists the folder");
        // Git failed: said once, not run again on the next lookup.
        let mut v = browsed_with_ignored(&root, Some(HashSet::new()));
        let (ticket, _) = v.request_prefetch().expect("prefetched");
        v.take_prefetch(&ticket, Err("index corrupt".into()), Instant::now());
        assert_eq!(note(&v), "cannot list the files: index corrupt");
        assert!(v.request_prefetch().is_none());
        // Stopped because another folder is browsed: nothing to say.
        let mut v = browsed_with_ignored(&root, Some(HashSet::new()));
        let (ticket, _) = v.request_prefetch().expect("prefetched");
        v.explorer.as_mut().unwrap().set_root(root.clone());
        v.take_prefetch(&ticket, Err("stopped".into()), Instant::now());
        assert_eq!(note(&v), "");
    }

    #[test]
    fn the_box_shows_a_walks_files_so_far_until_its_whole_list_lands() {
        use crate::explorer::files::{FileList, FileScope, ListedFrom};
        use crate::explorer::finder::{FinderKind, Listed};
        let listed = |paths: &[&str]| {
            let list = FileList {
                folders: Vec::new(),
                paths: paths.iter().map(|p| p.to_string()).collect(),
                from: ListedFrom::Walk,
                partial: false,
            };
            Listed::new(list, FinderKind::File)
        };
        let shown = |v: &Viewer| {
            let f = v.finder.as_ref().unwrap();
            (f.list().map(|l| l.paths.len()), f.growing)
        };
        let (root, _git) = temp_repo("files-so-far");
        let mut v = browsed_with_ignored(&root, None);
        v.handle(&Key::named("o"), Instant::now());
        let (ticket, ..) = v.request_files().expect("a walk");
        v.take_files_so_far(FileScope::Usual, &ticket, listed(&["a.md"]));
        assert_eq!(shown(&v), (Some(1), true));
        v.take_files_so_far(FileScope::Usual, &ticket, listed(&["a.md", "b.md"]));
        assert_eq!(shown(&v), (Some(2), true));
        v.take_files(
            FileScope::Usual,
            &ticket,
            Ok(listed(&["a.md", "b.md", "c/d.md"])),
        );
        assert_eq!(shown(&v), (Some(3), false));
        // Not kept or shown once the walk is over: a late part never replaces the whole.
        v.take_files_so_far(FileScope::Usual, &ticket, listed(&["a.md"]));
        assert_eq!(shown(&v), (Some(3), false));
        // Listing again (stale), the whole stale list stays up rather than a part of the new one.
        v.refresh_tree(None);
        let (again, ..) = v.request_files().expect("listed again");
        v.take_files_so_far(FileScope::Usual, &again, listed(&["a.md"]));
        assert_eq!(shown(&v), (Some(3), false));
    }

    #[test]
    fn a_walk_that_fails_part_way_hides_none_of_the_matches_it_found() {
        use crate::explorer::files::{FileList, FileScope, ListedFrom};
        use crate::explorer::finder::{FinderKind, Listed};
        let (root, _git) = temp_repo("walk-fails");
        let now = Instant::now();
        let mut v = browsed_with_ignored(&root, None);
        v.handle(&Key::named("l"), now);
        let (ticket, ..) = v.request_files().expect("a walk");
        let list = FileList {
            folders: vec!["opt".to_string()],
            paths: Vec::new(),
            from: ListedFrom::Walk,
            partial: false,
        };
        v.take_files_so_far(
            FileScope::Usual,
            &ticket,
            Listed::new(list, FinderKind::Folder),
        );
        v.take_files(FileScope::Usual, &ticket, Err("disk trouble".into()));
        let body = v.frame(now).body;
        let shown = |text: &str| body.iter().any(|r| row_text(r).contains(text));
        assert!(shown(" opt"), "the match keeps its row");
        assert!(shown("disk trouble"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_file_box_asks_for_its_selection_only_with_a_preview_pane() {
        use crate::explorer::files::{FileList, FileScope, ListedFrom};
        use crate::explorer::finder::{FinderKind, Listed};
        use crate::explorer::load::notice;
        use crate::explorer::preview::{Content, Target};
        use crate::explorer::status::Pathspec;
        use crate::explorer::watch::Stale;
        use std::collections::BTreeSet;
        let (root, _git) = temp_repo("preview-ask");
        let mut v = browsed_with_ignored(&root, None);
        v.handle(&Key::named("o"), Instant::now());
        let (ticket, ..) = v.request_files().expect("a walk");
        let list = FileList {
            folders: Vec::new(),
            paths: vec!["a.md".to_string(), "b.md".to_string()],
            from: ListedFrom::Walk,
            partial: false,
        };
        v.take_files(
            FileScope::Usual,
            &ticket,
            Ok(Listed::new(list, FinderKind::File)),
        );
        // 80 × 24: the list alone, so nothing is loaded.
        assert!(v.request_preview().is_none());
        v.resize(200, 50);
        let first = v.request_preview().expect("the top match");
        assert_eq!(first.target, Target::File(root.join("a.md")));
        assert!(v.request_preview().is_none(), "asked already");
        v.handle(&Key::named("down"), Instant::now());
        let second = v.request_preview().expect("the selection moved");
        assert_eq!(second.target, Target::File(root.join("b.md")));
        assert!(!v.take_preview(first, Content::Doc(notice("a"))), "stale");
        assert!(v.take_preview(second, Content::Doc(notice("b"))));
        // Another file changed on disk: not asked again; this one: asked again.
        let changed = |rel: &str| Stale {
            tree: false,
            changes: Some(Pathspec::Paths(BTreeSet::from([rel.to_string()]))),
        };
        v.preview_stale(&changed("a.md"));
        assert!(v.request_preview().is_none());
        v.preview_stale(&changed("b.md"));
        assert_eq!(
            v.request_preview().map(|r| r.target),
            Some(Target::File(root.join("b.md")))
        );
        // Closed: nothing asked for; reopened, the top match is asked for again.
        v.handle(&Key::named("escape"), Instant::now());
        assert!(v.request_preview().is_none());
        v.handle(&Key::named("o"), Instant::now());
        assert_eq!(
            v.request_preview().map(|r| r.target),
            Some(Target::File(root.join("a.md")))
        );
    }

    #[test]
    fn the_preview_pane_shows_the_files_path_then_its_top_at_the_panes_width() {
        use crate::explorer::files::{FileList, FileScope, ListedFrom};
        use crate::explorer::finder::{FinderKind, Listed};
        use crate::explorer::load::from_source;
        use crate::explorer::preview::{Content, Target};
        let (root, _git) = temp_repo("preview-drawn");
        let mut v = browsed_with_ignored(&root, None);
        v.resize(200, 50);
        v.handle(&Key::named("o"), Instant::now());
        let (ticket, ..) = v.request_files().expect("a walk");
        let list = FileList {
            folders: Vec::new(),
            paths: vec!["docs/guide.md".to_string()],
            from: ListedFrom::Walk,
            partial: false,
        };
        v.take_files(
            FileScope::Usual,
            &ticket,
            Ok(Listed::new(list, FinderKind::File)),
        );
        let request = v.request_preview().expect("the top match");
        let Target::File(path) = request.target.clone() else {
            panic!("a file");
        };
        let source = format!("A paragraph long enough to wrap: {}\n", "word ".repeat(40));
        let bytes = source.len() as u64;
        let loaded = from_source(&path, source, bytes, |_| false);
        assert!(v.take_preview(request, Content::Doc(loaded)));
        // Highlighting progressed: the refresh lays the preview out, not the next draw.
        v.refresh();
        assert!(
            !v.finder_preview.rows().is_empty(),
            "laid out by the refresh"
        );
        let body = v.frame(Instant::now()).body;
        // 200 × 50: the box from cell 2, the list 77 cells, the preview from cell 81.
        let pane = |row: usize| -> String { row_text(&body[row]).chars().skip(81).collect() };
        assert!(pane(2).starts_with(" docs/guide.md "), "{}", pane(2));
        // The layout's own blank row under the heading, then the file's top.
        assert!(
            pane(3).trim_end_matches('│').trim().is_empty(),
            "{}",
            pane(3)
        );
        assert!(pane(4).starts_with(" A paragraph"), "{}", pane(4));
        assert!(
            pane(5).starts_with(" word"),
            "wrapped at the pane: {}",
            pane(5)
        );
        let widest = |v: &Viewer| v.finder_preview.rows().iter().map(|l| l.width).max();
        assert!(widest(&v) > Some(104), "laid out for 116 cells");
        // 110 columns: stacked, the preview 104 cells across the box, laid out again to fit.
        v.resize(110, 50);
        v.frame(Instant::now());
        assert!(widest(&v) <= Some(104), "{:?}", widest(&v));
    }

    #[test]
    fn shift_arrows_and_the_wheel_over_the_pane_scroll_the_preview() {
        use crate::explorer::files::{FileList, FileScope, ListedFrom};
        use crate::explorer::finder::{FinderKind, Listed};
        use crate::explorer::load::from_source;
        use crate::explorer::preview::{Content, Target};
        use crate::term::input::Mods;
        let now = Instant::now();
        let (root, _git) = temp_repo("preview-scroll");
        let mut v = browsed_with_ignored(&root, None);
        v.resize(200, 50);
        v.handle(&Key::named("o"), now);
        let (ticket, ..) = v.request_files().expect("a walk");
        let list = FileList {
            folders: Vec::new(),
            paths: vec!["long.md".to_string()],
            from: ListedFrom::Walk,
            partial: false,
        };
        v.take_files(
            FileScope::Usual,
            &ticket,
            Ok(Listed::new(list, FinderKind::File)),
        );
        let request = v.request_preview().expect("the top match");
        let Target::File(path) = request.target.clone() else {
            panic!("a file");
        };
        // Paragraphs a blank row apart, under the layout's own blank first row.
        let source: String = (0..60).map(|i| format!("Para {i:02}\n\n")).collect();
        let bytes = source.len() as u64;
        let loaded = from_source(&path, source, bytes, |_| false);
        assert!(v.take_preview(request, Content::Doc(loaded)));
        // 200 × 50: the preview pane from cell 81, its heading on row 2, the file from row 3.
        let first_para = |v: &mut Viewer| -> String {
            let body = v.frame(now).body;
            body[3..48]
                .iter()
                .map(|r| row_text(r).chars().skip(81).collect::<String>())
                .find(|t| t.trim_start().starts_with("Para"))
                .map(|t| t.trim().trim_end_matches('│').trim().to_string())
                .unwrap_or_default()
        };
        let shifted = |name: &str| Key::Key {
            name: name.into(),
            ctrl: false,
            alt: false,
            shift: true,
        };
        let wheel = |dir: WheelDir, x: u16| Key::Wheel {
            dir,
            x,
            y: 10,
            mods: Mods::default(),
        };
        assert_eq!(first_para(&mut v), "Para 00");
        v.handle(&shifted("down"), now);
        v.handle(&shifted("down"), now);
        assert_eq!(first_para(&mut v), "Para 01", "two rows down");
        v.handle(&wheel(WheelDir::Down, 90), now);
        assert_eq!(first_para(&mut v), "Para 02", "three more");
        v.handle(&wheel(WheelDir::Down, 10), now);
        assert_eq!(first_para(&mut v), "Para 02", "the wheel over the list");
        for _ in 0..10 {
            v.handle(&shifted("up"), now);
        }
        assert_eq!(first_para(&mut v), "Para 00", "not above the top");
        for _ in 0..50 {
            v.handle(&wheel(WheelDir::Down, 90), now);
        }
        let body = v.frame(now).body;
        let shown = |text: &str| body.iter().any(|r| row_text(r).contains(text));
        assert!(shown("Para 59"), "the end is shown");
        assert!(!shown("Para 36"), "and not scrolled past");
        assert_eq!(v.mode, Mode::Finder, "the box stays open");
    }

    #[test]
    fn a_click_selects_a_match_and_a_second_click_opens_it() {
        use crate::explorer::files::{FileList, FileScope, ListedFrom};
        use crate::explorer::finder::{FinderKind, Listed};
        let now = Instant::now();
        let (root, _git) = temp_repo("finder-click");
        let mut v = browsed_with_ignored(&root, None);
        v.handle(&Key::named("o"), now);
        let (ticket, ..) = v.request_files().expect("a walk");
        let list = FileList {
            folders: Vec::new(),
            paths: vec!["a.md".into(), "b.md".into(), "c.md".into()],
            from: ListedFrom::Walk,
            partial: false,
        };
        v.take_files(
            FileScope::Usual,
            &ticket,
            Ok(Listed::new(list, FinderKind::File)),
        );
        v.frame(now);
        // 80 × 24: the box from cell 2 and row 1, its list from cell 3 and row 2 (1-based x 4,
        // y 3): the prompt, then the matches.
        let press = |x: u16, y: u16| Key::Mouse {
            action: MouseAction::Press,
            button: 0,
            x,
            y,
            mods: Default::default(),
        };
        let sel = |v: &Viewer| v.finder.as_ref().map(|f| f.sel);
        assert_eq!(v.handle(&press(10, 3), now), Outcome::Ignore, "the prompt");
        assert_eq!(v.handle(&press(3, 5), now), Outcome::Ignore, "the frame");
        assert_eq!(
            v.handle(&press(10, 9), now),
            Outcome::Ignore,
            "past the matches"
        );
        assert_eq!(v.handle(&press(10, 6), now), Outcome::Paint);
        assert_eq!(sel(&v), Some(2), "c.md");
        // A click on another match is a first click on it, even if quick.
        v.handle(&press(10, 5), now);
        assert_eq!(sel(&v), Some(1), "b.md");
        // Too slow for a double click: selected again, not opened.
        let later = now + MULTI_CLICK;
        assert_eq!(v.handle(&press(10, 5), later), Outcome::Paint);
        assert_eq!(v.mode, Mode::Finder);
        let quick = later + Duration::from_millis(100);
        assert_eq!(
            v.handle(&press(10, 5), quick),
            Outcome::Select(root.join("b.md"))
        );
        assert_eq!(v.mode, Mode::Normal, "the box closed");
        assert!(v.finder.is_none());
    }

    #[test]
    fn the_wheel_over_the_list_scrolls_it() {
        use crate::explorer::files::{FileList, FileScope, ListedFrom};
        use crate::explorer::finder::{FinderKind, Listed};
        use crate::term::input::Mods;
        let now = Instant::now();
        let (root, _git) = temp_repo("finder-wheel");
        let mut v = browsed_with_ignored(&root, None);
        v.handle(&Key::named("o"), now);
        let (ticket, ..) = v.request_files().expect("a walk");
        let list = FileList {
            folders: Vec::new(),
            paths: (0..40).map(|i| format!("f{i:02}.md")).collect(),
            from: ListedFrom::Walk,
            partial: false,
        };
        v.take_files(
            FileScope::Usual,
            &ticket,
            Ok(Listed::new(list, FinderKind::File)),
        );
        v.frame(now);
        // 80 × 24: the list from cell 3 and row 2 (1-based x 4, y 3), the frame at x 3.
        let wheel = |dir: WheelDir, x: u16| Key::Wheel {
            dir,
            x,
            y: 10,
            mods: Mods::default(),
        };
        let at = |v: &Viewer| v.finder.as_ref().map(|f| (f.scroll, f.sel));
        assert_eq!(v.handle(&wheel(WheelDir::Down, 10), now), Outcome::Paint);
        v.frame(now);
        assert_eq!(
            at(&v),
            Some((3, 3)),
            "the list scrolled, the selection kept at its top"
        );
        let body = v.frame(now).body;
        let shown =
            |body: &[Vec<Segment>], text: &str| body.iter().any(|r| row_text(r).contains(text));
        assert!(!shown(&body, "f02.md") && shown(&body, "f03.md"));
        v.handle(&wheel(WheelDir::Up, 10), now);
        v.handle(&wheel(WheelDir::Up, 10), now);
        assert_eq!(
            at(&v),
            Some((0, 3)),
            "scrolled back, the selection left where it was"
        );
        assert_eq!(
            v.handle(&wheel(WheelDir::Down, 3), now),
            Outcome::Ignore,
            "the frame"
        );
        assert_eq!(v.handle(&wheel(WheelDir::Right, 10), now), Outcome::Ignore);
        for _ in 0..20 {
            v.handle(&wheel(WheelDir::Down, 10), now);
        }
        let body = v.frame(now).body;
        assert!(shown(&body, "f39.md"), "scrolled to the end");
        let (scroll, sel) = at(&v).expect("the box");
        assert_eq!(sel, scroll, "the selection at the top edge");
        assert!(scroll > 3, "{scroll}");
        assert_eq!(v.mode, Mode::Finder, "the box stays open");
    }

    #[test]
    fn a_folder_outside_git_is_not_prefetched() {
        let (root, _git) = temp_repo("no-prefetch");
        let mut v = browsed_with_ignored(&root, None);
        assert!(v.request_prefetch().is_none());
    }

    #[test]
    fn a_change_on_disk_during_a_file_listing_lets_it_land_then_lists_again() {
        use crate::explorer::files::{FileList, FileScope, ListedFrom};
        use crate::explorer::finder::{FinderKind, Listed};
        use crate::explorer::pane::Explorer;
        let (root, _git) = temp_repo("listing-under-changes");
        let now = Instant::now();
        let mut v = viewer(5);
        let explorer = Explorer::new(root.clone(), false);
        v.set_source_of(Some(root.join("a.md")), false, Some(explorer), Some(30));
        let list = |paths: &[&str]| {
            let files = FileList {
                folders: Vec::new(),
                paths: paths.iter().map(|p| p.to_string()).collect(),
                from: ListedFrom::Git,
                partial: false,
            };
            Listed::new(files, FinderKind::File)
        };
        assert_eq!(v.handle(&Key::named("o"), now), Outcome::ListFiles);
        let (first, ..) = v.request_files().expect("a file listing");
        // An agent writes files while the listing runs: each change reads the folders again.
        v.refresh_tree(None);
        v.refresh_tree(None);
        assert!(!first.cancel.load(std::sync::atomic::Ordering::SeqCst));
        assert!(v.request_files().is_none(), "the running listing is kept");
        v.take_files(FileScope::Usual, &first, Ok(list(&["a.md", "b.md"])));
        let shown = v.finder.as_ref().and_then(|f| f.list());
        assert_eq!(shown.map(|l| l.paths.len()), Some(2), "it landed");
        // It is stale: the files are listed once more, the old list shown meanwhile.
        let (second, ..) = v.request_files().expect("listed again");
        v.take_files(
            FileScope::Usual,
            &second,
            Ok(list(&["a.md", "b.md", "c.md"])),
        );
        let shown = v.finder.as_ref().and_then(|f| f.list());
        assert_eq!(shown.map(|l| l.paths.len()), Some(3));
        assert!(v.request_files().is_none(), "current: nothing more to list");
        // The box shares the prepared list, also when it is opened again: nothing is rebuilt.
        let shares = |v: &Viewer| {
            let listed = v
                .explorer
                .as_ref()
                .unwrap()
                .files(FileScope::Usual)
                .unwrap();
            let held = listed.search(FinderKind::File).unwrap();
            let shown = v.finder.as_ref().unwrap().search.as_ref().unwrap();
            std::sync::Arc::ptr_eq(held, shown)
        };
        assert!(shares(&v));
        v.handle(&Key::named("escape"), now);
        v.handle(&Key::named("o"), now);
        assert!(shares(&v));
        // The cd box waits for its folders, built from the same files.
        v.handle(&Key::named("escape"), now);
        v.open_finder(FinderKind::Folder, FileScope::Usual);
        assert!(v.finder.as_ref().unwrap().list().is_none());
        // A stale list must not hold them up: files written steadily keep it stale.
        v.refresh_tree(None);
        let (ticket, scope, kind, held) = v.request_search().expect("folders to build");
        assert!(v.request_search().is_none(), "one at a time");
        assert!(v.request_files().is_none(), "one listing per scope");
        v.take_files(scope, &ticket, Ok(held.ready_for(kind)));
        assert!(v.finder.as_ref().unwrap().list().is_some());
        assert!(v.request_search().is_none(), "the folders are held");
    }

    #[test]
    fn o_finds_the_usual_files_and_tab_switches_to_all_and_back() {
        use crate::explorer::files::FileScope;
        use crate::explorer::pane::Explorer;
        let (root, _git) = temp_repo("finder-scopes");
        let now = Instant::now();
        let mut v = viewer(5);
        let explorer = Explorer::new(root.clone(), false);
        v.set_source_of(Some(root.join("a.md")), false, Some(explorer), Some(30));
        let scope = |v: &Viewer| v.finder.as_ref().and_then(|f| f.scope);
        v.handle(&Key::named("o"), now);
        assert_eq!(scope(&v), Some(FileScope::Usual));
        v.handle(&Key::named("tab"), now);
        assert_eq!(scope(&v), Some(FileScope::All));
        v.handle(&Key::named("tab"), now);
        assert_eq!(scope(&v), Some(FileScope::Usual));
    }

    #[test]
    fn p_lists_the_projects_previews_one_and_browses_the_one_picked() {
        use crate::explorer::files::{FileList, ListedFrom};
        use crate::explorer::finder::{FinderKind, Listed};
        use crate::explorer::preview::{Target, preview_folder};
        let (root, _git) = temp_repo("project-box");
        let project = root.join("code/app");
        std::fs::create_dir_all(project.join("src")).unwrap();
        std::fs::write(project.join("README.md"), "# App\n").unwrap();
        let now = Instant::now();
        let mut v = browsed_with_ignored(&root, None);
        v.set_home(Some(root.clone()));
        v.resize(200, 50);
        let listed = |paths: &[&std::path::Path]| {
            let list = FileList {
                folders: Vec::new(),
                paths: paths
                    .iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect(),
                from: ListedFrom::Walk,
                partial: false,
            };
            Listed::new(list, FinderKind::Project)
        };
        let shown = |v: &mut Viewer, text: &str| {
            let body = v.frame(now).body;
            body.iter().any(|r| row_text(r).contains(text))
        };
        v.handle(&Key::named("p"), now);
        assert_eq!(v.finder.as_ref().map(|f| f.kind), Some(FinderKind::Project));
        assert!(shown(&mut v, "listing projects…"));
        let ticket = v.request_projects().expect("a walk");
        assert!(v.request_projects().is_none(), "one walk at a time");
        let other = root.join("other");
        v.take_projects_so_far(&ticket, listed(&[&other]));
        assert!(shown(&mut v, "1/1 projects, listing…"));
        v.take_projects(&ticket, Ok(listed(&[&other, &project])));
        assert!(shown(&mut v, "2/2 projects "));
        assert!(shown(&mut v, "~/code/app"), "the home folder as ~");
        v.handle(&Key::named("a"), now);
        v.handle(&Key::named("p"), now);
        let request = v.request_preview().expect("the project's preview");
        assert_eq!(request.target, Target::Folder(project.clone()));
        assert!(v.take_preview(request, preview_folder(&project)));
        assert!(
            shown(&mut v, "▸ src"),
            "the root drawn as the explorer draws it"
        );
        assert!(shown(&mut v, "  README.md"));
        v.handle(&Key::named("enter"), now);
        assert_eq!(v.explorer_root(), Some(project.clone()));
        assert_eq!(v.mode, Mode::Normal);
        // Opened again: the projects walked are shown at once and walked again.
        v.handle(&Key::named("p"), now);
        assert!(shown(&mut v, "2/2 projects "));
        let again = v.request_projects().expect("walked again");
        v.take_projects(&again, Err("denied".into()));
        assert!(shown(&mut v, "failed"));
    }

    #[test]
    fn left_in_the_file_moves_the_keys_to_the_explorer_and_right_on_a_file_back() {
        use crate::explorer::pane::Explorer;
        let (root, _git) = temp_repo("arrow-focus");
        std::fs::write(root.join("a.md"), "# A\n").unwrap();
        let now = Instant::now();
        let mut v = viewer(5);
        let explorer = Explorer::new(root.clone(), false);
        v.set_source_of(Some(root.join("a.md")), false, Some(explorer), Some(30));
        v.initial_file();
        v.explorer_focused = false;
        v.handle(&Key::named("left"), now);
        assert!(v.explorer_focused, "← in the file");
        v.handle(&Key::named("right"), now);
        assert!(!v.explorer_focused, "→ on a file");
    }

    #[test]
    fn left_scrolls_a_block_scrolled_right_back_before_leaving_the_file() {
        use crate::explorer::pane::Explorer;
        let (root, _git) = temp_repo("arrow-hscroll");
        let now = Instant::now();
        let wide = format!("```\n{}\n```\n", "x".repeat(300));
        let mut v = Viewer::new(
            parse_markdown(&wide),
            wide.clone(),
            "doc.md",
            root.join("doc.md"),
            80,
            24,
            None,
        );
        let explorer = Explorer::new(root.clone(), false);
        v.set_source_of(Some(root.join("doc.md")), false, Some(explorer), Some(30));
        v.handle(&Key::named("w"), now);
        v.explorer_focused = false;
        v.handle(&Key::named("right"), now);
        assert!(v.scrolled_sideways(), "→ scrolls the wide block");
        v.handle(&Key::named("left"), now);
        assert!(!v.explorer_focused, "← scrolls it back first");
        assert!(!v.scrolled_sideways());
        v.handle(&Key::named("left"), now);
        assert!(v.explorer_focused, "then ← moves to the explorer");
    }

    #[test]
    fn a_file_listing_never_lands_in_the_commit_box() {
        use crate::explorer::files::{FileList, FileScope, ListedFrom};
        use crate::explorer::finder::{FinderKind, Listed};
        use crate::explorer::pane::Explorer;
        let (root, _git) = temp_repo("commit-box");
        let now = Instant::now();
        let mut v = viewer(5);
        let explorer = Explorer::new(root.clone(), false);
        v.set_source_of(Some(root.join("a.md")), false, Some(explorer), Some(30));
        // `o` starts a file listing; its box closes before the listing lands.
        assert_eq!(v.handle(&Key::named("o"), now), Outcome::ListFiles);
        let (ticket, ..) = v.request_files().expect("a file listing");
        v.handle(&Key::named("escape"), now);
        v.handle(&Key::named("b"), now);
        assert!(v.request_files().is_none(), "the commit box lists no files");
        let generation = commits_generation(&mut v);
        let commits = vec![
            test_commit('a', "alpha"),
            test_commit('b', "bravo"),
            test_commit('c', "charlie"),
        ];
        v.take_commits(generation, Ok(Some(commits)), now);
        let files = FileList {
            folders: Vec::new(),
            paths: vec!["x.md".into(), "y.md".into()],
            from: ListedFrom::Git,
            partial: false,
        };
        v.take_files(
            FileScope::Usual,
            &ticket,
            Ok(Listed::new(files, FinderKind::File)),
        );
        for c in "bravo".chars() {
            v.handle(&Key::named(&c.to_string()), now);
        }
        v.handle(&Key::named("enter"), now);
        assert_eq!(v.git.span.label.as_deref(), Some("bbbbbbb"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_folder_box_previews_the_selected_folders_top_level() {
        use crate::explorer::files::{FileList, FileScope, ListedFrom};
        use crate::explorer::finder::{FinderKind, Listed};
        use crate::explorer::preview::{Target, preview_folder};
        let (root, _git) = temp_repo("folder-box-preview");
        std::fs::create_dir_all(root.join("docs/api")).unwrap();
        std::fs::write(root.join("docs/guide.md"), "").unwrap();
        let now = Instant::now();
        let mut v = browsed_with_ignored(&root, None);
        v.resize(200, 50);
        v.handle(&Key::named("l"), now);
        let (ticket, ..) = v.request_files().expect("a walk");
        let list = FileList {
            folders: Vec::new(),
            paths: vec!["docs/guide.md".to_string()],
            from: ListedFrom::Walk,
            partial: false,
        };
        v.take_files(
            FileScope::Usual,
            &ticket,
            Ok(Listed::new(list, FinderKind::Folder)),
        );
        let request = v.request_preview().expect("the top match");
        assert_eq!(request.target, Target::Folder(root.join("docs")));
        assert!(v.take_preview(request, preview_folder(&root.join("docs"))));
        let body = v.frame(now).body;
        let shown = |text: &str| body.iter().any(|r| row_text(r).contains(text));
        assert!(shown("▸ api"), "the folder drawn as the explorer draws it");
        assert!(shown("  guide.md"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_commit_box_previews_what_enter_would_compare() {
        use crate::explorer::pane::Explorer;
        use crate::explorer::preview::{Content, Target};
        use crate::explorer::status::{ChangeKind, ChangeList, ChangedFile, LineCount};
        let (root, _git) = temp_repo("commit-box-preview");
        let now = Instant::now();
        let mut v = viewer(5);
        let explorer = Explorer::new(root.clone(), false);
        v.set_source_of(Some(root.join("a.md")), false, Some(explorer), Some(30));
        v.resize(200, 50);
        v.handle(&Key::named("b"), now);
        let generation = commits_generation(&mut v);
        let commits = vec![test_commit('a', "alpha"), test_commit('b', "bravo")];
        v.take_commits(generation, Ok(Some(commits)), now);
        let label = |v: &mut Viewer| match v.request_preview().map(|r| r.target) {
            Some(Target::Changes { span, .. }) => span.label,
            other => panic!("asked for {other:?}"),
        };
        assert_eq!(label(&mut v), None, "the work tree against HEAD");
        v.handle(&Key::named("down"), now);
        let request = v.request_preview().expect("a commit selected");
        let Target::Changes { root: at, span } = &request.target else {
            panic!("a commit's changes");
        };
        assert_eq!((at, span.label.as_deref()), (&root, Some("aaaaaaa")));
        assert!(v.request_preview().is_none(), "asked already");
        let list = ChangeList {
            base: None,
            files: vec![ChangedFile {
                path: "docs/a.md".into(),
                kind: ChangeKind::M,
                base_path: Some("docs/a.md".into()),
                repo_path: "docs/a.md".into(),
                lines: Some(LineCount {
                    added: 2,
                    removed: 1,
                }),
            }],
            partial: true,
        };
        assert!(v.take_preview(request, Content::Changes(list)));
        let body = v.frame(now).body;
        let shown = |text: &str| body.iter().any(|r| row_text(r).contains(text));
        assert!(shown("changes in aaaaaaa"), "the heading");
        assert!(shown(" M docs/a.md +2 -1"), "the letter, path and counts");
        assert!(shown("more changes not listed"));
        // A run marked: the preview follows the mark as Enter would.
        v.handle(&Key::named(" "), now);
        v.handle(&Key::named("down"), now);
        assert_eq!(label(&mut v).as_deref(), Some("bbbbbbb to aaaaaaa"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Run the changes listings among `jobs` and hand each result back: the outcomes, in order.
    fn run_changes(v: &mut Viewer, jobs: Vec<git::Job>, now: Instant) -> Vec<Outcome> {
        use crate::explorer::status::changed_files;
        use std::sync::atomic::AtomicBool;
        let mut outcomes = Vec::new();
        for job in jobs {
            if let git::Job::Changes {
                ticket,
                root,
                span,
                pathspec,
            } = job
            {
                let cancel = AtomicBool::new(false);
                let listed =
                    changed_files(&root, &span, &pathspec, &cancel).map_err(|e| e.to_string());
                outcomes.push(v.take_changes(&ticket, listed, now));
            }
        }
        outcomes
    }

    /// Run the changes listings `v` queued.
    fn land_changes(v: &mut Viewer, now: Instant) -> Vec<Outcome> {
        let jobs = v.take_jobs();
        run_changes(v, jobs, now)
    }

    fn only(path: &str) -> Pathspec {
        Pathspec::Paths([path.to_string()].into())
    }

    /// A repository with `a.md` and `b.md` committed and `a.md` edited, browsed with `c` on and
    /// listed.
    fn listing_changes(tag: &str) -> (PathBuf, impl Fn(&[&str]), Viewer) {
        use crate::explorer::pane::Explorer;
        let (root, git) = temp_repo(tag);
        std::fs::write(root.join("a.md"), "one\n").unwrap();
        std::fs::write(root.join("b.md"), "one\n").unwrap();
        git(&["init", "-q"]);
        git(&["add", "."]);
        git(&["commit", "-qm", "start"]);
        std::fs::write(root.join("a.md"), "two\n").unwrap();
        let now = Instant::now();
        let mut v = viewer(5);
        let explorer = Explorer::new(root.clone(), false);
        v.set_source_of(Some(root.join("a.md")), false, Some(explorer), Some(30));
        v.handle(&Key::named("c"), now);
        assert_eq!(land_changes(&mut v, now).len(), 1);
        (root, git, v)
    }

    fn listed(v: &Viewer, root: &std::path::Path) -> Vec<String> {
        let explorer = v.explorer.as_ref().unwrap();
        let mut names: Vec<String> = ["a.md", "b.md", "c.md"]
            .into_iter()
            .filter(|n| explorer.change_of(&root.join(n)).is_some())
            .map(String::from)
            .collect();
        names.sort();
        names
    }

    #[test]
    fn the_disk_changing_while_the_changes_are_listed_lists_them_once_more() {
        let (root, _git, mut v) = listing_changes("relist-dirty");
        let now = Instant::now();
        v.changes_stale(only("a.md"));
        let first = v.take_jobs();
        assert_eq!(first.len(), 1, "one listing");
        // Two more changes while it runs: no listing stopped, none started.
        v.changes_stale(only("b.md"));
        v.changes_stale(only("c.md"));
        assert!(v.take_jobs().is_empty());
        // The first lands: one more runs, for both files, and nothing after it.
        assert_eq!(run_changes(&mut v, first, now), [Outcome::Ignore]);
        let second = v.take_jobs();
        let both = Pathspec::Paths(["b.md".to_string(), "c.md".to_string()].into());
        assert!(
            matches!(&second[..], [git::Job::Changes { pathspec, .. }] if *pathspec == both),
            "one listing of b.md and c.md"
        );
        assert_eq!(run_changes(&mut v, second, now), [Outcome::Ignore]);
        assert!(land_changes(&mut v, now).is_empty());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn listing_some_files_again_keeps_the_others() {
        let (root, _git, mut v) = listing_changes("relist-paths");
        let now = Instant::now();
        std::fs::write(root.join("b.md"), "two\n").unwrap();
        std::fs::write(root.join("c.md"), "new\n").unwrap();
        v.changes_stale(Pathspec::Paths(
            ["b.md".to_string(), "c.md".to_string()].into(),
        ));
        assert_eq!(land_changes(&mut v, now), [Outcome::Paint]);
        assert_eq!(listed(&v, &root), ["a.md", "b.md", "c.md"]);
        // b.md back as committed, c.md deleted: both leave the list, a.md stays.
        std::fs::write(root.join("b.md"), "one\n").unwrap();
        std::fs::remove_file(root.join("c.md")).unwrap();
        v.changes_stale(Pathspec::Paths(
            ["b.md".to_string(), "c.md".to_string()].into(),
        ));
        assert_eq!(land_changes(&mut v, now), [Outcome::Paint]);
        assert_eq!(listed(&v, &root), ["a.md"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_same_files_against_a_moved_head_are_shown_again() {
        let (root, git, mut v) = listing_changes("relist-head");
        let now = Instant::now();
        v.changes_stale(Pathspec::All);
        assert_eq!(land_changes(&mut v, now), [Outcome::Ignore]);
        // HEAD moves, the same file still differs from it by the same lines.
        git(&["commit", "-q", "--amend", "-m", "amended"]);
        v.changes_stale(Pathspec::All);
        assert_eq!(land_changes(&mut v, now), [Outcome::Paint]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn picking_a_commit_shows_a_deleted_file_again_from_it() {
        use crate::explorer::commits::recent_commits;
        use crate::explorer::pane::Explorer;
        use crate::explorer::status::changed_files;
        use std::sync::atomic::AtomicBool;
        let (root, git) = temp_repo("pick-deleted");
        std::fs::write(root.join("g.md"), "at the start\n").unwrap();
        git(&["init", "-q"]);
        git(&["add", "."]);
        git(&["commit", "-qm", "start"]);
        std::fs::write(root.join("g.md"), "at HEAD\n").unwrap();
        git(&["commit", "-qam", "later"]);
        std::fs::remove_file(root.join("g.md")).unwrap();
        let g = root.join("g.md");
        let now = Instant::now();
        let mut v = viewer(5);
        let explorer = Explorer::new(root.clone(), false);
        // g.md shown from HEAD, as `show_with` shows a deleted file: not as text.
        v.set_source_of(Some(g.clone()), false, Some(explorer), Some(30));
        v.handle(&Key::named("b"), now);
        let generation = commits_generation(&mut v);
        let commits = recent_commits(&root, &AtomicBool::new(false)).unwrap();
        v.take_commits(generation, Ok(commits), now);
        // From the newest commit to the work tree: against the start.
        v.handle(&Key::named(" "), now);
        v.handle(&Key::named("down"), now);
        v.handle(&Key::named("enter"), now);
        let list_changes = |v: &mut Viewer| {
            let mut landed = None;
            for job in v.take_jobs() {
                if let git::Job::Changes {
                    ticket,
                    root,
                    span,
                    pathspec,
                } = job
                {
                    let cancel = AtomicBool::new(false);
                    let listed =
                        changed_files(&root, &span, &pathspec, &cancel).map_err(|e| e.to_string());
                    landed = Some(v.take_changes(&ticket, listed, now));
                }
            }
            landed
        };
        // Shown again, so the run loop reads it from the picked commit.
        assert_eq!(list_changes(&mut v), Some(Outcome::Select(g.clone())));
        // As the run loop's `show_with` opens it, read from the picked commit.
        v.open(
            g.clone(),
            crate::explorer::load::notice("as committed"),
            None,
            now,
        );
        // Listed again (the folder watcher, `r`), the same list: nothing is redone, the file
        // stays where it is scrolled to.
        v.refresh_explorer();
        assert_eq!(list_changes(&mut v), Some(Outcome::Ignore));
        // Back to HEAD, and the file opened from it before the listing lands: not read again.
        v.handle(&Key::named("b"), now);
        let generation = commits_generation(&mut v);
        let commits = recent_commits(&root, &AtomicBool::new(false)).unwrap();
        v.take_commits(generation, Ok(commits), now);
        v.handle(&Key::named("enter"), now);
        v.open(
            g.clone(),
            crate::explorer::load::notice("as HEAD has it"),
            None,
            now,
        );
        assert_eq!(list_changes(&mut v), Some(Outcome::Paint));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn one_picked_commit_shows_its_files_as_committed_until_every_file_is_listed() {
        use crate::explorer::commits::recent_commits;
        use crate::explorer::load::from_source;
        use crate::explorer::pane::Explorer;
        use std::sync::atomic::AtomicBool;
        let (root, git) = temp_repo("pick-one");
        std::fs::write(root.join("a.md"), "one\n").unwrap();
        git(&["init", "-q"]);
        git(&["add", "."]);
        git(&["commit", "-qm", "start"]);
        std::fs::write(root.join("a.md"), "two\n").unwrap();
        std::fs::write(root.join("x.md"), "new\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "later"]);
        std::fs::write(root.join("a.md"), "on disk\n").unwrap();
        // Gone from disk since: still listed, and read as the commit has it.
        std::fs::remove_file(root.join("x.md")).unwrap();
        let (a, x) = (root.join("a.md"), root.join("x.md"));
        let now = Instant::now();
        let mut v = viewer(5);
        let explorer = Explorer::new(root.clone(), false);
        v.set_source_of(Some(a.clone()), false, Some(explorer), Some(30));
        v.handle(&Key::named("b"), now);
        let generation = commits_generation(&mut v);
        let commits = recent_commits(&root, &AtomicBool::new(false)).unwrap();
        let later = commits.as_ref().unwrap()[0].hash.clone();
        v.take_commits(generation, Ok(commits), now);
        v.handle(&Key::named("down"), now);
        v.handle(&Key::named("enter"), now);
        assert_eq!(v.git.span.tip.as_deref(), Some(later.as_str()));
        // Shown again, so the run loop reads it as the commit has it.
        assert_eq!(land_changes(&mut v, now), [Outcome::Select(a.clone())]);
        let copy = v.committed_copy(&a).expect("read from git");
        assert_eq!((copy.rev.as_str(), copy.deleted), (later.as_str(), false));
        let rows = v.explorer.as_mut().unwrap().rows();
        assert!(
            rows.iter().any(|r| r.path == x),
            "listed though not on disk"
        );
        let copy = v.committed_copy(&x).expect("read from git");
        assert_eq!((copy.repo_path.as_str(), copy.deleted), ("x.md", false));
        v.open(
            a.clone(),
            from_source(&a, "two\n".into(), 4, |_| false),
            None,
            now,
        );
        assert_eq!(v.git.shown_from.as_deref(), Some(later.as_str()));
        // Its base is the commit's parent: the start's copy is read for the marks.
        let base = v.take_jobs().into_iter().find_map(|job| match job {
            git::Job::Base { rev, .. } => Some(rev),
            _ => None,
        });
        assert_eq!(base.as_deref(), v.git.span.base.as_deref());
        assert_ne!(v.handle(&Key::named("e"), now), Outcome::Edit, "read-only");
        // Every file listed: the file is read from disk again.
        assert_eq!(v.handle(&Key::named("a"), now), Outcome::Select(a.clone()));
        assert!(v.committed_copy(&a).is_none());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_box_keeps_what_is_either_side_of_it() {
        let mut body = vec![vec![seg("tree│document text", &Style::PLAIN)]; 3];
        draw_box(&mut body, &[vec![seg("ab", &Style::PLAIN)]], 18, 3);
        assert_eq!(row_text(&body[1]), "tree│do│ab│nt text");
    }

    #[test]
    fn the_finder_fills_a_large_screen_with_a_preview_pane() {
        use crate::explorer::finder::{Finder, FinderKind};
        let now = Instant::now();
        let mut v = viewer(5);
        v.resize(200, 50);
        for kind in [FinderKind::File, FinderKind::Folder, FinderKind::Commit] {
            v.finder = Some(Finder::new(kind));
            v.mode = Mode::Finder;
            let body = v.frame(now).body;
            // A body of 49 rows: the box from row 1 to 47, from cell 2, 196 cells wide.
            let (top, bottom) = (row_text(&body[1]), row_text(&body[47]));
            assert!(
                top.starts_with("  ╭") && top.ends_with('╮'),
                "{kind:?}: {top}"
            );
            assert!(bottom.starts_with("  ╰"), "{kind:?}: {bottom}");
            assert!(top.contains('┬'), "{kind:?}: {top}");
            assert_eq!(
                text_width(&top),
                198,
                "the box ends 2 cells short of the edge"
            );
            assert!(row_text(&body[2]).contains("listing"), "the prompt row");
            // The list fills the pane: its footer on the frame's last row inside.
            assert!(
                row_text(&body[46]).contains("Esc close"),
                "{kind:?}: the footer"
            );
        }
    }

    #[test]
    fn the_file_box_splits_side_by_side_stacked_or_not_at_all() {
        use crate::explorer::finder::{Finder, FinderKind};
        let now = Instant::now();
        let mut v = viewer(5);
        v.finder = Some(Finder::new(FinderKind::File));
        v.mode = Mode::Finder;
        let has = |body: &[Vec<Segment>], c: char| body.iter().any(|r| row_text(r).contains(c));
        v.resize(200, 50);
        let side = v.frame(now).body;
        assert!(has(&side, '┬') && has(&side, '┴'), "a divider down the box");
        assert!(!has(&side, '├'));
        v.resize(110, 50);
        let stacked = v.frame(now).body;
        assert!(
            has(&stacked, '├') && has(&stacked, '┤'),
            "a divider across the box"
        );
        assert!(!has(&stacked, '┬'));
        v.resize(80, 24);
        let alone = v.frame(now).body;
        assert!(has(&alone, '╭'), "the box is drawn");
        assert!(!has(&alone, '┬') && !has(&alone, '├'), "the list alone");
    }

    #[test]
    fn scroll_keys_move_and_clamp() {
        let now = Instant::now();
        let mut v = viewer(100);
        assert_eq!(v.handle(&Key::named("j"), now), Outcome::Paint);
        assert_eq!(v.top, 1);
        v.handle(&Key::named("G"), now);
        assert_eq!(v.top, v.max_top());
        v.handle(&Key::named("j"), now);
        assert_eq!(v.top, v.max_top());
        v.handle(&Key::named("g"), now);
        assert_eq!(v.top, 0);
        v.handle(&Key::named("k"), now);
        assert_eq!(v.top, 0);
    }

    #[test]
    fn help_shows_and_any_key_closes_it() {
        let now = Instant::now();
        let mut v = viewer(10);
        v.handle(&Key::named("?"), now);
        assert!(
            v.frame(now)
                .body
                .iter()
                .any(|r| row_text(r).contains("scroll one line"))
        );
        assert_eq!(v.handle(&Key::named("q"), now), Outcome::Paint);
        assert!(
            !v.frame(now)
                .body
                .iter()
                .any(|r| row_text(r).contains("scroll one line"))
        );
        assert_eq!(v.handle(&Key::named("q"), now), Outcome::Quit);
    }

    #[test]
    fn help_lists_the_folder_keys_and_fits_80_columns() {
        let keys: Vec<&str> = HELP
            .iter()
            .flat_map(|(_, keys)| keys.iter().map(|(k, _)| *k))
            .collect();
        for k in ["Tab", "t", "o", "p", "s /", "l h"] {
            assert!(keys.contains(&k), "help lacks {k}");
        }
        let widest = help_rows()
            .iter()
            .map(|r| segments_width(r))
            .max()
            .unwrap_or(0);
        assert!(widest + 2 <= 80, "help box is {} columns", widest + 2);
    }

    #[test]
    fn escape_says_how_to_quit_and_the_status_bar_fills_the_row() {
        let now = Instant::now();
        let mut v = viewer(10);
        v.handle(&Key::named("escape"), now);
        let status = row_text(&v.frame(now).status);
        assert!(status.contains(ESC_HINT));
        assert!(status.ends_with("?:help  q:quit "));
        assert_eq!(text_width(&status), 80);
        assert!(
            !row_text(&v.frame(now + Duration::from_millis(NOTE_MS + 1)).status).contains(ESC_HINT)
        );
    }

    #[test]
    fn a_resize_keeps_the_reading_position() {
        let now = Instant::now();
        let mut v = viewer(100);
        for _ in 0..30 {
            v.handle(&Key::named("j"), now);
        }
        let before = v.top_position();
        v.resize(50, 30);
        assert_eq!(v.top_position().map(|p| p.line), before.map(|p| p.line));
    }

    fn key(name: &str, ctrl: bool) -> Key {
        Key::Key {
            name: name.into(),
            ctrl,
            alt: false,
            shift: false,
        }
    }

    #[test]
    fn a_remapped_key_acts_as_the_key_it_stands_for_but_not_with_ctrl() {
        let mut v = viewer(5);
        let keys = [("x".to_string(), "q".to_string())].into_iter().collect();
        v.configure(true, None, keys);
        let now = Instant::now();
        assert_eq!(v.handle(&key("x", true), now), Outcome::Ignore);
        assert_eq!(v.handle(&key("x", false), now), Outcome::Quit);
    }

    #[test]
    fn ctrl_f_and_ctrl_b_page_like_pgdn_and_pgup() {
        let now = Instant::now();
        let mut v = viewer(200);
        v.handle(&key("f", true), now);
        let paged = v.top;
        assert!(paged > 0);
        v.handle(&key("b", true), now);
        assert_eq!(v.top, 0);
        v.handle(&Key::named("pgdn"), now);
        assert_eq!(v.top, paged);
    }

    #[test]
    fn max_width_caps_the_layout_and_the_pane_wins_when_narrower() {
        let source = "word ".repeat(60);
        let mut v = Viewer::new(
            parse_markdown(&source),
            source.clone(),
            "doc.md",
            PathBuf::from("/tmp/doc.md"),
            120,
            24,
            None,
        );
        v.configure(true, Some(60), HashMap::new());
        assert!(v.lines.iter().all(|l| l.width <= 60));
        v.configure(true, Some(10_000), HashMap::new());
        assert!(v.lines.iter().any(|l| l.width > 60));
    }

    #[test]
    fn highlighting_off_screen_waits_until_a_scroll_brings_it_on_screen() {
        use crate::highlight::worker::{BlockKey, Progress};
        let source: String = (1..=1000).map(|i| format!("line {i}\n")).collect();
        let (jobs, _rx) = std::sync::mpsc::channel();
        let mut v = Viewer::new(
            crate::document::parse_code(&source, "text"),
            source.clone(),
            "f.txt",
            PathBuf::from("/tmp/f.txt"),
            80,
            24,
            Some(Highlights::new(jobs)),
        );
        let now = Instant::now();
        let chunk = |from: usize, count: usize| Progress::Lines {
            key: BlockKey::of("x", "text"),
            from,
            lines: vec![vec![seg("x", &Style::PLAIN)]; count],
            done: false,
        };
        // Lines 1-500, from the top: what is held runs on without a gap.
        assert!(v.take_highlight(chunk(0, 500), now));
        v.set_top(500);
        // Lines 501-900 reach onto the screen (rows count from the top margin): laid out at once.
        assert!(v.take_highlight(chunk(500, 400), now));
        // Lines 901-910 are not: they wait, until the reader scrolls there.
        assert!(!v.take_highlight(chunk(900, 10), now));
        assert!(!v.skipped_highlight_on_screen());
        v.set_top(895);
        assert!(v.skipped_highlight_on_screen());
    }

    #[test]
    fn an_off_screen_chunk_is_laid_out_only_when_the_preview_asked_for_its_block() {
        use crate::highlight::worker::{BlockKey, Progress};
        let source: String = (1..=1000).map(|i| format!("line {i}\n")).collect();
        let (jobs, _rx) = std::sync::mpsc::channel();
        let mut v = Viewer::new(
            crate::document::parse_code(&source, "text"),
            source.clone(),
            "f.txt",
            PathBuf::from("/tmp/f.txt"),
            80,
            24,
            Some(Highlights::new(jobs)),
        );
        let now = Instant::now();
        // The preview's last layout missed the block "previewed".
        let highlights = v.highlights.as_ref().expect("highlights");
        highlights.lookup("previewed", "rust");
        highlights
            .request_missing(Asker::Preview)
            .expect("the thread listens");
        let chunk = |code: &str, lang: &str, from: usize, count: usize| Progress::Lines {
            key: BlockKey::of(code, lang),
            from,
            lines: vec![vec![seg("x", &Style::PLAIN)]; count],
            done: false,
        };
        // Both blocks hold lines 1-900 already: what comes runs on without a gap.
        for (code, lang) in [("document", "text"), ("previewed", "rust")] {
            v.highlights
                .as_mut()
                .expect("highlights")
                .take(chunk(code, lang, 0, 900))
                .expect("lines");
        }
        assert!(
            !v.take_highlight(chunk("document", "text", 900, 10), now),
            "the document's chunk off screen waits, preview or not"
        );
        assert!(
            v.take_highlight(chunk("previewed", "rust", 900, 10), now),
            "the preview's chunk is laid out"
        );
    }
}
