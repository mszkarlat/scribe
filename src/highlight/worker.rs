// The highlight thread: highlights blocks off the UI thread, so keys never wait on a grammar.
// It is given the set of blocks the latest layout needs (a newer set replaces an older one) and
// sends lines back in chunks, the first one early, so the top of a big file colours in first.
use std::collections::VecDeque;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use crate::style::text::Segment;
use crate::term::screen::catch_quietly;

use super::Highlighter;

/// A block, identified by its language and code.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct BlockKey(u64);

impl BlockKey {
    pub fn of(code: &str, lang: &str) -> BlockKey {
        let mut h = DefaultHasher::new();
        lang.hash(&mut h);
        code.hash(&mut h);
        BlockKey(h.finish())
    }
}

#[derive(Clone, Debug)]
pub struct Job {
    pub key: BlockKey,
    pub lang: String,
    pub code: Arc<str>,
}

#[derive(Debug)]
pub enum Progress {
    /// Lines `from..from + lines.len()` of a block; `done` on its last chunk.
    Lines {
        key: BlockKey,
        from: usize,
        lines: Vec<Vec<Segment>>,
        done: bool,
    },
    /// The grammar failed on a line: the block stays plain from there.
    Failed { key: BlockKey, error: String },
}

/// The first chunk goes out after this many lines, so the first screen colours in at once.
const FIRST_CHUNK_LINES: usize = 64;
/// Later chunks go out after this much work.
const CHUNK_TIME: Duration = Duration::from_millis(100);

/// Start the thread; send it sets of jobs. `deliver` receives progress and returns false once
/// nobody listens, which ends the thread.
pub fn spawn(
    highlighter: Arc<Highlighter>,
    deliver: impl Fn(Progress) -> bool + Send + 'static,
) -> Sender<Vec<Job>> {
    let (tx, rx) = mpsc::channel::<Vec<Job>>();
    thread::spawn(move || run(&highlighter, &rx, &deliver));
    tx
}

/// The newest set waiting, if any. Err when the sender is gone.
fn newest(rx: &Receiver<Vec<Job>>) -> Result<Option<Vec<Job>>, ()> {
    let mut latest = None;
    loop {
        match rx.try_recv() {
            Ok(set) => latest = Some(set),
            Err(TryRecvError::Empty) => return Ok(latest),
            Err(TryRecvError::Disconnected) => return Err(()),
        }
    }
}

enum JobEnd {
    /// The block is done; a newer set that still held it waits to be taken up.
    Finished(Option<Vec<Job>>),
    /// A newer set arrived that no longer holds the block: it was dropped half done.
    Abandoned(Vec<Job>),
    Stop,
}

fn run(highlighter: &Highlighter, rx: &Receiver<Vec<Job>>, deliver: &impl Fn(Progress) -> bool) {
    let mut queue: VecDeque<Job> = VecDeque::new();
    loop {
        if queue.is_empty() {
            match rx.recv() {
                Ok(set) => queue = set.into(),
                Err(_) => return,
            }
        }
        match newest(rx) {
            Ok(Some(set)) => queue = set.into(),
            Ok(None) => {}
            Err(()) => return,
        }
        let Some(job) = queue.pop_front() else {
            continue;
        };
        // A grammar that panics on this block fails the block, not the highlight thread.
        let end = catch_quietly(std::panic::AssertUnwindSafe(|| {
            highlight_job(highlighter, &job, rx, deliver)
        }));
        match end {
            Ok(JobEnd::Finished(None)) => {}
            Ok(JobEnd::Finished(Some(set)) | JobEnd::Abandoned(set)) => queue = set.into(),
            Ok(JobEnd::Stop) => return,
            Err(_) => {
                let failed = Progress::Failed {
                    key: job.key,
                    error: "the highlighter crashed on this block".into(),
                };
                if !deliver(failed) {
                    return;
                }
            }
        }
    }
}

fn highlight_job(
    highlighter: &Highlighter,
    job: &Job,
    rx: &Receiver<Vec<Job>>,
    deliver: &impl Fn(Progress) -> bool,
) -> JobEnd {
    let Some(syntax) = highlighter.resolve(&job.lang) else {
        // An unknown language: nothing to do; it stays plain.
        let sent = deliver(Progress::Lines {
            key: job.key,
            from: 0,
            lines: Vec::new(),
            done: true,
        });
        return if sent {
            JobEnd::Finished(None)
        } else {
            JobEnd::Stop
        };
    };
    let mut block = highlighter.block(syntax);
    let mut pending: Option<Vec<Job>> = None;
    let mut chunk: Vec<Vec<Segment>> = Vec::new();
    let mut from = 0;
    let mut sent_first = false;
    let mut since = Instant::now();
    for line in job.code.split('\n') {
        match block.line(line) {
            Ok(segs) => chunk.push(segs),
            Err(e) => {
                let sent = deliver(Progress::Lines {
                    key: job.key,
                    from,
                    lines: chunk,
                    done: false,
                }) && deliver(Progress::Failed {
                    key: job.key,
                    error: e.to_string(),
                });
                return if sent {
                    JobEnd::Finished(pending)
                } else {
                    JobEnd::Stop
                };
            }
        }
        let due = if sent_first {
            since.elapsed() >= CHUNK_TIME
        } else {
            chunk.len() >= FIRST_CHUNK_LINES
        };
        if !due {
            continue;
        }
        let count = chunk.len();
        if !deliver(Progress::Lines {
            key: job.key,
            from,
            lines: std::mem::take(&mut chunk),
            done: false,
        }) {
            return JobEnd::Stop;
        }
        from += count;
        sent_first = true;
        since = Instant::now();
        // Between chunks: a newer set that no longer holds this block ends it.
        match newest(rx) {
            Ok(Some(mut set)) => match set.iter().position(|j| j.key == job.key) {
                Some(pos) => {
                    set.remove(pos);
                    pending = Some(set);
                }
                None => return JobEnd::Abandoned(set),
            },
            Ok(None) => {}
            Err(()) => return JobEnd::Stop,
        }
    }
    if deliver(Progress::Lines {
        key: job.key,
        from,
        lines: chunk,
        done: true,
    }) {
        JobEnd::Finished(pending)
    } else {
        JobEnd::Stop
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn a_block_comes_back_in_chunks_that_add_up() {
        let received: Arc<Mutex<Vec<Progress>>> = Arc::new(Mutex::new(Vec::new()));
        let sink = received.clone();
        let (done_tx, done_rx) = mpsc::channel();
        let jobs = spawn(Arc::new(Highlighter::new()), move |p| {
            let finished = matches!(p, Progress::Lines { done: true, .. });
            sink.lock().unwrap().push(p);
            if finished {
                done_tx.send(()).unwrap();
            }
            true
        });
        let code: String = (0..500).map(|i| format!("let x{i} = {i};\n")).collect();
        let key = BlockKey::of(&code, "rs");
        jobs.send(vec![Job {
            key,
            lang: "rs".into(),
            code: code.into(),
        }])
        .unwrap();
        done_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let progress = received.lock().unwrap();
        let mut next = 0;
        for p in progress.iter() {
            let Progress::Lines { from, lines, .. } = p else {
                panic!("unexpected {p:?}")
            };
            assert_eq!(*from, next);
            next += lines.len();
        }
        // 500 lines plus the empty one after the final newline.
        assert_eq!(next, 501);
        assert!(progress.len() >= 2, "the first chunk goes out early");
    }
}
