// The viewer's highlighted blocks: filled by the highlight thread's progress, read by layout.
// A layout that meets a block not yet (fully) highlighted asks the thread for it. Two layouts ask:
// the document's and the find box's preview. The thread drops a block that a newer request leaves
// out, so each keeps its own set and the thread is always sent both, or the two would take turns
// starting each other's blocks over.
//
// The cache is bounded by an estimate of the bytes its lines hold, not by a count of blocks: a file
// shown as code is one block, and every reload of it is a new one. The blocks the current layouts
// looked up, and those the thread was last sent, are never evicted, however many or large: the
// screen needs them, and evicting one would only have the next layout ask for it again. The rest
// leave least recently looked up first, once the total passes the budget.
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::mpsc::Sender;

use crate::highlight::worker::{BlockKey, Job, Progress};
use crate::layout::Highlighted;
use crate::style::text::Segment;

/// Estimated bytes of highlighted lines kept, past which only the current layouts' are. A block
/// costs about 12 times its source (an 88-byte `Segment` per span: a 2 MB Dart file is 24 MB), so
/// this holds about a hundred ordinary source files, or two 2 MB ones, to come back to without
/// highlighting them again.
const CACHE_BYTES: usize = 64 << 20;

/// Whose layout looked the blocks up: each keeps its own set until it lays out again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asker {
    Document,
    Preview,
}

struct Entry {
    lines: Highlighted,
    done: bool,
    /// Estimated heap bytes of `lines` (`cost`).
    bytes: usize,
    /// The tick of the last lookup, for evicting the least recently used.
    used: Cell<u64>,
}

/// What one layout looked up.
#[derive(Default)]
struct Asks {
    /// Every block it looked up, done or not: these are kept.
    keys: HashSet<BlockKey>,
    /// The ones not done, in the order met: these are asked for.
    misses: Vec<Job>,
}

pub struct Highlights {
    jobs: Sender<Vec<Job>>,
    entries: HashMap<BlockKey, Entry>,
    /// Sum of the entries' `bytes`.
    bytes: usize,
    budget: usize,
    /// Counts lookups, to stamp `Entry::used`.
    clock: Cell<u64>,
    /// The layout under way's lookups, until `request_missing` names its asker.
    layout: RefCell<Asks>,
    /// Each asker's lookups from its last layout; the preview's misses are sent first.
    preview: RefCell<Asks>,
    document: RefCell<Asks>,
    /// The blocks last sent to the thread: the same set is not sent again, or the thread would
    /// start over on a block it is already working on.
    last_sent: RefCell<Vec<BlockKey>>,
}

/// Estimated heap bytes of highlighted lines: each line's vector of segments and their text.
fn cost(lines: &[Vec<Segment>]) -> usize {
    let mut bytes = 0;
    for line in lines {
        bytes += size_of::<Vec<Segment>>() + line.capacity() * size_of::<Segment>();
        for segment in line {
            bytes += segment.text.capacity();
        }
    }
    bytes
}

impl Highlights {
    pub fn new(jobs: Sender<Vec<Job>>) -> Highlights {
        Highlights::with_budget(jobs, CACHE_BYTES)
    }

    fn with_budget(jobs: Sender<Vec<Job>>, budget: usize) -> Highlights {
        Highlights {
            jobs,
            entries: HashMap::new(),
            bytes: 0,
            budget,
            clock: Cell::new(0),
            layout: RefCell::new(Asks::default()),
            preview: RefCell::new(Asks::default()),
            document: RefCell::new(Asks::default()),
            last_sent: RefCell::new(Vec::new()),
        }
    }

    fn tick(&self) -> u64 {
        let now = self.clock.get() + 1;
        self.clock.set(now);
        now
    }

    /// For layout: the block's lines as far as they are done. The block is noted, to be kept
    /// while this layout is current and, if not done, asked for once it ends (`request_missing`).
    pub fn lookup(&self, code: &str, lang: &str) -> Option<Highlighted> {
        let key = BlockKey::of(code, lang);
        let entry = self.entries.get(&key);
        if let Some(e) = entry {
            e.used.set(self.tick());
        }
        let done = entry.is_some_and(|e| e.done);
        let mut layout = self.layout.borrow_mut();
        let first = layout.keys.insert(key);
        if first && !done {
            layout.misses.push(Job {
                key,
                lang: lang.to_string(),
                code: Arc::from(code),
            });
        }
        entry.map(|e| e.lines.clone())
    }

