// The main thread's side of diagram rendering: cache lookups for layout, a queue of renders for
// the worker (one at a time), and the Kitty transmissions to write before painting placeholders.
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::mpsc::Sender;
use std::time::Duration;

use sha2::{Digest, Sha256};

use super::cache::DiagramCache;
use super::kitty::{MAX_CELLS, delete_sequence, transmit_sequence};
use super::render::{RenderRequest, Rendered};
use super::worker::{Finished, Job, spawn_renderer};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiagramStatus {
    Ready {
        image_id: u32,
        cols: usize,
        rows: usize,
    },
    Pending,
    Failed(String),
}

/// How long one render may take before it is given up.
const DEADLINE: Duration = Duration::from_secs(20);
/// Entries kept: beyond this, entries the last layout did not ask for are dropped.
const MAX_ENTRIES: usize = 64;
/// A fence longer than this is not rendered: no diagram that size could be read.
const MAX_SOURCE_CHARS: usize = 50_000;
/// After this many renders hit the deadline, the document's other diagrams are not tried: N slow
/// fences would otherwise pin a core for N × 20 s. The count starts over when a render succeeds,
/// or when a layout no longer asks for any fence that timed out.
const MAX_TIMEOUTS: usize = 3;

struct Entry {
    status: DiagramStatus,
    rendered: Option<Rendered>,
    transmitted: bool,
}

struct Queued {
    key: String,
    request: RenderRequest,
}

struct Inner {
    entries: HashMap<String, Entry>,
    /// Insertion order of `entries`, for eviction.
    order: VecDeque<String>,
    queue: VecDeque<Queued>,
    /// The job the worker is on: its id and key.
    current: Option<(u64, String)>,
    next_job: u64,
    next_image: u32,
    timeouts: usize,
    timed_out_keys: HashSet<String>,
    /// This layout was told "not tried" for a fence: it is laid out again once the count resets.
    deferred: bool,
    /// What the last layout asked for, and the one being collected.
    in_use: HashSet<u32>,
    requested: HashSet<String>,
    collecting: Option<(HashSet<u32>, HashSet<String>)>,
    sent_ids: HashSet<u32>,
    cache: DiagramCache,
    /// A note for the status bar (a cache that could not be written).
    problem: Option<String>,
}

pub struct DiagramService {
    inner: RefCell<Inner>,
    jobs: Sender<Job>,
    cell_w: usize,
    cell_h: usize,
    bg: String,
    fg: String,
}

impl DiagramService {
    /// `deliver` gets each finished render (from the worker's thread): the caller hands it back
    /// through `take_finished` on the main thread.
    pub fn new(
        cell_w: usize,
        cell_h: usize,
        bg: String,
        fg: String,
        cache: DiagramCache,
        deliver: impl Fn(Finished) -> bool + Send + 'static,
    ) -> DiagramService {
        let jobs = spawn_renderer(DEADLINE, deliver);
        DiagramService {
            inner: RefCell::new(Inner {
                entries: HashMap::new(),
                order: VecDeque::new(),
                queue: VecDeque::new(),
                current: None,
                next_job: 1,
                next_image: first_image_id(std::process::id()),
                timeouts: 0,
                timed_out_keys: HashSet::new(),
                deferred: false,
                in_use: HashSet::new(),
                requested: HashSet::new(),
                collecting: None,
                sent_ids: HashSet::new(),
                cache,
                problem: None,
            }),
            jobs,
            cell_w,
            cell_h,
            bg,
            fg,
        }
    }

