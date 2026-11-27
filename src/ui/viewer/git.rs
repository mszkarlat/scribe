// Browse mode's views from git: `d` (only the changed files listed, the file shown marked against
// the base with its removed lines put back), `c` (only the changed files, each shown whole), `b`
// (what they compare: HEAD against the work tree, one commit's changes, or a run of commits) and
// the content search (`s`, `/` in the explorer).
// Listings run on the run loop's threads: the viewer queues a `Job` carrying the explorer's
// ticket, and takes the result back.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::document::{Block, Doc, parse_code};
use crate::explorer::commits::{Commit, CommitRow, Span, span_of};
use crate::explorer::finder::{Finder, FinderKind};
use crate::explorer::grep::GrepResult;
use crate::explorer::pane::{ChangeCount, Fetched, Ticket};
use crate::explorer::status::{ChangeKind, ChangeList, LineCount, Pathspec};
use crate::layout::{HighlightFn, Line};
use crate::nav::changes::{NoMarks, edge_message, no_marks_message, step_message};
use crate::nav::diff::diff_lines;
use crate::nav::removed::{RemovedOptions, RemovedView, with_removed};

use super::{MARGIN, Mode, NOTE_MS, Outcome, Viewer, one_line};

/// The content search runs once typing pauses this long, with at least this much typed.
const GREP_DEBOUNCE: Duration = Duration::from_millis(150);
const GREP_MIN_CHARS: usize = 2;
/// A base copy with a NUL in its first bytes is binary: there is nothing to line up against.
const BINARY_SNIFF_BYTES: usize = 8000;

/// Work for the run loop to do on a thread; its result goes back through `take_changes`,
/// `take_grep`, `take_base` or `take_commits` with the same ticket or generation.
pub enum Job {
    /// What git ignores in the browsed folder (greyed in the explorer).
    Ignored { ticket: Ticket, root: PathBuf },
    /// What differs across `span`, in the files `pathspec` covers.
    Changes {
        ticket: Ticket,
        root: PathBuf,
        span: Span,
        pathspec: Pathspec,
    },
    Grep {
        ticket: Ticket,
        root: PathBuf,
        text: String,
    },
    /// `d`: read `path` as `rev` (the span's base) has it (`base_path` in the repo at `root`).
    Base {
        generation: u64,
        path: PathBuf,
        root: PathBuf,
        rev: String,
        base_path: String,
    },
    /// `b`: the recent commits, to pick from; `cancel` is set when the box closes.
    Commits {
        generation: u64,
        root: PathBuf,
        cancel: Arc<AtomicBool>,
    },
}

/// A file `c` / `d` lists that is shown as git has it, read-only (not watched, edited or read
/// from disk): one deleted (as the base has it, nothing to mark), or any other once the span ends
/// at a commit (as that commit has it).
pub struct CommittedFile {
    /// The browsed folder.
    pub root: PathBuf,
    /// The revision it is read from.
    pub rev: String,
    /// Its path there, relative to the repo root.
    pub repo_path: String,
    pub deleted: bool,
}

/// What the search prompt searches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SearchTarget {
    /// `/`: the document.
    #[default]
    Document,
    /// `s`, `/` in the explorer: the files' contents, with `git grep`.
    Grep,
}

#[derive(Default)]
pub(crate) struct GitState {
    /// `d`: markers measure the file shown against the base rather than against the last render.
    pub head_marks: bool,
    /// `b`: what `c` / `d` compare (HEAD against the work tree by default).
    pub span: Span,
    /// The revision the file shown was read from (`committed_copy`); None: from disk. Read again
    /// once the listing says another.
    pub(super) shown_from: Option<String>,
    /// Bumped by every listing of the commits for `b`, so only the newest lands.
    commits_generation: u64,
    /// Set to stop the running listing of the commits (its box closed or opened again).
    commits_cancel: Option<Arc<AtomicBool>>,
    /// The file shown as the base has it ("" when it has none); None while not read, and outside
    /// `d`.
    pub base: Option<String>,
    /// Bumped by every read of `base`, so only the newest lands.
    base_generation: u64,
    /// In `d`: each removed row → the current line it sat above, where `e` opens.
    pub removed_at: Option<HashMap<usize, usize>>,
    /// In `d`: the markdown shown parsed as its own source, cached by the source.
    source_doc: Option<(String, Doc)>,
    /// The file shown is a notice (a binary or large file) or a deleted file shown from the base:
    /// not text to diff.
    pub shown_notice: bool,
    pub search_target: SearchTarget,
    /// The content search waiting for typing to pause: when, and the text.
    pub grep_due: Option<(Instant, String)>,
    /// The file `{` / `}` went on to, and whether it opens at its first change (true) or its
    /// last, once its diff against the base is in.
    landing: Option<(PathBuf, bool)>,
    /// The files that changed on disk while a changes listing ran: listed again once it lands.
    changes_pending: Option<Pathspec>,
    jobs: Vec<Job>,
}

