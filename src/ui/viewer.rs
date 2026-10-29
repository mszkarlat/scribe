// The viewer's state: the laid-out document, the top row, the mode and the status note; keys
// change it and `frame` draws it as rows of segments. No terminal I/O here (see ui/run.rs).
use std::time::{Duration, Instant};

use crate::document::Doc;
use crate::highlight::worker::Progress;
use crate::layout::{LayoutOptions, Line, layout};
use crate::nav::anchor::{Anchor, anchor_at, top_for};
use crate::nav::changes::{
    ChangeMarks, ChangeNote, MarkKind, NoMarks, change_marks, change_status, mark_glyph,
    no_marks_message, step_message, step_target, summarize, where_of,
};
use crate::nav::diff::{Hunk, diff_lines, map_old_line};
use crate::nav::state::SavedPosition;
use crate::style::text::{Segment, Style, sanitise, seg, segments_width, text_width};
use crate::style::theme;
use crate::term::input::{Key, WheelDir};

use super::highlights::Highlights;

/// Shown when Esc has nothing to dismiss: Esc never quits, so say which keys do.
pub const ESC_HINT: &str = "press q to quit";
/// Layout margin, cells each side.
const MARGIN: usize = 2;
/// How long a status note shows by default.
pub const NOTE_MS: u64 = 2000;

/// One heading of the help and its keys, as (keys, what they do). A description is at most 49
/// characters, so the box fits 80 columns.
const HELP: &[(&str, &[(&str, &str)])] = &[
    (
        "Move",
        &[
            ("j k ↓ ↑", "scroll one line"),
            ("J K", "half page, down / up"),
            ("space b PgDn PgUp", "page, down / up"),
            ("g G Home End", "top / bottom"),
            ("o [ ]", "outline (in the file); previous / next heading"),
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
            ("c", "copy the whole file (its text as on disk)"),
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
            ("{ }", "previous / next change (the current one on grey)"),
            ("r", "reload the file"),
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
                "clear a number, selection, search, d / D, marks; close",
            ),
            ("q Ctrl-C", "quit"),
        ],
    ),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Help,
}

/// What a key asks of the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
}

/// How long a change is highlighted.
const FLASH: Duration = Duration::from_millis(1500);