    /// The blocks the layout just looked up are now `asker`'s; send the thread both askers'
    /// misses (replacing what it was asked before), unless it was sent the same blocks last. With
    /// none missing, an empty set is sent once, so the thread drops what it was still doing. Fails
    /// only when the thread is gone.
    pub fn request_missing(&self, asker: Asker) -> Result<(), String> {
        let asks = std::mem::take(&mut *self.layout.borrow_mut());
        *self.wanted(asker).borrow_mut() = asks;
        let mut set: Vec<Job> = Vec::new();
        let mut seen: HashSet<BlockKey> = HashSet::new();
        let preview = self.preview.borrow();
        let document = self.document.borrow();
        for job in preview.misses.iter().chain(document.misses.iter()) {
            let done = self.entries.get(&job.key).is_some_and(|e| e.done);
            if !done && seen.insert(job.key) {
                set.push(job.clone());
            }
        }
        let keys: Vec<BlockKey> = set.iter().map(|j| j.key).collect();
        if *self.last_sent.borrow() == keys {
            return Ok(());
        }
        *self.last_sent.borrow_mut() = keys;
        self.jobs
            .send(set)
            .map_err(|_| "the highlight thread stopped".to_string())
    }

    /// `asker` no longer shows its blocks (the preview closed): they are left out of the next
    /// request and may be evicted. Nothing is sent now.
    pub fn forget(&self, asker: Asker) {
        *self.wanted(asker).borrow_mut() = Asks::default();
    }

    /// Whether `asker`'s last layout missed the block `key`.
    pub fn wants(&self, asker: Asker, key: BlockKey) -> bool {
        self.wanted(asker)
            .borrow()
            .misses
            .iter()
            .any(|j| j.key == key)
    }

    fn wanted(&self, asker: Asker) -> &RefCell<Asks> {
        match asker {
            Asker::Document => &self.document,
            Asker::Preview => &self.preview,
        }
    }

    /// Take the thread's progress in. Ok(true) when the shown lines change; Err names a failure.
    pub fn take(&mut self, progress: Progress) -> Result<bool, String> {
        match progress {
            Progress::Lines {
                key,
                from,
                lines,
                done,
            } => self.take_lines(key, from, lines, done),
            Progress::Failed { key, error } => {
                if let Some(entry) = self.entries.get_mut(&key) {
                    entry.done = true;
                }
                Err(error)
            }
        }
    }

    fn take_lines(
        &mut self,
        key: BlockKey,
        from: usize,
        lines: Vec<Vec<Segment>>,
        done: bool,
    ) -> Result<bool, String> {
        let held = self.entries.get(&key).map_or(0, |e| e.lines.len());
        // Lines past a gap: the block was evicted half done, after a newer set left it out but
        // before the thread read that set. Kept, they would sit at the wrong rows. Should the
        // block be asked for again meanwhile, the thread finishes it without starting over, so at
        // its end the next request is sent even if unchanged, and the block starts from line one.
        if from > held {
            if done {
                self.last_sent.borrow_mut().clear();
            }
            return Ok(done);
        }
        if !self.entries.contains_key(&key) {
            let used = Cell::new(self.tick());
            let entry = Entry {
                lines: Arc::new(Vec::new()),
                done: false,
                bytes: 0,
                used,
            };
            self.entries.insert(key, entry);
        }
        let entry = self.entries.get_mut(&key).expect("inserted above");
        // A block already done: a second pass the thread started on a stale request.
        if entry.done {
            return Ok(false);
        }
        let changed = !lines.is_empty() || done != entry.done;
        // Counted before `make_mut`, which may copy the lines, so what leaves is what was added.
        let removed = cost(&entry.lines[from..]);
        let added = cost(&lines);
        let held = Arc::make_mut(&mut entry.lines);
        // A block started over (it was dropped half done and asked for again) restarts here.
        held.truncate(from);
        held.extend(lines);
        entry.bytes = entry.bytes - removed + added;
        entry.done = done;
        self.bytes = self.bytes - removed + added;
        self.evict();
        Ok(changed)
    }