impl GitState {
    /// Another file (or a notice, None) opens: a landing meant for a different one is dropped.
    pub fn drop_landing_unless(&mut self, path: Option<&Path>) {
        if self
            .landing
            .as_ref()
            .is_some_and(|(p, _)| Some(p.as_path()) != path)
        {
            self.landing = None;
        }
    }
}

/// A file shown whole as code: one code block without the frame a fence gets.
pub(super) fn is_bare_code(doc: &Doc) -> bool {
    matches!(doc.blocks.as_slice(), [Block::Code { bare: true, .. }])
}

impl Viewer {
    /// For the run loop: the listings to start.
    pub fn take_jobs(&mut self) -> Vec<Job> {
        std::mem::take(&mut self.git.jobs)
    }

    /// List the changes now, stopping a listing in flight: the mode turned on, or the base moved.
    fn queue_changes(&mut self) {
        let Some(explorer) = self.explorer.as_mut() else {
            return;
        };
        self.git.changes_pending = None;
        let ticket = explorer.request_changes();
        self.push_changes_job(ticket, Pathspec::All);
    }

    /// List the changes in the files `pathspec` covers again, as the disk may have changed. While
    /// a listing runs, they are listed once that one lands.
    fn relist_changes(&mut self, pathspec: Pathspec) {
        let Some(explorer) = self.explorer.as_mut() else {
            return;
        };
        if let Some(pending) = self.git.changes_pending.take() {
            self.git.changes_pending = Some(pending.merge(pathspec));
            return;
        }
        match explorer.relist_changes(pathspec.clone()) {
            Some((ticket, listed)) => self.push_changes_job(ticket, listed),
            None => self.git.changes_pending = Some(pathspec),
        }
    }

    fn push_changes_job(&mut self, ticket: Ticket, pathspec: Pathspec) {
        let Some(explorer) = self.explorer.as_ref() else {
            return;
        };
        let root = explorer.root().to_path_buf();
        let span = self.git.span.clone();
        self.git.jobs.push(Job::Changes {
            ticket,
            root,
            span,
            pathspec,
        });
    }

    fn queue_grep(&mut self, text: &str) {
        let Some(explorer) = self.explorer.as_mut() else {
            return;
        };
        let ticket = explorer.request_grep(text);
        let root = explorer.root().to_path_buf();
        self.git.jobs.push(Job::Grep {
            ticket,
            root,
            text: text.to_string(),
        });
    }

    /// Ask git what it ignores in the browsed folder.
    pub fn queue_ignored(&mut self) {
        let Some(explorer) = self.explorer.as_mut() else {
            return;
        };
        let Some(ticket) = explorer.request_ignored() else {
            return;
        };
        let root = explorer.root().to_path_buf();
        self.git.jobs.push(Job::Ignored { ticket, root });
    }

    /// The folders were read again, or another one is browsed: ask again what git ignores, list
    /// the changes in the files `changes` covers (none: None) and run the content search again.
    pub(super) fn relist(&mut self, changes: Option<Pathspec>) {
        self.queue_ignored();
        let Some(explorer) = self.explorer.as_ref() else {
            return;
        };
        let showing = explorer.showing_changes();
        let grep = explorer.grep_query().map(str::to_string);
        if let Some(pathspec) = changes.filter(|_| showing) {
            self.relist_changes(pathspec);
        }
        if let Some(text) = grep {
            self.queue_grep(&text);
        }
    }

