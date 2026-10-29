// The viewer's state: the laid-out document, the top row, the mode and the status note; keys
// change it and `frame` draws it as rows of segments. No terminal I/O here (see ui/run.rs).
use std::time::{Duration, Instant};

use crate::document::Doc;
use crate::highlight::worker::Progress;
use crate::layout::{LayoutOptions, Line, layout};
use crate::nav::anchor::{Anchor, anchor_at, top_for};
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
}

/// A frame: the body rows from the top, then the status bar.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub body: Vec<Vec<Segment>>,
    pub status: Vec<Segment>,
}

struct Note {
    text: String,
    until: Instant,
}

pub struct Viewer {
    doc: Doc,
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
}

/// A name for the status bar: sanitised, line breaks and tabs shown as `?`.
fn one_line(name: &str) -> String {
    sanitise(name).replace(['\t', '\n', '\r'], "?")
}

impl Viewer {
    pub fn new(
        doc: Doc,
        name: &str,
        cols: usize,
        rows: usize,
        highlights: Option<Highlights>,
    ) -> Viewer {
        let mut viewer = Viewer {
            doc,
            name: name.to_string(),
            lines: Vec::new(),
            top: 0,
            mode: Mode::Normal,
            note: None,
            cols,
            rows,
            wrap: true,
            highlights,
        };
        viewer.relayout();
        viewer
    }

    fn body_height(&self) -> usize {
        self.rows.saturating_sub(1).max(1)
    }

    fn max_top(&self) -> usize {
        self.lines.len().saturating_sub(self.body_height())
    }

    /// Lay the document out again at the current width, keeping the same content at the top.
    fn relayout(&mut self) {
        let anchor = anchor_at(&self.lines, self.top);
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
        if let Some(Err(e)) = requested {
            self.notify(&format!("highlighting stopped: {e}"), 4000, Instant::now());
        }
    }

    /// Lay out again with what has been highlighted since.
    pub fn refresh(&mut self) {
        self.relayout();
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
        self.relayout();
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

    pub fn notify(&mut self, text: &str, ms: u64, now: Instant) {
        self.note = Some(Note {
            text: text.to_string(),
            until: now + Duration::from_millis(ms),
        });
    }

    /// When the status note goes, if one shows.
    pub fn note_expiry(&self) -> Option<Instant> {
        self.note.as_ref().map(|n| n.until)
    }

    /// Drop a note whose time is up; true when one went.
    pub fn expire_note(&mut self, now: Instant) -> bool {
        match &self.note {
            Some(note) if note.until <= now => {
                self.note = None;
                true
            }
            _ => false,
        }
    }

    fn scroll_to(&mut self, top: isize) -> Outcome {
        self.top = top.clamp(0, self.max_top() as isize) as usize;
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
                self.notify(ESC_HINT, NOTE_MS, now);
                Outcome::Paint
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

    pub fn frame(&self, now: Instant) -> Frame {
        let h = self.body_height();
        let mut body: Vec<Vec<Segment>> = self
            .lines
            .iter()
            .skip(self.top)
            .take(h)
            .map(|l| l.segs.clone())
            .collect();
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
        let right = format!(" {pct}%  ?:help  q:quit ");
        let note = match &self.note {
            Some(n) if n.until > now => one_line(&n.text),
            _ => String::new(),
        };
        let msg = if note.is_empty() {
            String::new()
        } else {
            format!(" {note} ")
        };
        let used = text_width(&name) + text_width(&right) + text_width(&msg);
        let gap = cols.saturating_sub(used);
        // Past the width the painter cuts the row by cells, never inside a character.
        vec![
            seg(name, &theme::STATUS_KEY),
            seg(msg, &theme::STATUS_BAR),
            seg(" ".repeat(gap), &theme::STATUS_BAR),
            seg(right, &theme::STATUS_BAR),
        ]
    }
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
        Viewer::new(parse_markdown(&source), "doc.md", 80, 24, None)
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