    /// Past the budget: drop the blocks no current layout looked up and the thread was not last
    /// sent, least recently looked up first, until back under it or none are left.
    fn evict(&mut self) {
        if self.bytes <= self.budget {
            return;
        }
        let mut kept: HashSet<BlockKey> = HashSet::new();
        kept.extend(self.document.borrow().keys.iter().copied());
        kept.extend(self.preview.borrow().keys.iter().copied());
        kept.extend(self.last_sent.borrow().iter().copied());
        let mut old: Vec<(u64, BlockKey)> = self
            .entries
            .iter()
            .filter(|(key, _)| !kept.contains(*key))
            .map(|(key, entry)| (entry.used.get(), *key))
            .collect();
        old.sort_unstable_by_key(|(used, _)| *used);
        for (_, key) in old {
            if self.bytes <= self.budget {
                break;
            }
            if let Some(entry) = self.entries.remove(&key) {
                self.bytes -= entry.bytes;
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::text::{Style, seg};
    use std::sync::mpsc::{self, Receiver};

    /// Lines as the thread would send them for `code`, one segment a line.
    fn lines_of(code: &str) -> Vec<Vec<Segment>> {
        code.split('\n')
            .map(|line| vec![seg(line, &Style::PLAIN)])
            .collect()
    }

    fn finish(h: &mut Highlights, code: &str) {
        let lines = lines_of(code);
        let progress = Progress::Lines {
            key: BlockKey::of(code, "rust"),
            from: 0,
            lines,
            done: true,
        };
        h.take(progress).expect("lines");
    }

    fn held(h: &Highlights, code: &str) -> bool {
        h.entries.contains_key(&BlockKey::of(code, "rust"))
    }

    fn recount(h: &Highlights) -> usize {
        h.entries.values().map(|e| cost(&e.lines)).sum()
    }

    fn lay_out(h: &Highlights, codes: &[&str], asker: Asker) {
        for code in codes {
            h.lookup(code, "rust");
        }
        h.request_missing(asker).expect("the thread listens");
    }

    fn sent(rx: &Receiver<Vec<Job>>) -> Vec<Vec<String>> {
        rx.try_iter()
            .map(|set| set.iter().map(|j| j.code.to_string()).collect())
            .collect()
    }

    #[test]
    fn the_document_and_the_preview_are_sent_together_not_in_turns() {
        let (jobs, rx) = mpsc::channel();
        let h = Highlights::new(jobs);
        lay_out(&h, &["doc"], Asker::Document);
        lay_out(&h, &["preview", "doc"], Asker::Preview);
        // The document laid out again (highlight progress) misses the same: nothing new is sent.
        lay_out(&h, &["doc"], Asker::Document);
        assert_eq!(
            sent(&rx),
            [vec!["doc"], vec!["preview", "doc"]],
            "the preview's first, each block once"
        );
    }

    #[test]
    fn a_closed_preview_and_finished_blocks_are_left_out() {
        let (jobs, rx) = mpsc::channel();
        let mut h = Highlights::new(jobs);
        lay_out(&h, &["preview"], Asker::Preview);
        h.take(Progress::Lines {
            key: BlockKey::of("preview", "rust"),
            from: 0,
            lines: Vec::new(),
            done: true,
        })
        .expect("lines");
        lay_out(&h, &["doc"], Asker::Document);
        lay_out(&h, &["other"], Asker::Preview);
        h.forget(Asker::Preview);
        lay_out(&h, &["doc"], Asker::Document);
        assert_eq!(
            sent(&rx),
            [
                vec!["preview"],
                vec!["doc"],
                vec!["other", "doc"],
                vec!["doc"]
            ]
        );
    }

    #[test]
    fn many_versions_of_a_large_block_stay_within_the_budget() {
        let version = |v: usize| format!("// version {v}\n{}", "let x = 1;\n".repeat(2000));
        let one = cost(&lines_of(&version(0)));
        let budget = one * 3;
        let (jobs, _rx) = mpsc::channel();
        let mut h = Highlights::with_budget(jobs, budget);
        for v in 0..50 {
            // A file shown as code, reloaded: each version is a new block, and every other one is
            // superseded half done, as when reloads come faster than the thread finishes.
            let code = version(v);
            lay_out(&h, &[&code], Asker::Document);
            let key = BlockKey::of(&code, "rust");
            let mut lines = lines_of(&code);
            if v % 2 == 1 {
                lines.truncate(1000);
            }
            h.take(Progress::Lines {
                key,
                from: 0,
                lines,
                done: v % 2 == 0,
            })
            .expect("lines");
            assert!(h.bytes <= budget, "{} past {budget} at {v}", h.bytes);
            assert_eq!(
                h.bytes,
                recount(&h),
                "the running total is the entries' cost"
            );
            assert!(held(&h, &code), "the shown version is kept");
        }
        assert!(h.entries.len() <= 4, "{} versions kept", h.entries.len());
    }

    #[test]
    fn blocks_the_layouts_looked_up_are_kept_past_the_budget() {
        let (jobs, _rx) = mpsc::channel();
        let mut h = Highlights::with_budget(jobs, 1);
        lay_out(&h, &["a", "b"], Asker::Document);
        lay_out(&h, &["c"], Asker::Preview);
        for code in ["a", "b", "c", "stale"] {
            finish(&mut h, code);
        }
        assert!(held(&h, "a") && held(&h, "b") && held(&h, "c"));
        assert!(!held(&h, "stale"), "nobody looked it up: it goes at once");
        // The document drops "b", the preview closes: both may go now.
        lay_out(&h, &["a"], Asker::Document);
        h.forget(Asker::Preview);
        finish(&mut h, "other");
        assert!(held(&h, "a"));
        assert!(!held(&h, "b") && !held(&h, "c"));
        assert_eq!(h.bytes, recount(&h));
    }

    #[test]
    fn the_least_recently_looked_up_leave_first() {
        let (jobs, _rx) = mpsc::channel();
        let mut h = Highlights::with_budget(jobs, 0);
        lay_out(&h, &["old", "older"], Asker::Document);
        finish(&mut h, "old");
        finish(&mut h, "older");
        lay_out(&h, &["older", "old"], Asker::Document);
        h.budget = cost(&lines_of("old")) * 2;
        // Neither is shown now; "old" was looked up last.
        lay_out(&h, &["new"], Asker::Document);
        finish(&mut h, "new");
        assert!(held(&h, "new") && held(&h, "old"));
        assert!(!held(&h, "older"));
    }

    #[test]
    fn more_blocks_than_ever_fitted_reach_a_steady_state() {
        let (jobs, rx) = mpsc::channel();
        let mut h = Highlights::new(jobs);
        let codes: Vec<String> = (0..1100).map(|i| format!("fn f{i}() {{}}")).collect();
        let codes: Vec<&str> = codes.iter().map(String::as_str).collect();
        lay_out(&h, &codes, Asker::Document);
        assert_eq!(
            sent(&rx).concat().len(),
            1100,
            "every block is asked for once"
        );
        for code in &codes {
            finish(&mut h, code);
        }
        // The layout after the last block: all are there, and the thread is told it is done.
        lay_out(&h, &codes, Asker::Document);
        assert_eq!(sent(&rx), [Vec::<String>::new()]);
        for _ in 0..2 {
            lay_out(&h, &codes, Asker::Document);
        }
        assert!(sent(&rx).is_empty(), "nothing is asked for again");
        assert_eq!(h.entries.len(), 1100);
        assert!(codes.iter().all(|code| h.lookup(code, "rust").is_some()));
    }

    #[test]
    fn lines_past_a_gap_are_not_kept_and_the_block_is_asked_for_again() {
        let (jobs, rx) = mpsc::channel();
        let mut h = Highlights::new(jobs);
        lay_out(&h, &["a"], Asker::Document);
        let gap = |done| Progress::Lines {
            key: BlockKey::of("a", "rust"),
            from: 64,
            lines: lines_of("x"),
            done,
        };
        assert!(!h.take(gap(false)).expect("lines"));
        assert!(!held(&h, "a"), "lines 64.. are not kept as lines 0..");
        assert!(h.take(gap(true)).expect("lines"), "its end lays out again");
        lay_out(&h, &["a"], Asker::Document);
        assert_eq!(
            sent(&rx),
            [vec!["a"], vec!["a"]],
            "asked for again, from the start"
        );
    }
}