    /// Show the explorer if hidden (giving it the keys), as the listing modes need it.
    fn show_explorer(&mut self) {
        if self.explorer_shown {
            return;
        }
        self.explorer_shown = true;
        self.explorer_focused = true;
        self.clear_selection();
        self.relayout(None);
    }

    // ---- what is laid out in `d` ----

    /// Keep the source parse `layout_doc` hands out in `d` up to date: a markdown file is shown
    /// as its source there, one row per line, so every changed line can be marked and every
    /// removed one shown.
    pub(super) fn refresh_source_doc(&mut self) {
        if !self.git.head_marks || self.git.shown_notice || is_bare_code(&self.doc) {
            self.git.source_doc = None;
            return;
        }
        let fresh = self
            .git
            .source_doc
            .as_ref()
            .is_some_and(|(source, _)| *source == self.source);
        if !fresh {
            self.git.source_doc = Some((self.source.clone(), parse_code(&self.source, "markdown")));
        }
    }

    /// Whether what is laid out is a file shown whole as code (the document, or its source in `d`).
    pub(super) fn laid_out_bare_code(&self) -> bool {
        is_bare_code(self.layout_doc())
    }

    /// What is laid out: the source parse in `d` (see `refresh_source_doc`), else the document.
    pub(super) fn layout_doc(&self) -> &Doc {
        match &self.git.source_doc {
            Some((_, doc)) => doc,
            None => &self.doc,
        }
    }

    /// `d` on a file shown whole as code: the rows with each line HEAD has and the file lost put
    /// back above where it was, in its syntax colours (red when the terminal gives no background
    /// to tint the rows with). None otherwise.
    pub(super) fn removed_view(
        &self,
        lines: &[Line],
        highlight: &HighlightFn<'_>,
    ) -> Option<RemovedView> {
        if !self.git.head_marks {
            return None;
        }
        let [
            Block::Code {
                bare: true, lang, ..
            },
        ] = self.layout_doc().blocks.as_slice()
        else {
            return None;
        };
        let (Some(base), Some(hunks)) = (&self.git.base, &self.changes) else {
            return None;
        };
        let options = RemovedOptions {
            width: self.layout_width(),
            wrap: self.wrap,
            margin: MARGIN,
            lang: lang.as_deref(),
            highlight: Some(highlight),
            red: self.diff_tints.is_none(),
        };
        Some(with_removed(lines, hunks, base, &options))
    }

    /// The hunks against the base for new content in `d`; None outside it or before the base's
    /// copy is in.
    pub(super) fn against_head(&self, source: &str) -> Option<Vec<crate::nav::diff::Hunk>> {
        let base = self.git.base.as_ref()?;
        Some(diff_lines(base, source))
    }

    /// The shown file's changes for the explorer's `d` banner; None until they are worked out.
    pub(super) fn change_count(&self) -> Option<ChangeCount> {
        if !self.git.head_marks {
            return None;
        }
        if let Some(marks) = &self.marks {
            return Some(ChangeCount {
                total: marks.targets.len(),
                current: self.change_current,
                lines: self.shown_lines(),
            });
        }
        // No marks: the file is as HEAD has it, or its diff is still being read.
        (self.no_marks == NoMarks::SameAsHead).then_some(ChangeCount {
            total: 0,
            current: None,
            lines: self.shown_lines(),
        })
    }

    /// The lines the file shown adds and removes against the base, from its hunks; None when it
    /// is not diffed as text (a notice, or a deleted file shown from the base).
    fn shown_lines(&self) -> Option<LineCount> {
        if self.git.shown_notice || self.git.base.is_none() {
            return None;
        }
        let mut lines = LineCount::default();
        for hunk in self.changes.iter().flatten() {
            lines.added += hunk.new_count;
            lines.removed += hunk.old_count;
        }
        Some(lines)
    }

    // ---- `c` and `d` ----