    /// For layout, between `begin_layout` and `end_layout`. A miss queues a render and reports
    /// `Pending`; a fence too long, or one asked for while the timeout budget is spent, reports
    /// `Failed` without an entry, so it is looked at afresh next time.
    pub fn status(&self, source: &str, max_cols: usize) -> DiagramStatus {
        if source.chars().count() > MAX_SOURCE_CHARS {
            return DiagramStatus::Failed(format!(
                "diagram source over {MAX_SOURCE_CHARS} characters is not rendered"
            ));
        }
        let request = RenderRequest {
            source: source.to_string(),
            bg: self.bg.clone(),
            fg: self.fg.clone(),
            max_cols: max_cols.min(MAX_CELLS),
            cell_w: self.cell_w,
            cell_h: self.cell_h,
        };
        let mut inner = self.inner.borrow_mut();
        let inner = &mut *inner;
        let key = inner.cache.key(&request);
        match &mut inner.collecting {
            Some((_, requested)) => requested.insert(key.clone()),
            None => inner.requested.insert(key.clone()),
        };
        if !inner.entries.contains_key(&key) {
            if let Some(cached) = inner.cache.get(&key) {
                ready(inner, &key, cached);
            } else if inner.timeouts >= MAX_TIMEOUTS {
                inner.deferred = true;
                return DiagramStatus::Failed(format!(
                    "not tried: {MAX_TIMEOUTS} diagrams in this document already timed out"
                ));
            } else {
                insert(
                    inner,
                    &key,
                    Entry {
                        status: DiagramStatus::Pending,
                        rendered: None,
                        transmitted: false,
                    },
                );
                self.enqueue(inner, key.clone(), request);
            }
        }
        let status = inner.entries[&key].status.clone();
        if let DiagramStatus::Ready { image_id, .. } = status {
            match &mut inner.collecting {
                Some((in_use, _)) => in_use.insert(image_id),
                None => inner.in_use.insert(image_id),
            };
        }
        status
    }

    pub fn begin_layout(&self) {
        let mut inner = self.inner.borrow_mut();
        inner.collecting = Some((HashSet::new(), HashSet::new()));
        inner.deferred = false;
    }

    /// The layout succeeded: what it asked for is now what is shown. When no fence that timed out
    /// is asked for any more, the timeout budget starts over; true when this layout was told
    /// "not tried" then, so it must run again.
    pub fn end_layout(&self) -> bool {
        let mut inner = self.inner.borrow_mut();
        let Some((in_use, requested)) = inner.collecting.take() else {
            return false;
        };
        inner.in_use = in_use;
        inner.requested = requested;
        let still_asked = inner
            .timed_out_keys
            .iter()
            .any(|k| inner.requested.contains(k));
        if inner.timeouts > 0 && !still_asked {
            inner.timeouts = 0;
            inner.timed_out_keys.clear();
            return inner.deferred;
        }
        false
    }

    fn enqueue(&self, inner: &mut Inner, key: String, request: RenderRequest) {
        // A render of the same fence at another width (a resize) is stale before it starts: drop
        // it, and forget its entry so that width is rendered afresh if it is asked for again.
        let stale: Vec<String> = inner
            .queue
            .iter()
            .filter(|q| q.request.source == request.source)
            .map(|q| q.key.clone())
            .collect();
        inner.queue.retain(|q| q.request.source != request.source);
        for k in stale {
            inner.entries.remove(&k);
        }
        inner.queue.push_back(Queued { key, request });
        self.pump(inner);
    }

    /// Send the next job to the worker, if it is idle.
    fn pump(&self, inner: &mut Inner) {
        if inner.current.is_some() {
            return;
        }
        let Some(next) = inner.queue.pop_front() else {
            return;
        };
        let id = inner.next_job;
        inner.next_job += 1;
        inner.current = Some((id, next.key));
        if self
            .jobs
            .send(Job {
                id,
                request: next.request,
            })
            .is_err()
        {
            let (_, key) = inner.current.take().expect("set above");
            insert(
                inner,
                &key,
                Entry {
                    status: DiagramStatus::Failed("the renderer thread stopped".into()),
                    rendered: None,
                    transmitted: false,
                },
            );
        }
    }

