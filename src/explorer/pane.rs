// The explorer pane on the left of browse mode: a cursor over the file tree, its keys, and its
// rows. Listings that run git or walk the disk (changed files, the content search, every file for
// `p`, what git ignores) run on the caller's threads: the pane hands out a `Ticket` for each, and
// takes the result back only from the newest one.
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::nav::changes::group_thousands;
use crate::style::text::{
    Segment, Style, fit_text, graphemes, sanitise, seg, segments_width, text_width,
    truncate_segments,
};
use crate::style::theme;

use super::files::{FileScope, Ignored, ignored_at};
use super::finder::{FinderKind, Listed};
use super::grep::GrepResult;
use super::icons::icon_for;
use super::status::{ChangeKind, ChangeList, ChangedFile, LineCount, Pathspec};
use super::tree::{DiskFs, FileTree, RowKind, TreeRow};

/// What a key or click in the explorer asks the viewer to do.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExplorerAction {
    /// Show this file in the viewer (the cursor landed on it).
    pub preview: Option<PathBuf>,
    /// Move the focus to the viewer (Enter or `→` on a file).
    pub focus_viewer: bool,
    /// Go to the previous (-1) or next (1) change in the document: a click on the arrows in `d`.
    pub step: Option<isize>,
}

impl ExplorerAction {
    fn preview(path: &Path) -> ExplorerAction {
        ExplorerAction {
            preview: Some(path.to_path_buf()),
            ..ExplorerAction::default()
        }
    }

    fn focus_viewer() -> ExplorerAction {
        ExplorerAction {
            focus_viewer: true,
            ..ExplorerAction::default()
        }
    }

    fn step(dir: isize) -> ExplorerAction {
        ExplorerAction {
            step: Some(dir),
            ..ExplorerAction::default()
        }
    }
}

/// The shown file's changes, for the `d` banner: how many, which one `{` / `}` last went to, and
/// the lines they add and remove, from the file as shown (None when it is not diffed as text:
/// the listing's count is used).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChangeCount {
    pub total: usize,
    pub current: Option<usize>,
    pub lines: Option<LineCount>,
}

/// A listing handed to the caller to run. Setting `cancel` stops the work (the pane sets it when
/// a newer request, or `stop_listing`, supersedes this one).
#[derive(Clone, Debug)]
pub struct Ticket {
    id: u64,
    pub cancel: Arc<AtomicBool>,
}

impl Ticket {
    /// A ticket numbered `id`, not stopped: ids are compared only within the one that issues them.
    pub(super) fn new(id: u64) -> Ticket {
        Ticket {
            id,
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }
}

/// One scope's file list for the finder, and the listing running for it.
#[derive(Debug, Default)]
struct FileListing {
    list: Option<Listed>,
    ticket: Option<Ticket>,
    /// The folders were read again since the listing running (or the list held) began: list once
    /// more. A refresh never stops a listing, so a steady stream of changes cannot starve it.
    stale: bool,
}

/// What became of a listing's result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fetched {
    Shown,
    /// A later request, or a stop, replaced it: nothing changed.
    Superseded,
    /// The folder is not in a git work tree: the mode turned itself off.
    NotGit,
    /// A changes listing asked for by `relist_changes` found what is shown already.
    Unchanged,
}

/// The `d` banner, and the arrows under it: a click on one steps through the document's changes.
const DIFF_LABEL: &str = "File Diff";
const ARROWS_GAP: usize = 2;
/// Cells a header row's text keeps before the line counts after it are dropped.
const HEADER_MIN_TEXT: usize = 6;

/// A name as one row: control characters removed (ESC included), and line breaks and tabs,
/// which `sanitise` keeps for documents, shown as `?`.
pub fn one_line(name: &str) -> String {
    sanitise(name).replace(['\t', '\n', '\r'], "?")
}

/// Segments drawn exactly `width` cells wide: cut with '…' or padded, in the row's `style`.
fn marked_line(segs: Vec<Segment>, style: &Style, width: usize) -> Vec<Segment> {
    let mut out = if segments_width(&segs) > width {
        let mut cut = truncate_segments(&segs, width.saturating_sub(1));
        if width > 0 {
            cut.push(seg("…", style));
        }
        cut
    } else {
        segs
    };
    let pad = width.saturating_sub(segments_width(&out));
    out.push(seg(" ".repeat(pad), style));
    out
}

/// The banner in `d`: " File Diff (5)" for five changes, " File Diff (2/5)" once `{` / `}` went
/// to the second; for picked commits, " Diff a1b2c3d (5)" or " Diff a1b2c3d to e4f5a6b (5)".
fn diff_banner(span: Option<&str>, count: Option<ChangeCount>) -> String {
    let label = match span {
        Some(span) => format!("Diff {span}"),
        None => DIFF_LABEL.to_string(),
    };
    match count {
        None => format!(" {label}"),
        Some(ChangeCount {
            total,
            current: Some(c),
            ..
        }) => format!(" {label} ({}/{total})", c + 1),
        Some(ChangeCount {
            total,
            current: None,
            ..
        }) => format!(" {label} ({total})"),
    }
}

/// " +12 -3": the lines added in the added colour, those removed in the deleted one.
pub fn line_count_segments(lines: LineCount) -> Vec<Segment> {
    vec![
        seg(
            format!(" +{}", group_thousands(lines.added)),
            &theme::explorer_status(ChangeKind::A),
        ),
        seg(
            format!(" -{}", group_thousands(lines.removed)),
            &theme::explorer_status(ChangeKind::D),
        ),
    ]
}

/// A header row exactly `width` cells: `text` in `style`, then `tail` right after it. The text is
/// cut to keep the tail; with too little room for both, the tail goes.
fn header_line(text: &str, style: &Style, tail: Vec<Segment>, width: usize) -> Vec<Segment> {
    let tail_width = segments_width(&tail);
    let tail_fits = !tail.is_empty() && tail_width + HEADER_MIN_TEXT <= width;
    let text_room = if tail_fits { width - tail_width } else { width };
    let mut row = vec![seg(fit_text(text, text_room), style)];
    if tail_fits {
        row.extend(tail);
    }
    let pad = width.saturating_sub(segments_width(&row));
    row.push(seg(" ".repeat(pad), style));
    row
}