    /// `c`: list only the files that differ from HEAD, each shown whole.
    pub(super) fn show_changes(&mut self, now: Instant) -> Outcome {
        // From `d`: keep the list, drop the markers against HEAD.
        if self.git.head_marks {
            self.stop_head_marks();
            return self.say("changed files, each shown whole: no diff marked", now);
        }
        self.show_explorer();
        self.queue_changes();
        Outcome::Paint
    }

    /// `d`: list only the changed files, as `c` does, and mark everything the file shown differs
    /// from HEAD by.
    pub(super) fn show_diff(&mut self, now: Instant) -> Outcome {
        let Some(explorer) = self.explorer.as_mut() else {
            return Outcome::Ignore;
        };
        self.git.head_marks = true;
        explorer.marked = true;
        // Already listing the changes (`c`): mark the file shown; else listing them marks it.
        if explorer.showing_changes() {
            return self.show_listed_file(now);
        }
        self.show_explorer();
        self.queue_changes();
        Outcome::Paint
    }

    /// `--diff`: start in `d`, as if it were pressed as soon as the first screen is up.
    pub fn start_in_diff(&mut self, now: Instant) {
        if !self.git.head_marks {
            self.show_diff(now);
        }
    }

    /// `a`, or Esc in `c` / `d`: every file listed again, markers as usual, the cursor on the file
    /// shown;
    /// with none shown (`d` had nothing to show), the first file is. The next `c` / `d` compares
    /// HEAD against the work tree again. A file shown as a picked commit has it is read from disk.
    pub(super) fn show_every_file(&mut self, now: Instant) -> Outcome {
        self.stop_head_marks();
        let from_commit = self.reset_span();
        let height = self.explorer_height();
        let path = self.path.clone();
        let Some(explorer) = self.explorer.as_mut() else {
            return Outcome::Ignore;
        };
        explorer.hide_changes();
        let note = match explorer.grep_query() {
            None => "showing every file".to_string(),
            Some(text) => format!("showing every file containing \"{}\"", one_line(text)),
        };
        if let Some(path) = path {
            explorer.select(&path, Some(height));
            if !from_commit {
                return self.say(&note, now);
            }
            self.notify_folder(&note, NOTE_MS, now);
            return Outcome::Select(path);
        }
        let Some(first) = explorer.first_file() else {
            return self.say(&note, now);
        };
        explorer.select(&first, Some(height));
        // About the listing, so it stays when the file opens.
        self.notify_folder(&note, NOTE_MS, now);
        Outcome::Select(first)
    }

    // ---- `b`: what `c` / `d` compare ----

    /// Compare across `span` from the next listing on; the explorer's banner names it.
    pub(super) fn set_span(&mut self, span: Span) {
        if let Some(explorer) = self.explorer.as_mut() {
            explorer.span_label = span.label.clone();
        }
        self.git.span = span;
    }

    /// Back to HEAD against the work tree. True when the file shown was read from the commit the
    /// span ended at: the caller has it read from disk again.
    pub(super) fn reset_span(&mut self) -> bool {
        let from_commit = self.git.span.tip.is_some() && self.git.shown_from.is_some();
        self.set_span(Span::default());
        from_commit
    }

    /// `b`: the commit box, its commits listed on a thread (`take_commits`).
    pub(super) fn open_commits(&mut self) -> Outcome {
        let Some(explorer) = self.explorer.as_ref() else {
            return Outcome::Ignore;
        };
        let root = explorer.root().to_path_buf();
        self.stop_listing_commits();
        self.git.commits_generation += 1;
        let generation = self.git.commits_generation;
        let cancel = Arc::new(AtomicBool::new(false));
        self.git.commits_cancel = Some(cancel.clone());
        self.git.jobs.push(Job::Commits {
            generation,
            root,
            cancel,
        });
        self.finder = Some(Finder::new(FinderKind::Commit));
        self.set_mode(Mode::Finder);
        Outcome::Paint
    }

    /// The commit box closed (or opens again): a listing still running stops (git is killed).
    pub(super) fn stop_listing_commits(&mut self) {
        if let Some(cancel) = self.git.commits_cancel.take() {
            cancel.store(true, Ordering::SeqCst);
        }
    }