    /// A render finished (handed over from the worker's thread). True: lay out again.
    pub fn take_finished(&self, finished: Finished) -> bool {
        let mut inner = self.inner.borrow_mut();
        let inner = &mut *inner;
        let Some((id, key)) = inner.current.take() else {
            return false;
        };
        if id != finished.id {
            inner.current = Some((id, key));
            return false;
        }
        match finished.result {
            Ok(rendered) => {
                // The renderer is keeping up again.
                inner.timeouts = 0;
                inner.timed_out_keys.clear();
                if let Err(e) = inner.cache.set(&key, &rendered) {
                    inner.problem = Some(format!("diagram cache not written: {e}"));
                }
                ready(inner, &key, rendered);
            }
            Err(error) => {
                if finished.timed_out {
                    inner.timed_out_keys.insert(key.clone());
                    inner.timeouts += 1;
                    if inner.timeouts >= MAX_TIMEOUTS {
                        // The queue goes and its entries are forgotten: the next layout gets
                        // "not tried" for them.
                        let dropped: Vec<String> = inner.queue.drain(..).map(|q| q.key).collect();
                        for k in dropped {
                            inner.entries.remove(&k);
                        }
                    }
                }
                insert(
                    inner,
                    &key,
                    Entry {
                        status: DiagramStatus::Failed(error),
                        rendered: None,
                        transmitted: false,
                    },
                );
            }
        }
        self.pump(inner);
        true
    }

    /// A problem to report once (a cache that could not be written).
    pub fn take_problem(&self) -> Option<String> {
        self.inner.borrow_mut().problem.take()
    }

    /// Escape sequences to write before the next frame: transmissions of the images `near` the
    /// screen, and deletions of those the last layout no longer shows or that are no longer
    /// `kept` (scrolled far away). Terminals hold a bounded amount of image memory and evict the
    /// oldest image past it, so a long document's images are never all sent at once.
    pub fn pending_sequences(&self, near: &HashSet<u32>, kept: &HashSet<u32>) -> String {
        let mut inner = self.inner.borrow_mut();
        let inner = &mut *inner;
        let mut out = String::new();
        for e in inner.entries.values_mut() {
            let (DiagramStatus::Ready { image_id, .. }, Some(r)) = (&e.status, &e.rendered) else {
                continue;
            };
            if e.transmitted || !inner.in_use.contains(image_id) || !near.contains(image_id) {
                continue;
            }
            out.push_str(&transmit_sequence(*image_id, &r.png, r.cols, r.rows));
            e.transmitted = true;
            inner.sent_ids.insert(*image_id);
        }
        let gone: Vec<u32> = inner
            .sent_ids
            .iter()
            .filter(|id| !inner.in_use.contains(id) || !kept.contains(id))
            .copied()
            .collect();
        for id in gone {
            out.push_str(&delete_sequence(id));
            inner.sent_ids.remove(&id);
            for e in inner.entries.values_mut() {
                if matches!(e.status, DiagramStatus::Ready { image_id, .. } if image_id == id) {
                    e.transmitted = false;
                }
            }
        }
        evict(inner);
        out
    }

    /// Deletions of every image this process sent, and only those: scribe is leaving the
    /// terminal (quit, or a child taking it over), and another scribe may share the terminal's
    /// images. They are all sent again on return.
    pub fn delete_sent(&self) -> String {
        let mut inner = self.inner.borrow_mut();
        let out: String = inner
            .sent_ids
            .iter()
            .map(|id| delete_sequence(*id))
            .collect();
        inner.sent_ids.clear();
        for e in inner.entries.values_mut() {
            e.transmitted = false;
        }
        out
    }
}

fn insert(inner: &mut Inner, key: &str, entry: Entry) {
    if inner.entries.insert(key.to_string(), entry).is_none() {
        inner.order.push_back(key.to_string());
    }
}

/// Image ids stay below this: the cell's 24-bit colour carries them.
const IMAGE_ID_LIMIT: u32 = 1 << 24;