/// The arrows' labels: "↑ prev" / "↓ next" when they fit in `width`, else "↑" / "↓".
fn arrow_labels(width: usize) -> (&'static str, &'static str) {
    let full = 1 + 2 * text_width("↑ prev") + ARROWS_GAP;
    if full <= width {
        ("↑ prev", "↓ next")
    } else {
        ("↑", "↓")
    }
}

/// The arrows row under the `d` banner, for `width` cells: " ↑ prev  ↓ next".
fn arrows_row(width: usize) -> String {
    let (prev, next) = arrow_labels(width);
    format!(" {prev}{}{next}", " ".repeat(ARROWS_GAP))
}

/// Which arrow column `col` of the arrows row is on; none in the gap or past them.
fn arrow_at(col: usize, width: usize) -> ExplorerAction {
    let (prev, next) = arrow_labels(width);
    let prev_start = 1;
    let prev_end = prev_start + text_width(prev);
    let next_start = prev_end + ARROWS_GAP;
    if (prev_start..prev_end).contains(&col) {
        return ExplorerAction::step(-1);
    }
    if (next_start..next_start + text_width(next)).contains(&col) {
        return ExplorerAction::step(1);
    }
    ExplorerAction::default()
}

/// Each row's tree lines from its depth, as Neovim's snacks explorer draws them: per folder above
/// it, `│ ` while that folder has entries further down, else blanks; then `├╴`, or `└╴` on the
/// last entry of its folder. Two cells per level. One backward pass over all the rows, since a
/// row's next sibling may be scrolled out of view.
pub fn guides(depths: &[usize]) -> Vec<String> {
    // `later[d]`: a row at depth d comes further down, before any row shallower than d.
    let mut later: Vec<bool> = Vec::new();
    let mut out: Vec<String> = vec![String::new(); depths.len()];
    for (i, &depth) in depths.iter().enumerate().rev() {
        later.resize(depth + 1, false);
        let mut text = String::new();
        for &more in &later[..depth] {
            text.push_str(if more { "│ " } else { "  " });
        }
        text.push_str(if later[depth] { "├╴" } else { "└╴" });
        out[i] = text;
        later[depth] = true;
    }
    out
}

/// The last `cells` cells of `segs`, never splitting a character.
fn last_cells(segs: &[Segment], cells: usize) -> Vec<Segment> {
    let mut out: Vec<Segment> = Vec::new();
    let mut left = cells;
    for s in segs.iter().rev() {
        if left == 0 {
            break;
        }
        let mut kept: Vec<&str> = Vec::new();
        for (g, w) in graphemes(&s.text).into_iter().rev() {
            if w > left {
                left = 0;
                break;
            }
            kept.push(g);
            left -= w;
        }
        if !kept.is_empty() {
            kept.reverse();
            out.insert(0, seg(kept.concat(), &s.style));
        }
    }
    out
}

/// A tree row's own look, before any mark of the explorer's (ignored, changed, shown, cursor):
/// folders blue, dotfiles dim, error rows red.
pub fn row_style(r: &TreeRow) -> Style {
    match r.kind {
        RowKind::Dir => theme::EXPLORER_DIR,
        RowKind::Error => theme::EXPLORER_ERROR,
        RowKind::File if r.name.starts_with('.') => theme::EXPLORER_HIDDEN,
        RowKind::File => Style::PLAIN,
    }
}

/// A tree row exactly `cells` wide, in `style`: a space, the `guide`, a folder's `▸` / `▾`, the
/// icon (with `icons`), and the name, cut in the middle when too wide (a file's extension kept).
/// Drawn by the explorer and by the project box's preview.
pub fn row_cells(
    r: &TreeRow,
    guide: &str,
    style: &Style,
    icons: bool,
    on_cursor: bool,
    cells: usize,
) -> Vec<Segment> {
    let arrow = match (r.kind, r.open) {
        (RowKind::Dir, true) => "▾ ",
        (RowKind::Dir, false) => "▸ ",
        _ => "  ",
    };
    let guide_style = if on_cursor {
        style
    } else {
        &theme::EXPLORER_GUIDE
    };
    let mut head = vec![seg(" ", style), seg(guide, guide_style), seg(arrow, style)];
    if icons {
        head.push(icon_segment(r, style, on_cursor));
    }
    let room = cells.saturating_sub(segments_width(&head));
    let name = one_line(&r.name);
    let keep_end = if r.kind == RowKind::File {
        extension_cells(&name)
    } else {
        0
    };
    head.extend(fit_name(&[seg(name, style)], room, keep_end, style));
    marked_line(head, style, cells)
}

/// A row's icon and the space after it, in the icon's colour unless under the cursor.
fn icon_segment(row: &TreeRow, style: &Style, on_cursor: bool) -> Segment {
    let icon = icon_for(row);
    let text = format!("{} ", icon.glyph);
    match icon.color {
        Some(color) if !on_cursor => seg(
            text,
            &Style {
                fg: Some(color),
                ..style.clone()
            },
        ),
        _ => seg(text, style),
    }
}

/// A name's segments in at most `width` cells. Too wide, it is cut in the middle with '…', so its
/// end stays: at least `keep_end` cells (a file's extension) and two fifths of the room, the start
/// taking the rest. Too narrow for that, it is cut at the end.
pub fn fit_name(segs: &[Segment], width: usize, keep_end: usize, style: &Style) -> Vec<Segment> {
    if segments_width(segs) <= width {
        return segs.to_vec();
    }
    let room = width.saturating_sub(1);
    if room < 4 {
        let mut out = truncate_segments(segs, room);
        out.push(seg("…", style));
        return out;
    }
    let tail = (room - 2).min(keep_end.max((room * 2).div_ceil(5)));
    let end = last_cells(segs, tail);
    let mut out = truncate_segments(segs, room - segments_width(&end));
    out.push(seg("…", style));
    out.extend(end);
    out
}

