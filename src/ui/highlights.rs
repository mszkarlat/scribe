// The viewer's highlighted blocks: filled by the highlight thread's progress, read by layout.
// A layout that meets a block not yet (fully) highlighted asks the thread for it. Two layouts ask:
// the document's and the find box's preview. The thread drops a block that a newer request leaves
// out, so each keeps its own set and the thread is always sent both, or the two would take turns
// starting each other's blocks over.
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::mpsc::Sender;

use crate::highlight::worker::{BlockKey, Job, Progress};
use crate::layout::Highlighted;

/// Blocks kept; a document rarely has more, and a resize lays out every block again.
const CACHE_BLOCKS: usize = 1024;

/// Whose layout missed the blocks: each keeps its own set until it lays out again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asker {
    Document,
    Preview,
}

struct Entry {
    lines: Highlighted,
    done: bool,
}

pub struct Highlights {
    jobs: Sender<Vec<Job>>,
    entries: HashMap<BlockKey, Entry>,
    /// Oldest first, for eviction.
    order: VecDeque<BlockKey>,
    /// Blocks the current layout asked for and does not have whole.
    misses: RefCell<Vec<Job>>,
    /// Each asker's misses from its last layout; the preview's are sent first.
    preview: RefCell<Vec<Job>>,
    document: RefCell<Vec<Job>>,
    /// The blocks last sent to the thread: the same set is not sent again, or the thread would
    /// start over on a block it is already working on.
    last_sent: RefCell<Vec<BlockKey>>,
}

impl Highlights {
    pub fn new(jobs: Sender<Vec<Job>>) -> Highlights {
        Highlights {
            jobs,
            entries: HashMap::new(),
            order: VecDeque::new(),
            misses: RefCell::new(Vec::new()),
            preview: RefCell::new(Vec::new()),
            document: RefCell::new(Vec::new()),
            last_sent: RefCell::new(Vec::new()),
        }
    }

    /// For layout: the block's lines as far as they are done. A block not done is noted, to be
    /// asked for once the layout ends (`request_missing`).
    pub fn lookup(&self, code: &str, lang: &str) -> Option<Highlighted> {
        let key = BlockKey::of(code, lang);
        let entry = self.entries.get(&key);
        if !entry.is_some_and(|e| e.done) {
            let mut misses = self.misses.borrow_mut();
            if !misses.iter().any(|j| j.key == key) {
                misses.push(Job {
                    key,
                    lang: lang.to_string(),
                    code: Arc::from(code),
                });
            }
        }
        entry.map(|e| e.lines.clone())
    }

    /// The blocks the layout just made missed are now `asker`'s; send the thread both askers'
    /// (replacing what it was asked before), unless it was sent the same blocks last. Fails only
    /// when the thread is gone.
    pub fn request_missing(&self, asker: Asker) -> Result<(), String> {
        let misses = std::mem::take(&mut *self.misses.borrow_mut());
        *self.wanted(asker).borrow_mut() = misses;
        let mut set: Vec<Job> = Vec::new();
        let preview = self.preview.borrow();
        let document = self.document.borrow();
        for job in preview.iter().chain(document.iter()) {
            let done = self.entries.get(&job.key).is_some_and(|e| e.done);
            if !done && !set.iter().any(|j| j.key == job.key) {
                set.push(job.clone());
            }
        }
        let keys: Vec<BlockKey> = set.iter().map(|j| j.key).collect();
        if set.is_empty() || *self.last_sent.borrow() == keys {
            return Ok(());
        }
        *self.last_sent.borrow_mut() = keys;
        self.jobs
            .send(set)
            .map_err(|_| "the highlight thread stopped".to_string())
    }

    /// `asker` no longer shows its blocks (the preview closed): they are left out of the next
    /// request. Nothing is sent now.
    pub fn forget(&self, asker: Asker) {
        self.wanted(asker).borrow_mut().clear();
    }

    /// Whether `asker`'s last layout missed the block `key`.
    pub fn wants(&self, asker: Asker, key: BlockKey) -> bool {
        self.wanted(asker).borrow().iter().any(|j| j.key == key)
    }

    fn wanted(&self, asker: Asker) -> &RefCell<Vec<Job>> {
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
            } => {
                if !self.entries.contains_key(&key) {
                    self.order.push_back(key);
                    self.entries.insert(
                        key,
                        Entry {
                            lines: Arc::new(Vec::new()),
                            done: false,
                        },
                    );
                }
                let entry = self.entries.get_mut(&key).expect("inserted above");
                // A block already done: a second pass the thread started on a stale request.
                if entry.done {
                    return Ok(false);
                }
                let changed = !lines.is_empty() || done != entry.done;
                let held = Arc::make_mut(&mut entry.lines);
                // A block started over (it was dropped half done and asked for again) restarts here.
                held.truncate(from);
                held.extend(lines);
                entry.done = done;
                self.evict();
                Ok(changed)
            }
            Progress::Failed { key, error } => {
                if let Some(entry) = self.entries.get_mut(&key) {
                    entry.done = true;
                }
                Err(error)
            }
        }
    }

    fn evict(&mut self) {
        while self.order.len() > CACHE_BLOCKS {
            if let Some(old) = self.order.pop_front() {
                self.entries.remove(&old);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{self, Receiver};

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
}