    /// The commits were listed: the commit box gets them, unless it was closed or opened again
    /// since. Outside a git work tree the box closes and says so.
    pub fn take_commits(
        &mut self,
        generation: u64,
        result: Result<Option<Vec<Commit>>, String>,
        now: Instant,
    ) -> Outcome {
        if generation != self.git.commits_generation {
            return Outcome::Ignore;
        }
        self.git.commits_cancel = None;
        let Some(finder) = self
            .finder
            .as_mut()
            .filter(|f| f.kind == FinderKind::Commit)
        else {
            return Outcome::Ignore;
        };
        match result {
            Ok(Some(commits)) => finder.set_commits(commits),
            Ok(None) => {
                self.finder = None;
                self.mode = Mode::Normal;
                self.notify("not in a git repository: no commits to pick", 3000, now);
            }
            Err(e) => finder.error = Some(e),
        }
        Outcome::Paint
    }

    /// Enter in the commit box: `d` across the picked rows, from the marked one (or the selected
    /// one alone) to the selected one; the work tree alone is `d` as usual.
    pub(super) fn pick_commit(&mut self, finder: &Finder, now: Instant) -> Outcome {
        let Some((newer, older)) = finder.picked_rows() else {
            return Outcome::Paint;
        };
        let span = span_of(newer, older);
        let note = match (&span.label, newer) {
            (None, _) => "d: changes against HEAD".to_string(),
            (Some(label), CommitRow::Commit(c)) if newer == older => {
                format!("d: changes in {label} {}", one_line(&c.subject))
            }
            (Some(label), _) => format!("d: changes in {label}"),
        };
        // The marks against the old base go until the new listing lands.
        self.stop_head_marks();
        self.set_span(span);
        let Some(explorer) = self.explorer.as_mut() else {
            return Outcome::Ignore;
        };
        self.git.head_marks = true;
        explorer.marked = true;
        self.show_explorer();
        // Listing the changes against the new base marks the file shown (`show_listed_file`).
        self.queue_changes();
        self.notify_folder(&note, NOTE_MS, now);
        Outcome::Paint
    }

    /// Leave `d`: markers go back to showing the last change only (none until the next one).
    fn stop_head_marks(&mut self) {
        if !self.git.head_marks {
            return;
        }
        self.git.head_marks = false;
        if let Some(explorer) = self.explorer.as_mut() {
            explorer.marked = false;
        }
        self.git.base = None;
        self.git.base_generation += 1;
        self.git.landing = None;
        if self.changes.is_some() {
            self.clear_changes();
        }
        self.no_marks = NoMarks::Unchanged;
        self.relayout(None);
    }

    /// Files under the browsed folder changed on disk (the folder watcher): in `c` / `d` their
    /// changes are listed again.
    pub fn changes_stale(&mut self, pathspec: Pathspec) {
        if self.explorer.as_ref().is_some_and(|e| e.showing_changes()) {
            self.relist_changes(pathspec);
        }
    }

    /// The changed files were listed: `show_listed_file`, unless the list is what is shown.
    pub fn take_changes(
        &mut self,
        ticket: &Ticket,
        result: Result<Option<ChangeList>, String>,
        now: Instant,
    ) -> Outcome {
        let Some(explorer) = self.explorer.as_mut() else {
            return Outcome::Ignore;
        };
        let fetched = explorer.take_changes(ticket, result);
        if !matches!(fetched, Ok(Fetched::Superseded)) {
            // This listing landed: the files that changed meanwhile are listed now (unless the
            // mode turned off).
            let pending = self.git.changes_pending.take();
            if let Some(pathspec) = pending
                && matches!(fetched, Ok(Fetched::Shown | Fetched::Unchanged))
            {
                self.relist_changes(pathspec);
            }
        }
        match fetched {
            Ok(Fetched::Superseded | Fetched::Unchanged) => return Outcome::Ignore,
            Ok(Fetched::NotGit) => {
                self.stop_head_marks();
                self.reset_span();
                self.notify("not in a git repository: no changes to show", 3000, now);
                return Outcome::Paint;
            }
            // A picked commit gone from the repository lands here too: HEAD next time, and a
            // file shown as it had it is read from disk.
            Err(e) => {
                self.stop_head_marks();
                let from_commit = self.reset_span();
                self.notify(&format!("cannot list the changed files: {e}"), 4000, now);
                return match self.path.clone() {
                    Some(path) if from_commit => Outcome::Select(path),
                    _ => Outcome::Paint,
                };
            }
            Ok(Fetched::Shown) => {}
        }
        self.show_listed_file(now)
    }