/// Cells a file name's extension takes (`.ts`), dot included; 0 without one.
fn extension_cells(name: &str) -> usize {
    match name.rfind('.') {
        Some(dot) if dot > 0 => text_width(&name[dot..]),
        _ => 0,
    }
}

/// A README in the root folder is what a folder is opened at.
fn is_readme(name: &str) -> bool {
    let lower = name.to_lowercase();
    let Some(rest) = lower.strip_prefix("readme") else {
        return false;
    };
    rest.is_empty()
        || matches!(
            rest,
            ".md" | ".markdown" | ".mdown" | ".mkd" | ".mkdn" | ".txt" | ".rst"
        )
}

#[derive(PartialEq)]
struct Changes {
    /// The commit compared against (None before the first commit).
    base: Option<String>,
    by_path: HashMap<PathBuf, ChangedFile>,
    partial: bool,
}

struct GrepHits {
    /// Relative paths, in git's order.
    paths: Vec<String>,
    /// Lines matched, by absolute path.
    counts: HashMap<PathBuf, usize>,
    partial: bool,
}

pub struct Explorer {
    tree: FileTree,
    /// Index of the cursor row in the tree's rows.
    cursor: usize,
    /// The first tree row drawn (the row under the header).
    scroll: usize,
    /// Draw a Nerd Font icon before each name (the `icons` setting).
    icons: bool,
    next_ticket: u64,
    /// The changed-files mode (`c`): on from the request, also while its listing runs.
    changes_wanted: bool,
    /// The changed files; None until listed, and with the mode off.
    changes: Option<Changes>,
    changes_ticket: Option<Ticket>,
    /// The listing in flight came from `relist_changes`, covering these files: its result is
    /// merged into the list shown, and the same list again is `Unchanged`.
    changes_merge: Option<Pathspec>,
    /// The changed-files mode also marks each file against HEAD (`d`, not `c`).
    pub marked: bool,
    /// What `c` / `d` compare, as `commits::Span::label` names it (`b`); None: HEAD against the
    /// work tree.
    pub span_label: Option<String>,
    /// The content search's text; None with none.
    grep_text: Option<String>,
    /// The last search's matching files, kept while the next search runs.
    grep_hits: Option<GrepHits>,
    grep_ticket: Option<Ticket>,
    /// The files under the root for the find-a-file box, one listing per scope: each listed the
    /// first time the box asks for it (the usual files of a git work tree as soon as git's ignored
    /// paths land, before it asks), again after `refresh`.
    usual_files: FileListing,
    all_files: FileListing,
    /// What git ignores under the root (relative paths), drawn dim.
    ignored: HashSet<String>,
    ignored_ticket: Option<Ticket>,
    /// Asked for again while a lookup ran: look again once it lands.
    ignored_again: bool,
    /// Bumped when the root or the ignored paths change: the folder watcher is told then.
    watch_version: u64,
    /// A git listing found the root in a work tree: the mode bar shows.
    in_git: bool,
    /// The root's usual files were prefetched (or tried to be): once per root, so a failing git
    /// is not run again on every change on disk.
    prefetched: bool,
}

/// Supersede a ticket: its work stops and its result will be dropped.
fn cancel(ticket: &mut Option<Ticket>) {
    if let Some(t) = ticket.take() {
        t.cancel.store(true, Ordering::SeqCst);
    }
}

/// Whether `held` is the ticket `got` (and so its result is current); clears it when it is.
pub(super) fn is_current(held: &mut Option<Ticket>, got: &Ticket) -> bool {
    if held.as_ref().is_some_and(|t| t.id == got.id) {
        *held = None;
        return true;
    }
    false
}

impl Explorer {
    /// Whether rows get a Nerd Font icon (the `icons` setting).
    pub fn icons(&self) -> bool {
        self.icons
    }

    pub fn new(root: PathBuf, icons: bool) -> Explorer {
        Explorer {
            tree: FileTree::new(root, Box::new(DiskFs)),
            cursor: 0,
            scroll: 0,
            icons,
            next_ticket: 0,
            changes_wanted: false,
            changes: None,
            changes_ticket: None,
            changes_merge: None,
            marked: false,
            span_label: None,
            grep_text: None,
            grep_hits: None,
            grep_ticket: None,
            usual_files: FileListing::default(),
            all_files: FileListing::default(),
            ignored: HashSet::new(),
            ignored_ticket: None,
            ignored_again: false,
            watch_version: 1,
            in_git: false,
            prefetched: false,
        }
    }

    pub fn tree(&self) -> &FileTree {
        &self.tree
    }

    pub fn tree_mut(&mut self) -> &mut FileTree {
        &mut self.tree
    }

    pub fn root(&self) -> &Path {
        self.tree.root()
    }

    fn ticket(&mut self) -> Ticket {
        self.next_ticket += 1;
        Ticket::new(self.next_ticket)
    }

    /// Browse another folder (a `!` command that ended in a `cd`): a fresh tree with every folder
    /// closed, the cursor at the top, nothing ignored until the ignored lookup runs again. The
    /// changed-files mode and a content search stay on: the caller lists the new folder's.
    pub fn set_root(&mut self, root: PathBuf) {
        self.stop_listing();
        cancel(&mut self.changes_ticket);
        self.changes = None;
        self.tree = FileTree::new(root, Box::new(DiskFs));
        self.cursor = 0;
        self.scroll = 0;
        self.ignored.clear();
        self.grep_hits = None;
        self.watch_version += 1;
        self.in_git = false;
        self.prefetched = false;
    }

    pub fn rows(&mut self) -> &[TreeRow] {
        self.tree.rows()
    }

    pub fn current(&mut self) -> Option<TreeRow> {
        let cursor = self.cursor;
        self.tree.rows().get(cursor).cloned()
    }