/// This process's first image id, spread over the 24-bit range by its pid: two scribes in panes of
/// a multiplexer that shares the outer terminal's images would otherwise both number from
/// 1 and replace each other's images. Leaves room for 2^20 images before the ids wrap.
fn first_image_id(pid: u32) -> u32 {
    let digest = Sha256::digest(pid.to_be_bytes());
    let spread = u32::from_be_bytes([0, digest[0], digest[1], digest[2]]);
    spread % (IMAGE_ID_LIMIT - (1 << 20)) + 1
}

fn ready(inner: &mut Inner, key: &str, rendered: Rendered) {
    let image_id = inner.next_image;
    inner.next_image += 1;
    if inner.next_image >= IMAGE_ID_LIMIT {
        inner.next_image = 1;
    }
    let status = DiagramStatus::Ready {
        image_id,
        cols: rendered.cols,
        rows: rendered.rows,
    };
    insert(
        inner,
        key,
        Entry {
            status,
            rendered: Some(rendered),
            transmitted: false,
        },
    );
}

/// Drop entries the last layout did not ask for, oldest first, once there are many. Only those:
/// evicting a failed entry still shown would make the next layout render it again, without end.
fn evict(inner: &mut Inner) {
    if inner.entries.len() <= MAX_ENTRIES {
        return;
    }
    let mut kept = VecDeque::new();
    while let Some(key) = inner.order.pop_front() {
        let pending = matches!(
            inner.entries.get(&key).map(|e| &e.status),
            Some(DiagramStatus::Pending)
        );
        if inner.entries.len() > MAX_ENTRIES && !pending && !inner.requested.contains(&key) {
            inner.entries.remove(&key);
            continue;
        }
        if inner.entries.contains_key(&key) {
            kept.push_back(key);
        }
    }
    inner.order = kept;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_images_near_the_screen_are_sent_and_ones_not_kept_are_deleted() {
        let cache = DiagramCache::new(std::env::temp_dir().join("scribe-service-test"), false);
        let service =
            DiagramService::new(10, 20, "#000000".into(), "#ffffff".into(), cache, |_| true);
        let (near_id, far_id) = {
            let mut inner = service.inner.borrow_mut();
            let mut ids = Vec::new();
            for key in ["near", "far"] {
                let rendered = Rendered {
                    png: vec![0x89, b'P', b'N', b'G'],
                    cols: 4,
                    rows: 2,
                    width: 40,
                    height: 40,
                };
                ready(&mut inner, key, rendered);
                let DiagramStatus::Ready { image_id, .. } = inner.entries[key].status else {
                    panic!("{key} is not ready");
                };
                inner.in_use.insert(image_id);
                ids.push(image_id);
            }
            (ids[0], ids[1])
        };
        let near = HashSet::from([near_id]);
        let sent = service.pending_sequences(&near, &near);
        assert!(sent.contains(&format!(",i={near_id},")));
        assert!(!sent.contains(&format!(",i={far_id},")));
        assert_eq!(service.pending_sequences(&near, &near), "");
        let deleted = service.pending_sequences(&HashSet::new(), &HashSet::new());
        assert_eq!(deleted, delete_sequence(near_id));

        let both = HashSet::from([near_id, far_id]);
        service.pending_sequences(&both, &both);
        let leaving = service.delete_sent();
        assert!(leaving.contains(&delete_sequence(near_id)));
        assert!(leaving.contains(&delete_sequence(far_id)));
        assert!(!leaving.contains("d=A"));
        let back = service.pending_sequences(&both, &both);
        assert!(
            back.contains(&format!(",i={near_id},")) && back.contains(&format!(",i={far_id},"))
        );
    }

    #[test]
    fn processes_start_their_image_ids_apart_and_within_24_bits() {
        let starts: HashSet<u32> = (1..200).map(first_image_id).collect();
        assert!(starts.len() > 190);
        assert!(
            starts
                .iter()
                .all(|id| (1..IMAGE_ID_LIMIT - (1 << 20)).contains(id))
        );
    }
}