    /// The changed files are listed: the file shown stays when it is one of them, else the first
    /// one is shown. With none, `d` shows a notice (it has no file to diff); `c` keeps the file.
    fn show_listed_file(&mut self, now: Instant) -> Outcome {
        let height = self.explorer_height();
        let read_from = self
            .path
            .as_ref()
            .and_then(|p| self.committed_copy(p))
            .map(|c| c.rev);
        let Some(explorer) = self.explorer.as_mut() else {
            return Outcome::Ignore;
        };
        if let Some(path) = self.path.clone()
            && explorer.select(&path, Some(height))
        {
            // A deleted file, or any once the span ends at a commit, is shown from git: read again
            // once the listing says another revision (or the disk), not on every listing (that
            // would scroll it back to the top).
            if read_from != self.git.shown_from {
                return Outcome::Select(path);
            }
            // The file shown stays: what it differs from the base by may have changed.
            self.load_base(now);
            return Outcome::Paint;
        }
        if let Some(first) = explorer.first_file() {
            explorer.select(&first, Some(height));
            return Outcome::Select(first);
        }
        if self.git.head_marks && self.path.is_some() {
            if self.git.span.label.is_some() {
                return Outcome::Notice("nothing changed in the picked commits");
            }
            return Outcome::Notice("nothing differs from HEAD");
        }
        // Nothing differs from HEAD any more (a commit): the markers against the old HEAD go.
        self.load_base(now);
        Outcome::Paint
    }

    /// `d`: read the file shown as the base (HEAD, or the picked revision) has it (on a thread),
    /// then mark everything it differs from it by. A file the base does not have is all new; one
    /// git does not list as changed, a notice, or a deleted one (shown from the base already) has
    /// nothing to mark.
    pub(super) fn load_base(&mut self, now: Instant) {
        self.git.base_generation += 1;
        self.git.base = None;
        if !self.git.head_marks {
            return;
        }
        let Some(path) = self.path.clone() else {
            return;
        };
        let Some(explorer) = self.explorer.as_ref() else {
            return;
        };
        let change = explorer.change_of(&path).cloned();
        let root = explorer.root().to_path_buf();
        let generation = self.git.base_generation;
        match change {
            Some(change) if !self.git.shown_notice => match change.base_path {
                None => self.set_base(String::new(), now),
                Some(base_path) => self.git.jobs.push(Job::Base {
                    generation,
                    path,
                    root,
                    rev: self.git.span.base_rev().to_string(),
                    base_path,
                }),
            },
            _ => {
                let source = self.source.clone();
                self.set_base(source, now);
            }
        }
    }

    /// The base's copy landed. Dropped when another read started since, or another file is shown.
    pub fn take_base(
        &mut self,
        generation: u64,
        path: &Path,
        result: Result<String, String>,
        now: Instant,
    ) -> Outcome {
        // Also dropped when `d` was left meanwhile (`stop_head_marks` bumps the generation).
        if generation != self.git.base_generation || self.path.as_deref() != Some(path) {
            return Outcome::Ignore;
        }
        match result {
            Ok(base) => self.set_base(base, now),
            Err(e) => {
                self.git.landing = None;
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.notify(
                    &format!(
                        "cannot read {} as committed: {}",
                        one_line(&name),
                        one_line(&e)
                    ),
                    4000,
                    now,
                );
            }
        }
        Outcome::Paint
    }