    /// The file a folder opens at: its README, else its first file that is not hidden, else any
    /// file; None when the root holds no file.
    pub fn initial_file(&mut self) -> Option<PathBuf> {
        let files: Vec<&TreeRow> = self
            .tree
            .rows()
            .iter()
            .filter(|r| r.depth == 0 && r.kind == RowKind::File)
            .collect();
        let pick = files
            .iter()
            .find(|r| is_readme(&r.name))
            .or_else(|| files.iter().find(|r| !r.name.starts_with('.')))
            .or(files.first());
        pick.map(|r| r.path.clone())
    }

    /// Put the cursor on `path`, opening the folders above it; with `height`, scrolled into view.
    /// False when the tree has no such row (a file made after its folder was read): the cursor
    /// stays.
    pub fn select(&mut self, path: &Path, height: Option<usize>) -> bool {
        self.tree.reveal(path);
        let found = self
            .tree
            .rows()
            .iter()
            .position(|r| r.path == path && r.kind != RowKind::Error);
        if let Some(i) = found {
            self.cursor = i;
        }
        if let Some(h) = height {
            self.keep_visible(h);
        }
        found.is_some()
    }

    /// The first file row.
    pub fn first_file(&mut self) -> Option<PathBuf> {
        self.tree
            .rows()
            .iter()
            .find(|r| r.kind == RowKind::File)
            .map(|r| r.path.clone())
    }

    // ---- the changed-files mode (`c` / `d`) ----

    pub fn showing_changes(&self) -> bool {
        self.changes_wanted
    }

    /// Whether a git listing found the root in a work tree.
    pub fn in_git(&self) -> bool {
        self.in_git
    }

    /// The listed file after `from` (`forward`) or before it, in the tree's order, closed folders
    /// included; None past the last or first one, or when the tree lists the disk.
    pub fn neighbour_file(&self, from: &Path, forward: bool) -> Option<PathBuf> {
        let files = self.tree.listed_files();
        let at = files.iter().position(|p| p == from)?;
        let index = if forward { at + 1 } else { at.checked_sub(1)? };
        files.get(index).cloned()
    }

    /// How `path` (absolute) differs from HEAD; None when it does not, or the mode is off.
    pub fn change_of(&self, path: &Path) -> Option<&ChangedFile> {
        self.changes.as_ref()?.by_path.get(path)
    }

    /// Turn the changed-files mode on (or list against another base): a listing in flight is
    /// stopped. The caller lists the changes under `root()` with this ticket and hands the result
    /// to `take_changes`, which shows it even when it is the same as before.
    pub fn request_changes(&mut self) -> Ticket {
        cancel(&mut self.changes_ticket);
        let ticket = self.ticket();
        self.changes_ticket = Some(ticket.clone());
        self.changes_wanted = true;
        self.changes_merge = None;
        ticket
    }

    /// List the changes in the files `pathspec` covers again, as the disk may have changed: the
    /// ticket, and what to list (every file while none are listed yet). None while a listing is in
    /// flight: stopping it on every change would let a steady stream of writes starve it.
    pub fn relist_changes(&mut self, pathspec: Pathspec) -> Option<(Ticket, Pathspec)> {
        if self.changes_ticket.is_some() {
            return None;
        }
        let pathspec = if self.changes.is_some() {
            pathspec
        } else {
            Pathspec::All
        };
        let ticket = self.request_changes();
        self.changes_merge = Some(pathspec.clone());
        Some((ticket, pathspec))
    }

    /// A changes listing's result: None when the folder is not in a git work tree. A failed
    /// listing turns the mode off and is returned as Err.
    pub fn take_changes(
        &mut self,
        ticket: &Ticket,
        result: Result<Option<ChangeList>, String>,
    ) -> Result<Fetched, String> {
        if !is_current(&mut self.changes_ticket, ticket) {
            return Ok(Fetched::Superseded);
        }
        let list = match result {
            Ok(Some(list)) => list,
            Ok(None) => {
                self.in_git = false;
                self.hide_changes();
                return Ok(Fetched::NotGit);
            }
            Err(e) => {
                self.hide_changes();
                return Err(e);
            }
        };
        self.in_git = true;
        let merge = self.changes_merge.take();
        let root = self.tree.root().to_path_buf();
        let listed = list.files.into_iter().map(|f| (root.join(&f.path), f));
        let changes = match (&merge, &self.changes) {
            (Some(Pathspec::Paths(_)), Some(shown)) if shown.base != list.base => {
                // HEAD moved meanwhile: the event for it lists every file again.
                return Ok(Fetched::Unchanged);
            }
            (Some(spec @ Pathspec::Paths(_)), Some(shown)) => {
                let kept = shown
                    .by_path
                    .iter()
                    .filter(|(_, f)| !spec.covers(&f.path))
                    .map(|(p, f)| (p.clone(), f.clone()));
                Changes {
                    base: list.base,
                    by_path: kept.chain(listed).collect(),
                    partial: shown.partial || list.partial,
                }
            }
            _ => Changes {
                base: list.base,
                by_path: listed.collect(),
                partial: list.partial,
            },
        };
        if merge.is_some() && self.changes.as_ref() == Some(&changes) {
            return Ok(Fetched::Unchanged);
        }
        let at = self.current().map(|r| r.path);
        self.changes = Some(changes);
        self.apply_filter(at.as_deref());
        Ok(Fetched::Shown)
    }

    /// Show every file again; the cursor stays on the same path.
    pub fn hide_changes(&mut self) {
        cancel(&mut self.changes_ticket);
        self.changes_wanted = false;
        self.changes = None;
        let at = self.current().map(|r| r.path);
        self.apply_filter(at.as_deref());
    }

    // ---- the content search (`/`, `s`) ----

    /// The text the explorer is filtered by; None with no content search.
    pub fn grep_query(&self) -> Option<&str> {
        self.grep_text.as_deref()
    }

    /// Lines of `path` (absolute) that contain the searched text.
    pub fn count_of(&self, path: &Path) -> Option<usize> {
        self.grep_hits.as_ref()?.counts.get(path).copied()
    }

    /// Search for `text`: the caller greps `root()` with this ticket and hands the result to
    /// `take_grep`. The previous search's files stay listed meanwhile.
    pub fn request_grep(&mut self, text: &str) -> Ticket {
        cancel(&mut self.grep_ticket);
        let ticket = self.ticket();
        self.grep_ticket = Some(ticket.clone());
        self.grep_text = Some(text.to_string());
        ticket
    }

