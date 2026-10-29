// The viewer's highlighted blocks: filled by the highlight thread's progress, read by layout.
// A layout that meets a block not yet (fully) highlighted asks the thread for it.
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::mpsc::Sender;

use crate::highlight::worker::{BlockKey, Job, Progress};
use crate::layout::Highlighted;

/// Blocks kept; a document rarely has more, and a resize lays out every block again.
const CACHE_BLOCKS: usize = 1024;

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

    /// Send the blocks the last layout missed to the highlight thread (replacing what it was asked
    /// before). Fails only when the thread is gone.
    pub fn request_missing(&self) -> Result<(), String> {
        let misses = std::mem::take(&mut *self.misses.borrow_mut());
        let keys: Vec<BlockKey> = misses.iter().map(|j| j.key).collect();
        if misses.is_empty() || *self.last_sent.borrow() == keys {
            return Ok(());
        }
        *self.last_sent.borrow_mut() = keys;
        self.jobs
            .send(misses)
            .map_err(|_| "the highlight thread stopped".to_string())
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