    /// Mark everything the file shown differs from `base` by.
    fn set_base(&mut self, base: String, now: Instant) {
        // A binary base copy: there is nothing to line up against.
        let sniff = &base.as_bytes()[..base.len().min(BINARY_SNIFF_BYTES)];
        let base = if sniff.contains(&0) {
            self.source.clone()
        } else {
            base
        };
        let hunks = diff_lines(&base, &self.source);
        self.git.base = Some(base);
        self.no_marks = if hunks.is_empty() {
            NoMarks::SameAsHead
        } else {
            NoMarks::NothingShown
        };
        self.changes = (!hunks.is_empty()).then_some(hunks);
        self.marks = None;
        self.change_current = None;
        self.relayout(None);
        self.land(now);
    }

    // ---- `{` / `}` across the listed files ----

    /// In `d` with its files listed, `{` / `}` go on past a file's first / last change.
    pub(super) fn steps_across_files(&self) -> bool {
        self.git.head_marks && self.explorer.as_ref().is_some_and(|e| e.tree().filtered())
    }

    /// `d`: `{` / `}` with no change before / after the one shown goes straight on to the
    /// previous / next listed file, which opens at its last / first change. A file whose diff is
    /// still being read is not left: a quick press must not skip it unseen.
    pub(super) fn step_past_edge(&mut self, forward: bool, now: Instant) -> Outcome {
        let has_changes = self.marks.as_ref().is_some_and(|m| !m.targets.is_empty());
        let reading = self.git.base.is_none() && !self.git.shown_notice;
        let neighbour = match (&self.path, &self.explorer) {
            (Some(path), Some(explorer)) => explorer.neighbour_file(path, forward),
            _ => None,
        };
        let Some(next) = neighbour else {
            if !has_changes {
                return self.say(no_marks_message(self.no_marks), now);
            }
            return self.say(edge_message(forward), now);
        };
        if reading && !has_changes {
            return self.say("changes not read yet", now);
        }
        let height = self.explorer_height();
        if let Some(explorer) = self.explorer.as_mut() {
            explorer.select(&next, Some(height));
        }
        self.git.landing = Some((next.clone(), forward));
        Outcome::Select(next)
    }

    /// The diff of a file `{` / `}` went on to is in: go to its first change (stepping forward)
    /// or its last.
    fn land(&mut self, now: Instant) {
        let Some((path, forward)) = self.git.landing.take() else {
            return;
        };
        if self.path.as_ref() != Some(&path) {
            return;
        }
        let count = self.marks.as_ref().map_or(0, |m| m.targets.len());
        if count == 0 {
            return;
        }
        let index = if forward { 0 } else { count - 1 };
        self.change_current = Some(index);
        self.reveal_target(index);
        self.notify(&step_message(index, count, false, forward), NOTE_MS, now);
    }

    /// Browse mode: where to read `path` from when `c` / `d` lists it and git has the copy to
    /// show: deleted, as the base has it; else, once the span ends at a commit, as that has it.
    /// None: read from disk.
    pub fn committed_copy(&self, path: &Path) -> Option<CommittedFile> {
        let explorer = self.explorer.as_ref()?;
        let change = explorer.change_of(path)?;
        let root = explorer.root().to_path_buf();
        if change.kind == ChangeKind::D {
            return Some(CommittedFile {
                root,
                rev: self.git.span.base_rev().to_string(),
                repo_path: change.base_path.clone()?,
                deleted: true,
            });
        }
        Some(CommittedFile {
            root,
            rev: self.git.span.tip.clone()?,
            repo_path: change.repo_path.clone(),
            deleted: false,
        })
    }

    // ---- the content search ----

    /// `s`, `/` in the explorer: the content search prompt, the explorer shown.
    pub(super) fn open_grep(&mut self) -> Outcome {
        self.show_explorer();
        self.git.search_target = SearchTarget::Grep;
        self.set_mode(Mode::Search);
        self.prompt.clear();
        Outcome::Paint
    }

    /// The content search prompt changed: search once typing pauses, if enough is typed. Too
    /// little typed lists every file again, so the list never shows a text the prompt no longer
    /// holds.
    pub(super) fn schedule_grep(&mut self, now: Instant) {
        self.git.grep_due = None;
        let text = self.prompt.clone();
        if text.chars().count() >= GREP_MIN_CHARS {
            self.git.grep_due = Some((now + GREP_DEBOUNCE, text));
            return;
        }
        let height = self.explorer_height();
        let path = self.path.clone();
        let Some(explorer) = self.explorer.as_mut() else {
            return;
        };
        if explorer.grep_query().is_none() {
            return;
        }
        explorer.clear_grep();
        if let Some(path) = path {
            explorer.select(&path, Some(height));
        }
    }