    /// A content search's result: None when the folder is not in a git work tree, which ends the
    /// search, as a failure does (returned as Err).
    pub fn take_grep(
        &mut self,
        ticket: &Ticket,
        result: Result<Option<GrepResult>, String>,
    ) -> Result<Fetched, String> {
        if !is_current(&mut self.grep_ticket, ticket) {
            return Ok(Fetched::Superseded);
        }
        let found = match result {
            Ok(Some(found)) => found,
            Ok(None) => {
                self.clear_grep();
                return Ok(Fetched::NotGit);
            }
            Err(e) => {
                self.clear_grep();
                return Err(e);
            }
        };
        let at = self.current().map(|r| r.path);
        let root = self.tree.root().to_path_buf();
        let counts = found
            .hits
            .iter()
            .map(|h| (root.join(&h.path), h.count))
            .collect();
        let paths = found.hits.into_iter().map(|h| h.path).collect();
        self.grep_hits = Some(GrepHits {
            paths,
            counts,
            partial: found.partial,
        });
        self.apply_filter(at.as_deref());
        Ok(Fetched::Shown)
    }

    /// End the content search: the files listed before it are listed again.
    pub fn clear_grep(&mut self) {
        cancel(&mut self.grep_ticket);
        self.grep_text = None;
        self.grep_hits = None;
        let at = self.current().map(|r| r.path);
        self.apply_filter(at.as_deref());
    }

    /// The files listed: the changed files and the search's matches, each narrowing the other;
    /// None lists the disk.
    fn filter_paths(&self) -> Option<Vec<String>> {
        let changed: Option<Vec<String>> = self.changes.as_ref().map(|c| {
            let mut paths: Vec<String> = c.by_path.values().map(|f| f.path.clone()).collect();
            paths.sort();
            paths
        });
        let Some(hits) = &self.grep_hits else {
            return changed;
        };
        let Some(changed) = changed else {
            return Some(hits.paths.clone());
        };
        let listed: HashSet<&String> = changed.iter().collect();
        Some(
            hits.paths
                .iter()
                .filter(|p| listed.contains(p))
                .cloned()
                .collect(),
        )
    }

    /// List what the filters leave, the cursor staying on `at` (or the nearest folder above it
    /// still listed).
    fn apply_filter(&mut self, at: Option<&Path>) {
        let paths = self.filter_paths();
        if paths.is_none() && !self.tree.filtered() {
            return;
        }
        self.tree.show_only(paths.as_deref());
        self.place_cursor(at);
    }

    /// The cursor on `at`, or, when that row is gone, the nearest folder above it still there
    /// (else the top).
    fn place_cursor(&mut self, at: Option<&Path>) {
        let mut found: Option<usize> = None;
        let mut p: Option<PathBuf> = at.map(Path::to_path_buf);
        while let Some(path) = p {
            found = self
                .tree
                .rows()
                .iter()
                .position(|r| r.path == path && r.kind != RowKind::Error);
            if found.is_some() {
                break;
            }
            p = self.tree.parent_of(&path);
        }
        self.cursor = found.unwrap_or(0);
    }

    // ---- every file (`p`) and what git ignores ----

    fn listing_mut(&mut self, scope: FileScope) -> &mut FileListing {
        match scope {
            FileScope::Usual => &mut self.usual_files,
            FileScope::All => &mut self.all_files,
        }
    }

    fn listing(&self, scope: FileScope) -> &FileListing {
        match scope {
            FileScope::Usual => &self.usual_files,
            FileScope::All => &self.all_files,
        }
    }

    /// The files under the root in `scope`, once listed (perhaps `files_stale`).
    pub fn files(&self, scope: FileScope) -> Option<&Listed> {
        self.listing(scope).list.as_ref()
    }

    /// The folders were read again since the files in `scope` were listed (or began to be).
    pub fn files_stale(&self, scope: FileScope) -> bool {
        self.listing(scope).stale
    }

    /// Ask for the files in `scope`: None while a listing is running, or when the list held is
    /// current; else the caller lists `root()` with this ticket and hands the list to
    /// `take_files`. A listing of the other scope keeps running: switching back finds it done.
    pub fn request_files(&mut self, scope: FileScope) -> Option<Ticket> {
        let listing = self.listing_mut(scope);
        if listing.ticket.is_some() || (listing.list.is_some() && !listing.stale) {
            return None;
        }
        let ticket = self.ticket();
        let listing = self.listing_mut(scope);
        listing.ticket = Some(ticket.clone());
        listing.stale = false;
        Some(ticket)
    }

    /// Ask to list the usual files of a git work tree before the find box asks: once per root,
    /// and not when a list is held. The caller lists with git alone and hands the list to
    /// `take_files`, or, when git lists nothing or fails, the ticket to `release_files`.
    pub fn request_prefetch(&mut self) -> Option<Ticket> {
        if !self.in_git || self.prefetched || self.usual_files.list.is_some() {
            return None;
        }
        let ticket = self.request_files(FileScope::Usual)?;
        self.prefetched = true;
        Some(ticket)
    }

    /// Whether `ticket` is the listing running for `scope`: its progress is still wanted.
    pub fn is_listing(&self, scope: FileScope, ticket: &Ticket) -> bool {
        self.listing(scope)
            .ticket
            .as_ref()
            .is_some_and(|t| t.id == ticket.id)
    }

    /// A listing that brought no list: the next request lists again. False when the ticket was
    /// superseded (another folder browsed): its result means nothing now.
    pub fn release_files(&mut self, scope: FileScope, ticket: &Ticket) -> bool {
        is_current(&mut self.listing_mut(scope).ticket, ticket)
    }