pub struct Viewer {
    doc: Doc,
    /// The text `doc` was parsed from: changes are diffed against it.
    source: String,
    /// What the status bar calls the document.
    name: String,
    lines: Vec<Line>,
    top: usize,
    mode: Mode,
    note: Option<Note>,
    cols: usize,
    rows: usize,
    wrap: bool,
    /// Highlighted code blocks, when a highlight thread runs.
    highlights: Option<Highlights>,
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
        cols: usize,
        rows: usize,
        highlights: Option<Highlights>,
    ) -> Viewer {
        let mut viewer = Viewer {
            doc,
            source,
            name: name.to_string(),
            lines: Vec::new(),
            top: 0,
            mode: Mode::Normal,
            note: None,
            cols,
            rows,
            wrap: true,
            highlights,
            follow: Follow::Off,
            jump: false,
            changes: None,
            marks: None,
            flash_hunks: None,
            flash_marks: None,
            flash_until: None,
            change_current: None,
            no_marks: NoMarks::Unchanged,
        };
        viewer.relayout(None);
        viewer
    }

    fn body_height(&self) -> usize {
        self.rows.saturating_sub(1).max(1)
    }

    fn max_top(&self) -> usize {
        self.lines.len().saturating_sub(self.body_height())
    }

    /// Lay the document out again, keeping the same content at the top (its source line moved by
    /// `map_line` across an edit), at the end in follow mode, and the change markers mapped on.
    fn relayout(&mut self, map_line: Option<&dyn Fn(usize) -> usize>) {
        let anchor = anchor_at(&self.lines, self.top).map(|a| match map_line {
            Some(map) => Anchor {
                line: map(a.line),
                ..a
            },
            None => a,
        });
        let highlights = self.highlights.as_ref();
        let lookup = |code: &str, lang: &str| highlights.and_then(|h| h.lookup(code, lang));
        let options = LayoutOptions {
            width: self.cols,
            margin: MARGIN,
            wrap: self.wrap,
            highlight: Some(&lookup),
        };
        let lines = layout(&self.doc, &options);
        let requested = highlights.map(Highlights::request_missing);
        self.lines = lines;
        if let Some(anchor) = anchor {
            self.top = top_for(&self.lines, &anchor);
        }
        self.top = self.top.min(self.max_top());
        // Follow mode stays at the end through every layout: file change, highlight, resize, r.
        if self.follow == Follow::On {
            self.top = self.max_top();
        }
        self.marks = self.changes.as_ref().map(|h| change_marks(&self.lines, h));
        self.flash_marks = self
            .flash_hunks
            .as_ref()
            .map(|h| change_marks(&self.lines, h));
        if let Some(Err(e)) = requested {
            self.notify(&format!("highlighting stopped: {e}"), 4000, Instant::now());
        }
    }

    /// Lay out again with what has been highlighted since.
    pub fn refresh(&mut self) {
        self.relayout(None);
    }

    /// The highlight thread's progress; true when the document should be laid out again.
    pub fn take_highlight(&mut self, progress: Progress, now: Instant) -> bool {
        let Some(highlights) = self.highlights.as_mut() else {
            return false;
        };
        match highlights.take(progress) {
            Ok(changed) => changed,
            Err(e) => {
                self.notify(&format!("highlighting stopped on a line: {e}"), 4000, now);
                true
            }
        }
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        if (cols, rows) == (self.cols, self.rows) {
            return;
        }
        self.cols = cols;
        self.rows = rows;
        self.relayout(None);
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

    /// The line `e` opens at: the source line at the top of the screen.
    pub fn edit_line(&self) -> usize {
        anchor_at(&self.lines, self.top)
            .map(|a| a.line)
            .unwrap_or(1)
    }

    pub fn notify(&mut self, text: &str, ms: u64, now: Instant) {
        self.note = Some(Note {
            text: NoteText::Plain(text.to_string()),
            until: now + Duration::from_millis(ms),
        });
    }

    /// When something on screen goes by itself: the status note, or the change flash.
    pub fn next_expiry(&self) -> Option<Instant> {
        [self.note.as_ref().map(|n| n.until), self.flash_until]
            .into_iter()
            .flatten()
            .min()
    }

    /// Drop a note or flash whose time is up; true when something went.
    pub fn expire(&mut self, now: Instant) -> bool {
        let mut went = false;
        if self.note.as_ref().is_some_and(|n| n.until <= now) {
            self.note = None;
            went = true;
        }
        if self.flash_until.is_some_and(|until| until <= now) {
            self.stop_flash();
            went = true;
        }
        went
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
        let busy = self.mode != Mode::Normal;
        let hunks = self.take_content(doc, source);
        if !hunks.is_empty() {
            if !busy {
                self.jump_to_change();
            }
            self.flash_until = Some(now + FLASH);
        }
        self.notify_change(lead, short, &hunks, 3000, now);
    }

    /// Show new content: diff it against what is on screen, lay out with the reading anchor
    /// carried across the edit, and replace the markers. Identical content leaves the markers
    /// alone. The hunks ([] for no change).
    pub fn take_content(&mut self, doc: Doc, source: String) -> Vec<Hunk> {
        let hunks = diff_lines(&self.source, &source);
        self.doc = doc;
        self.source = source;
        if hunks.is_empty() {
            self.relayout(None);
            return hunks;
        }
        self.changes = Some(hunks.clone());
        self.flash_hunks = Some(hunks.clone());
        self.change_current = None;
        let map = |line: usize| map_old_line(&hunks, line);
        self.relayout(Some(&map));
        if self.marks.as_ref().is_none_or(|m| m.targets.is_empty()) {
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
        });
    }

    /// Jump mode: bring the first change into view, a third of the way down, unless part of it
    /// already is on screen.
    fn jump_to_change(&mut self) {
        if !self.jump || self.mode != Mode::Normal {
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

    /// `{` / `}`: go to the previous / next change, wrapping around.
    fn step_change(&mut self, forward: bool, now: Instant) -> Outcome {
        let targets = self
            .marks
            .as_ref()
            .map(|m| m.targets.clone())
            .unwrap_or_default();
        let Some((index, wrapped)) = step_target(
            &targets,
            self.change_current,
            self.top,
            self.body_height(),
            forward,
        ) else {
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

    pub fn handle(&mut self, key: &Key, now: Instant) -> Outcome {
        match key {
            Key::Wheel { dir, .. } => self.wheel(*dir),
            Key::Key { name, ctrl, alt } => self.key(name, *ctrl, *alt, now),
            Key::Mouse { .. } | Key::Paste(_) | Key::Reply(_) => Outcome::Ignore,
        }
    }

    fn wheel(&mut self, dir: WheelDir) -> Outcome {
        if self.mode == Mode::Help {
            return Outcome::Ignore;
        }
        let top = self.top as isize;
        match dir {
            WheelDir::Down => self.scroll_to(top + 3),
            WheelDir::Up => self.scroll_to(top - 3),
            WheelDir::Left | WheelDir::Right => Outcome::Ignore,
        }
    }

    fn key(&mut self, name: &str, ctrl: bool, alt: bool, now: Instant) -> Outcome {
        if ctrl && name == "c" {
            return Outcome::Quit;
        }
        if self.mode == Mode::Help {
            self.mode = Mode::Normal;
            return Outcome::Paint;
        }
        // Alt and Ctrl plus a letter are not the plain letter (Ctrl-Q must not quit).
        if alt || ctrl {
            return Outcome::Ignore;
        }
        let top = self.top as isize;
        let h = self.body_height() as isize;
        match name {
            "q" => Outcome::Quit,
            "escape" => {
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
            "b" | "pgup" => self.scroll_to(top - h),
            "g" | "home" => self.scroll_to(0),
            "G" | "end" => self.scroll_to(self.max_top() as isize),
            "?" => {
                self.mode = Mode::Help;
                Outcome::Paint
            }
            "F" => self.toggle_follow(now),
            "z" => self.toggle_jump(now),
            "}" => self.step_change(true, now),
            "{" => self.step_change(false, now),
            "r" => Outcome::Reload,
            "e" => Outcome::Edit,
            "D" => self.say(
                "D lists changed files when browsing a folder (scribe DIR)",
                now,
            ),
            "d" => self.say(
                "d marks changes against git when browsing a folder (scribe DIR)",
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

    /// Row `i` as drawn: the change flash and current change over it, and its margin marker.
    fn row(&self, i: usize, flashing: bool) -> Vec<Segment> {
        let line = &self.lines[i];
        let current = self
            .change_current
            .and_then(|c| self.marks.as_ref()?.targets.get(c).copied());
        let on_current = current.is_some_and(|t| i >= t.first && i <= t.last);
        // The last overlay that covers the row wins, laid over the text's own style.
        let mut overlay: Option<&Style> = None;
        if flashing
            && self.flash_marks.as_ref().and_then(|m| m.rows.get(&i)) == Some(&MarkKind::Change)
            && line.width > 0
        {
            overlay = Some(&theme::CHANGE_FLASH);
        }
        if on_current && line.width > 0 {
            overlay = Some(&theme::CHANGE_CURRENT);
        }
        let mut segs: Vec<Segment> = match overlay {
            Some(over) => line
                .segs
                .iter()
                .map(|s| seg(s.text.clone(), &s.style.merge(over)))
                .collect(),
            None => line.segs.clone(),
        };
        if let Some(kind) = self.marks.as_ref().and_then(|m| m.rows.get(&i)).copied() {
            let base = if kind == MarkKind::Change {
                theme::CHANGE_MARK
            } else {
                theme::DELETE_MARK
            };
            let style = Style {
                bold: on_current,
                ..base
            };
            segs = with_gutter(segs, mark_glyph(kind), &style);
        }
        segs
    }

    pub fn frame(&self, now: Instant) -> Frame {
        let h = self.body_height();
        let flashing = self.flash_until.is_some_and(|until| until > now);
        let end = (self.top + h).min(self.lines.len());
        let mut body: Vec<Vec<Segment>> = (self.top..end).map(|i| self.row(i, flashing)).collect();
        if self.mode == Mode::Help {
            draw_box(&mut body, &help_rows(), self.cols, h);
        }
        Frame {
            body,
            status: self.status_bar(now),
        }
    }

    fn status_bar(&self, now: Instant) -> Vec<Segment> {
        let cols = self.cols;
        let max_top = self.max_top();
        let pct = if max_top == 0 {
            100
        } else {
            ((self.top as f64 / max_top as f64) * 100.0).round() as usize
        };
        let name = format!(" {} ", one_line(&self.name));
        let follow = match self.follow {
            Follow::On => " FOLLOW ",
            Follow::Paused => " follow paused ",
            Follow::Off => "",
        };
        let jump = if self.jump { " JUMP " } else { "" };
        let right = format!(" {pct}%  ?:help  q:quit ");
        let fixed = text_width(&name) + text_width(follow) + text_width(jump) + text_width(&right);
        let note = match &self.note {
            Some(n) if n.until > now => match &n.text {
                NoteText::Plain(text) => one_line(text),
                NoteText::Change(change) => {
                    let place = match &self.marks {
                        Some(m) if change.summary.is_some() => {
                            where_of(&m.targets, self.top, self.body_height())
                        }
                        _ => "",
                    };
                    let worded = ChangeNote {
                        place,
                        ..change.clone()
                    };
                    one_line(&change_status(&worded, cols.saturating_sub(fixed + 2)))
                }
            },
            _ => String::new(),
        };
        let msg = if note.is_empty() {
            String::new()
        } else {
            format!(" {note} ")
        };
        let gap = cols.saturating_sub(fixed + text_width(&msg));
        // Past the width the painter cuts the row by cells, never inside a character.
        vec![
            seg(name, &theme::STATUS_KEY),
            seg(follow, &theme::STATUS_KEY),
            seg(jump, &theme::STATUS_KEY),
            seg(msg, &theme::STATUS_BAR),
            seg(" ".repeat(gap), &theme::STATUS_BAR),
            seg(right, &theme::STATUS_BAR),
        ]
    }
}

/// The row with its first cell replaced by `glyph` in `style` (the margin's first cell).
fn with_gutter(segs: Vec<Segment>, glyph: &str, style: &Style) -> Vec<Segment> {
    let mut out = vec![seg(glyph, style)];
    let mut skipped = false;
    for s in segs {
        if skipped {
            out.push(s);
            continue;
        }
        let mut chars = s.text.chars();
        chars.next();
        skipped = true;
        let rest: String = chars.collect();
        if !rest.is_empty() {
            out.push(seg(rest, &s.style));
        }
    }
    out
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
    for (i, line) in boxed.into_iter().enumerate() {
        let r = top_row + i;
        while body.len() <= r {
            body.push(Vec::new());
        }
        let mut row = vec![seg(" ".repeat(left), &Style::PLAIN)];
        row.extend(line);
        body[r] = row;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::parse_markdown;

    fn viewer(lines: usize) -> Viewer {
        let source: String = (0..lines).map(|i| format!("Paragraph {i}.\n\n")).collect();
        Viewer::new(
            parse_markdown(&source),
            source.clone(),
            "doc.md",
            80,
            24,
            None,
        )
    }

    fn row_text(row: &[Segment]) -> String {
        row.iter().map(|s| s.text.as_str()).collect()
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
}