    /// The pause is over: run the search. True when it started.
    pub(super) fn grep_tick(&mut self, now: Instant) -> bool {
        let Some((at, _)) = &self.git.grep_due else {
            return false;
        };
        if *at > now {
            return false;
        }
        let Some((_, text)) = self.git.grep_due.take() else {
            return false;
        };
        self.queue_grep(&text);
        true
    }

    /// Enter on the content search prompt: search now, however short the text; nothing typed
    /// ends the search.
    pub(super) fn submit_grep(&mut self, now: Instant) -> Outcome {
        self.git.grep_due = None;
        let text = self.prompt.clone();
        if !text.is_empty() {
            self.queue_grep(&text);
            return Outcome::Paint;
        }
        if self
            .explorer
            .as_ref()
            .is_some_and(|e| e.grep_query().is_some())
        {
            return self.end_grep(now);
        }
        Outcome::Paint
    }

    /// Esc: end the content search, the document's kept (a second Esc ends that).
    pub(super) fn end_grep(&mut self, now: Instant) -> Outcome {
        self.git.grep_due = None;
        let height = self.explorer_height();
        let path = self.path.clone();
        let Some(explorer) = self.explorer.as_mut() else {
            return Outcome::Ignore;
        };
        explorer.clear_grep();
        if let Some(path) = path {
            explorer.select(&path, Some(height));
        }
        let note = if explorer.showing_changes() {
            "showing every changed file"
        } else {
            "showing every file"
        };
        self.say(note, now)
    }

    /// The files containing the text were listed: search the document for it too, so the file
    /// shown opens at its first match and `n` / `N` step through it. The file shown stays if it
    /// matches, else the first match is shown (`Select`).
    pub fn take_grep(
        &mut self,
        ticket: &Ticket,
        result: Result<Option<GrepResult>, String>,
        now: Instant,
    ) -> Outcome {
        let height = self.explorer_height();
        let Some(explorer) = self.explorer.as_mut() else {
            return Outcome::Ignore;
        };
        match explorer.take_grep(ticket, result) {
            Ok(Fetched::Superseded | Fetched::Unchanged) => return Outcome::Ignore,
            Ok(Fetched::NotGit) => {
                self.notify(
                    "not in a git repository: content search needs git",
                    3000,
                    now,
                );
                return Outcome::Paint;
            }
            Err(e) => {
                self.notify(&format!("cannot search the files: {e}"), 4000, now);
                return Outcome::Paint;
            }
            Ok(Fetched::Shown) => {}
        }
        let Some(text) = explorer.grep_query().map(str::to_string) else {
            return Outcome::Paint;
        };
        if let Some(path) = self.path.clone()
            && explorer.select(&path, Some(height))
        {
            self.set_matches(&text, true);
            self.reveal_first_match();
            return Outcome::Paint;
        }
        let first = explorer.first_file();
        self.set_matches(&text, true);
        match first {
            Some(first) => {
                if let Some(explorer) = self.explorer.as_mut() {
                    explorer.select(&first, Some(height));
                }
                // The file opens at its first match (`open`).
                Outcome::Select(first)
            }
            None => Outcome::Paint,
        }
    }

    /// In a content search, a file opens at its first match.
    pub(super) fn reveal_grep_match(&mut self) {
        let grep = self.explorer.as_ref().and_then(|e| e.grep_query());
        let searching = self.search.as_ref().map(|s| s.query.as_str());
        if grep.is_some() && grep == searching {
            self.reveal_first_match();
        }
    }

    fn reveal_first_match(&mut self) {
        let Some(line) = self.search.as_mut().and_then(|s| {
            let first = s.matches.first()?;
            s.current = 0;
            Some(first.line)
        }) else {
            return;
        };
        self.reveal_line(line);
    }
}