    /// Ask to prepare the listing held for the box of `kind`: None while a listing is running, or
    /// when it is ready. The caller prepares it (`Listed::ready_for`) and hands it to `take_files`.
    pub fn request_search(
        &mut self,
        scope: FileScope,
        kind: FinderKind,
    ) -> Option<(Ticket, Listed)> {
        let listing = self.listing(scope);
        if listing.ticket.is_some() {
            return None;
        }
        let held = listing.list.as_ref().filter(|l| l.search(kind).is_none())?;
        let held = held.clone();
        let ticket = self.ticket();
        self.listing_mut(scope).ticket = Some(ticket.clone());
        Some((ticket, held))
    }

    /// A file listing's result, kept even when stale (the next request lists again). A failed
    /// listing is not kept: the next request tries again.
    pub fn take_files(
        &mut self,
        scope: FileScope,
        ticket: &Ticket,
        result: Result<Listed, String>,
    ) -> Result<Fetched, String> {
        let listing = self.listing_mut(scope);
        if !is_current(&mut listing.ticket, ticket) {
            return Ok(Fetched::Superseded);
        }
        listing.list = Some(result?);
        Ok(Fetched::Shown)
    }

    /// Ask what git ignores (once at start, again after `refresh`): the caller looks it up under
    /// `root()` with this ticket and hands the result to `take_ignored`. None while a lookup runs:
    /// it is not stopped (a steady stream of changes would starve it), and `ignored_again` then
    /// says to ask once more when it lands.
    pub fn request_ignored(&mut self) -> Option<Ticket> {
        if self.ignored_ticket.is_some() {
            self.ignored_again = true;
            return None;
        }
        let ticket = self.ticket();
        self.ignored_ticket = Some(ticket.clone());
        Some(ticket)
    }

    /// Whether the ignored paths were asked for while the last lookup ran; asking clears it.
    pub fn take_ignored_again(&mut self) -> bool {
        std::mem::take(&mut self.ignored_again)
    }

    /// The ignored paths; None outside a git work tree (nothing is ignored). Ok(false) when the
    /// lookup was stopped (another folder browsed).
    pub fn take_ignored(
        &mut self,
        ticket: &Ticket,
        result: Result<Option<HashSet<String>>, String>,
    ) -> Result<bool, String> {
        if !is_current(&mut self.ignored_ticket, ticket) {
            return Ok(false);
        }
        let found = result?;
        self.in_git = found.is_some();
        self.ignored = found.unwrap_or_default();
        self.watch_version += 1;
        Ok(true)
    }

    /// What git ignores under the root, by relative path.
    pub fn ignored(&self) -> &HashSet<String> {
        &self.ignored
    }

    /// Changes whenever the root or the ignored paths do.
    pub fn watch_version(&self) -> u64 {
        self.watch_version
    }

    /// `path` or a folder above it (up to the root) is one git ignores.
    pub fn is_ignored(&self, path: &Path) -> bool {
        let Ok(rel) = path.strip_prefix(self.tree.root()) else {
            return false;
        };
        ignored_at(rel, &self.ignored) != Ignored::No
    }

    /// Another folder is browsed: stop the listings in flight and forget the file lists. The
    /// search's text stays: the caller searches the new folder.
    fn stop_listing(&mut self) {
        for listing in [&mut self.usual_files, &mut self.all_files] {
            cancel(&mut listing.ticket);
            listing.list = None;
            listing.stale = false;
        }
        cancel(&mut self.ignored_ticket);
        self.ignored_again = false;
        cancel(&mut self.grep_ticket);
    }

    // ---- the cursor, keys and clicks ----

    /// The folder's name, and in the changed-files mode or a content search a line saying so; in
    /// `d` a third row with the previous / next change arrows.
    fn header_rows(&self) -> usize {
        if self.shows_arrows() {
            return 3;
        }
        if self.changes_wanted || self.grep_text.is_some() {
            2
        } else {
            1
        }
    }

    /// In `d` with its changes listed (all of them, no content search): the banner reads "File
    /// Diff" with the shown file's change count, and the arrows go under it.
    fn shows_arrows(&self) -> bool {
        if !self.changes_wanted || !self.marked || self.grep_text.is_some() {
            return false;
        }
        self.changes
            .as_ref()
            .is_some_and(|c| !c.by_path.is_empty() && !c.partial)
    }

    /// In `d`: the lines every listed file under `folder` adds and removes, the shown file's from
    /// `count` (its diff as shown, which follows edits the listing has not seen). None outside `d`
    /// and while the banner is not shown.
    fn lines_under(
        &self,
        folder: &Path,
        shown: Option<&Path>,
        count: Option<ChangeCount>,
    ) -> Option<LineCount> {
        if !self.shows_arrows() {
            return None;
        }
        let changes = self.changes.as_ref()?;
        let live = count.and_then(|c| c.lines);
        let mut total = LineCount::default();
        for (path, file) in &changes.by_path {
            if !path.starts_with(folder) {
                continue;
            }
            let lines = match live {
                Some(live) if shown == Some(path.as_path()) => Some(live),
                _ => file.lines,
            };
            if let Some(lines) = lines {
                total = total.plus(lines);
            }
        }
        Some(total)
    }

    /// The shown file's lines for the `d` banner: its diff as shown, else the listing's count.
    fn shown_lines(&self, shown: Option<&Path>, count: Option<ChangeCount>) -> Option<LineCount> {
        if let Some(lines) = count.and_then(|c| c.lines) {
            return Some(lines);
        }
        self.change_of(shown?)?.lines
    }

    /// Rows available for the tree under the header.
    fn visible(&self, height: usize) -> usize {
        height.saturating_sub(self.header_rows()).max(1)
    }

    /// Scroll so the cursor is on screen.
    fn keep_visible(&mut self, height: usize) {
        let v = self.visible(height);
        if self.cursor < self.scroll {
            self.scroll = self.cursor;
        }
        if self.cursor >= self.scroll + v {
            self.scroll = self.cursor + 1 - v;
        }
    }

    fn move_to(&mut self, index: isize, height: usize) -> ExplorerAction {
        let last = self.tree.rows().len().saturating_sub(1) as isize;
        self.cursor = index.clamp(0, last.max(0)) as usize;
        self.keep_visible(height);
        match self.current() {
            Some(row) if row.kind == RowKind::File => ExplorerAction::preview(&row.path),
            _ => ExplorerAction::default(),
        }
    }

    /// Open or close a folder row.
    fn toggle(&mut self, row: &TreeRow) {
        if row.open {
            self.tree.collapse(&row.path);
        } else {
            self.tree.expand(&row.path);
        }
    }

    /// A key while the explorer has the focus; None when it is not an explorer key (the viewer
    /// handles it). `h` and `l` are the viewer's (cd .. and the cd box): the arrows move here.
    pub fn key(&mut self, name: &str, height: usize) -> Option<ExplorerAction> {
        let row = self.current();
        let page = self.visible(height) as isize;
        let at = self.cursor as isize;
        let action = match name {
            "j" | "down" => self.move_to(at + 1, height),
            "k" | "up" => self.move_to(at - 1, height),
            "J" => self.move_to(at + page / 2, height),
            "K" => self.move_to(at - page / 2, height),
            "pgdn" => self.move_to(at + page, height),
            "pgup" => self.move_to(at - page, height),
            "g" | "home" => self.move_to(0, height),
            "G" | "end" => {
                let last = self.tree.rows().len() as isize - 1;
                self.move_to(last, height)
            }
            "right" => {
                // The wheel may have scrolled the cursor away: whatever a key does, it does in view.
                self.keep_visible(height);
                match row {
                    Some(r) if r.kind == RowKind::Dir && !r.open => {
                        self.tree.expand(&r.path);
                        ExplorerAction::default()
                    }
                    Some(r) if r.kind == RowKind::Dir => {
                        // Already open: step onto its first entry, if it has one.
                        let next_deeper = self
                            .tree
                            .rows()
                            .get(self.cursor + 1)
                            .is_some_and(|n| n.depth > r.depth);
                        if next_deeper {
                            self.move_to(at + 1, height)
                        } else {
                            ExplorerAction::default()
                        }
                    }
                    Some(r) if r.kind == RowKind::File => ExplorerAction::focus_viewer(),
                    _ => ExplorerAction::default(),
                }
            }
            // Space acts as Enter here (fold a folder in one key), not as page down.
            "enter" | " " => {
                self.keep_visible(height);
                match row {
                    Some(r) if r.kind == RowKind::Dir => {
                        self.toggle(&r);
                        ExplorerAction::default()
                    }
                    Some(r) if r.kind == RowKind::File => ExplorerAction::focus_viewer(),
                    _ => ExplorerAction::default(),
                }
            }
            "left" => {
                self.keep_visible(height);
                match row {
                    Some(r) if r.kind == RowKind::Dir && r.open => {
                        self.tree.collapse(&r.path);
                        ExplorerAction::default()
                    }
                    // Elsewhere: up to the folder row this row is under (by depth: a chain row
                    // stands for several folders).
                    _ => match self.parent_row(self.cursor) {
                        Some(parent) => self.move_to(parent as isize, height),
                        None => ExplorerAction::default(),
                    },
                }
            }
            _ => return None,
        };
        Some(action)
    }

    /// The nearest row above row `i` that is less deep: the folder it is in.
    fn parent_row(&mut self, i: usize) -> Option<usize> {
        let rows = self.tree.rows();
        let depth = rows.get(i)?.depth;
        (0..i).rev().find(|&k| rows[k].depth < depth)
    }

    /// A click on body row `row` (0-based; the header takes the first rows): the cursor goes
    /// there, a folder opens or closes, a file is shown. `col` is the explorer's column and
    /// `width` its width, for the arrows.
    pub fn click(&mut self, row: usize, col: usize, width: usize, height: usize) -> ExplorerAction {
        if self.shows_arrows() && row == 2 {
            return arrow_at(col, width);
        }
        let header = self.header_rows();
        if row < header {
            return ExplorerAction::default();
        }
        let i = self.scroll + row - header;
        let Some(r) = self.tree.rows().get(i).cloned() else {
            return ExplorerAction::default();
        };
        self.cursor = i;
        if r.kind == RowKind::Dir {
            self.toggle(&r);
        }
        self.keep_visible(height);
        if r.kind == RowKind::File {
            ExplorerAction::preview(&r.path)
        } else {
            ExplorerAction::default()
        }
    }

    /// The wheel scrolls the list, not the cursor.
    pub fn wheel(&mut self, delta: isize, height: usize) {
        let max = self.tree.rows().len().saturating_sub(self.visible(height)) as isize;
        self.scroll = (self.scroll as isize + delta).clamp(0, max.max(0)) as usize;
    }

    /// Read the folders again. The cursor stays on the same path, or, when that is gone, moves to
    /// the nearest folder above it that is still there (else the top). The file lists held, and
    /// those being listed, go stale: a listing running is never stopped, so one slower than the
    /// changes on disk still lands; the next `request_files` lists again.
    pub fn refresh(&mut self, height: usize) {
        let at = self.current().map(|r| r.path);
        self.tree.refresh();
        for listing in [&mut self.usual_files, &mut self.all_files] {
            if listing.list.is_some() || listing.ticket.is_some() {
                listing.stale = true;
            }
        }
        self.place_cursor(at.as_deref());
        self.keep_visible(height);
    }

    // ---- drawing ----

    /// `height` rows, each exactly `width` cells: the root folder's name, then the tree. The file
    /// in the viewer (`shown`) is highlighted; the cursor is drawn only while the explorer has the
    /// focus. In the changed-files mode or a content search a line under the header says so; a
    /// file ends in its count of matching lines and its change letter, a deleted file dimmed.
    pub fn render(
        &mut self,
        width: usize,
        height: usize,
        focused: bool,
        shown: Option<&Path>,
        count: Option<ChangeCount>,
    ) -> Vec<Vec<Segment>> {
        let v = self.visible(height);
        let header = self.header_rows();
        let total = self.tree.rows().len();
        // Folders closed or the window grown: never blank rows below while rows remain above.
        self.scroll = self.scroll.min(total.saturating_sub(v));
        if self.cursor >= total {
            self.cursor = total.saturating_sub(1);
        }
        let line = |text: &str, style: &Style| -> Vec<Segment> {
            let fitted = fit_text(text, width);
            let pad = width.saturating_sub(text_width(&fitted));
            vec![seg(format!("{fitted}{}", " ".repeat(pad)), style)]
        };
        let root = self.tree.root();
        // A file name may contain anything, ESC included: nothing in it reaches the terminal raw.
        let title = match root.file_name() {
            Some(name) => format!(" {}/", one_line(&name.to_string_lossy())),
            None => format!(" {}", one_line(&root.to_string_lossy())),
        };
        let title_tail = self
            .lines_under(root, shown, count)
            .map(line_count_segments)
            .unwrap_or_default();
        let mut out = vec![header_line(
            &title,
            &theme::EXPLORER_HEADER,
            title_tail,
            width,
        )];
        if header >= 2 && height >= 2 {
            if self.shows_arrows() {
                let folder = self
                    .tree
                    .rows()
                    .get(self.cursor)
                    .filter(|r| focused && r.kind == RowKind::Dir)
                    .cloned();
                let (text, lines) = match folder {
                    Some(r) => (
                        format!(" {}/", one_line(&r.name)),
                        self.lines_under(&r.path, shown, count),
                    ),
                    None => (
                        diff_banner(self.span_label.as_deref(), count),
                        self.shown_lines(shown, count),
                    ),
                };
                let tail = lines.map(line_count_segments).unwrap_or_default();
                out.push(header_line(&text, &theme::EXPLORER_NOTE, tail, width));
            } else {
                let note = format!(" {}", self.filter_note());
                out.push(line(&note, &theme::EXPLORER_NOTE));
            }
        }
        if self.shows_arrows() && height >= 3 {
            out.push(line(&arrows_row(width), &theme::EXPLORER_NOTE));
        }
        let depths: Vec<usize> = self.tree.rows().iter().map(|r| r.depth).collect();
        let lines = guides(&depths);
        let rows: Vec<TreeRow> = self
            .tree
            .rows()
            .iter()
            .skip(self.scroll)
            .take(v.min(height.saturating_sub(header)))
            .cloned()
            .collect();
        for (k, r) in rows.iter().enumerate() {
            let i = self.scroll + k;
            let on_cursor = focused && i == self.cursor;
            out.push(self.tree_row(r, &lines[i], width, on_cursor, shown));
        }
        while out.len() < height {
            out.push(vec![seg(" ".repeat(width), &Style::PLAIN)]);
        }
        out.truncate(height);
        out
    }

    /// One tree row, exactly `width` cells.
    fn tree_row(
        &self,
        r: &TreeRow,
        guide: &str,
        width: usize,
        on_cursor: bool,
        shown: Option<&Path>,
    ) -> Vec<Segment> {
        let mut style = row_style(r);
        if r.kind != RowKind::Error && self.is_ignored(&r.path) {
            style = style.merge(&theme::EXPLORER_IGNORED);
        }
        let change = if r.kind == RowKind::File {
            self.change_of(&r.path)
        } else {
            None
        };
        if change.is_some_and(|c| c.kind == ChangeKind::D) {
            style = style.merge(&theme::EXPLORER_IGNORED);
        }
        if r.kind == RowKind::File && shown == Some(r.path.as_path()) {
            style = theme::EXPLORER_SHOWN;
        }
        if on_cursor {
            style = theme::EXPLORER_CURSOR;
        }
        // The count and the change letter take the last cells (each after a space); the name the rest.
        let mut tail: Vec<Segment> = Vec::new();
        if let Some(n) = self.count_of(&r.path).filter(|_| r.kind == RowKind::File) {
            tail.push(seg(
                format!(" {n}"),
                if on_cursor {
                    &style
                } else {
                    &theme::EXPLORER_NOTE
                },
            ));
        }
        if let Some(c) = change {
            let letter_style = if on_cursor {
                style.clone()
            } else {
                theme::explorer_status(c.kind)
            };
            tail.push(seg(format!(" {}", c.kind.letter()), &letter_style));
        }
        let cells = width.saturating_sub(segments_width(&tail));
        let mut row = row_cells(r, guide, &style, self.icons, on_cursor, cells);
        row.extend(tail);
        row
    }

    /// The line under the header: the content search's, else the changed-files mode's.
    fn filter_note(&self) -> String {
        let Some(text) = &self.grep_text else {
            return self.changes_note();
        };
        let quoted = format!("\"{}\"", one_line(text));
        let kind = if self.changes_wanted { "changed " } else { "" };
        let Some(hits) = &self.grep_hits else {
            return format!("Searching {kind}files for {quoted}…");
        };
        let count = self.filter_paths().map(|p| p.len()).unwrap_or(0);
        let busy = if self.grep_ticket.is_some() {
            "…"
        } else {
            ""
        };
        if count == 0 {
            return format!("No {kind}files contain {quoted}{busy}");
        }
        let limit = if hits.partial { "the first " } else { "" };
        let noun = if count == 1 { "file" } else { "files" };
        format!(
            "{quoted} in {limit}{} {kind}{noun}{busy}",
            group_thousands(count)
        )
    }

    /// The changed-files line under the header.
    fn changes_note(&self) -> String {
        let Some(changes) = &self.changes else {
            return "Listing changed files…".to_string();
        };
        let key = if self.marked { "d" } else { "c" };
        let count = changes.by_path.len();
        if count == 0 {
            return match &self.span_label {
                Some(span) => format!("No changes in {span} ({key})"),
                None => format!("No changes against HEAD ({key})"),
            };
        }
        if changes.partial {
            return format!(
                "Only the first {} changed files ({key})",
                group_thousands(count)
            );
        }
        match (self.marked, &self.span_label) {
            (true, Some(span)) => format!("Diff {span}"),
            (true, None) => DIFF_LABEL.to_string(),
            (false, Some(span)) => format!("Changed in {span}, whole file (c)"),
            (false, None) => "Changed, whole file (c)".to_string(),
        }
    }
}
