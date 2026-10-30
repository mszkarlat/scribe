// Watch one file and report its new contents, debounced, tolerant of editors that save by
// writing a temporary file and renaming it over the original.
//
// Only the file is watched, never its folder: notify's kqueue backend re-watches a folder
// recursively (an open descriptor per file under it) when a subfolder is added or removed, which
// ran a browsed repository out of descriptors. A save by rename takes the watch with the old file;
// the new one is watched again before it is read. While the file is missing it is looked for
// every 500 ms, so one put back later (a checkout) is seen. The first
// event after a quiet spell is read 25 ms later (each event meanwhile starting that wait again),
// so a save shows at once but a file written in a few quick chunks is not read half way; events
// after that read are debounced (read 50 ms after the last one; 200 ms after a removal, which a
// rename-save starts with),
// an identical write is ignored, and a file read back empty is read once more 150 ms later: a
// truncate-then-write editor leaves it empty for a moment.
use std::io;
use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use crate::document::read::{Regular, read_regular};

use notify::event::{AccessKind, AccessMode, ModifyKind};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};

const SETTLE: Duration = Duration::from_millis(25);
const DEBOUNCE: Duration = Duration::from_millis(50);
const AFTER_REMOVE: Duration = Duration::from_millis(200);
const EMPTY_RETRY: Duration = Duration::from_millis(150);
/// How often a file that is gone (or cannot be read) is looked for while nothing watches it.
const MISSING_POLL: Duration = Duration::from_millis(500);

#[derive(Debug, PartialEq, Eq)]
pub enum WatchEvent {
    /// The file's new contents.
    Changed(String),
    /// A problem worded for the status bar.
    Problem(String),
}

enum Control {
    /// Something happened to the file; `removed` when it was deleted or renamed away (a
    /// rename-save starts so), which ends its watch.
    Touched {
        removed: bool,
    },
    /// What is on screen now: an identical read is not reported.
    Prime(String),
    Failed(String),
    /// The `Watcher` was dropped: the thread ends.
    Stop,
}

pub struct Watcher {
    control: Sender<Control>,
}

impl Drop for Watcher {
    fn drop(&mut self) {
        // The thread may already have ended (nobody listened); then there is nothing to stop.
        let _ = self.control.send(Control::Stop);
    }
}

impl Watcher {
    /// Tell the watcher what is on screen, so the same content is not reported again.
    pub fn prime(&self, source: &str) {
        // The thread ends only with the watcher; a send can fail only after that.
        let _ = self.control.send(Control::Prime(source.to_string()));
    }
}

/// The status for a watched file that could not be read back.
fn read_problem(e: &io::Error) -> String {
    if e.kind() == io::ErrorKind::NotFound {
        return "file missing, keeping last render".to_string();
    }
    format!("cannot read the file ({e}), keeping last render")
}

/// Whether an event may have changed the file: Some(removed) when it may, `removed` when it was
/// deleted or renamed away. Opening or reading is not a change: inotify (Linux) reports the
/// watcher's own reads as opens, and counting them would read the file again forever.
fn touch(kind: &EventKind) -> Option<bool> {
    match kind {
        EventKind::Access(AccessKind::Close(AccessMode::Write)) => Some(false),
        EventKind::Access(_) => None,
        EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_)) => Some(true),
        _ => Some(false),
    }
}

/// Watch `path`; `deliver` gets each change and problem (and returns false once nobody listens).
/// The file is read once when watching begins, so a write before then is not missed.
pub fn watch_file(
    path: &Path,
    shown: &str,
    deliver: impl Fn(WatchEvent) -> bool + Send + 'static,
) -> notify::Result<Watcher> {
    let path = std::path::absolute(path)?;
    let (control, events) = mpsc::channel::<Control>();
    let to_thread = control.clone();
    let mut inner = notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
        // Only the file is watched, so every event is about it.
        let message = match result {
            Ok(event) => {
                let Some(removed) = touch(&event.kind) else {
                    return;
                };
                Control::Touched { removed }
            }
            Err(e) => Control::Failed(format!("watching failed ({e}); r reloads by hand")),
        };
        let _ = to_thread.send(message);
    })?;
    // kqueue (macOS) reports a write on the file at once, where FSEvents takes about 70 ms.
    inner.watch(&path, RecursiveMode::NonRecursive)?;
    let shown = shown.to_string();
    thread::spawn(move || {
        let mut inner: RecommendedWatcher = inner;
        let mut last = Some(shown);
        let mut retried = false;
        let mut missing_retried = false;
        // The watch went with a file deleted or renamed away; the file at `path` is watched again
        // before it is read.
        let mut watching = true;
        // A read problem is reported once until a read succeeds, not on every look while polling.
        let mut problem_reported = false;
        // The first read after a quiet spell is pending: events meanwhile restart its short wait.
        let mut settling = false;
        let mut last_touch: Option<Instant> = None;
        // Read once at the start.
        let mut due: Option<Instant> = Some(Instant::now() + DEBOUNCE);
        loop {
            let message = match due {
                Some(at) => match events.recv_timeout(at.saturating_duration_since(Instant::now()))
                {
                    Ok(m) => Some(m),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                },
                None => match events.recv() {
                    Ok(m) => Some(m),
                    Err(_) => return,
                },
            };
            match message {
                Some(Control::Stop) => return,
                Some(Control::Touched { removed }) => {
                    if removed && watching {
                        // The watch is on the file that went away. notify may have dropped it
                        // already, so failing to remove it is expected.
                        let _ = inner.unwatch(&path);
                        watching = false;
                    }
                    let now = Instant::now();
                    // The first event after a quiet spell is read after a short wait, which further
                    // events of the same save restart; events after that read push one more read
                    // to the end of the burst.
                    let quiet = last_touch.is_none_or(|t| now.duration_since(t) >= DEBOUNCE);
                    last_touch = Some(now);
                    due = match due {
                        _ if removed => {
                            settling = false;
                            Some(now + AFTER_REMOVE)
                        }
                        None if quiet => {
                            settling = true;
                            Some(now + SETTLE)
                        }
                        Some(_) if settling => Some(now + SETTLE),
                        _ => Some(now + DEBOUNCE),
                    };
                    continue;
                }
                Some(Control::Prime(source)) => {
                    last = Some(source);
                    continue;
                }
                Some(Control::Failed(message)) => {
                    if !deliver(WatchEvent::Problem(message)) {
                        return;
                    }
                    continue;
                }
                None => {}
            }
            // The quiet time is over: read.
            due = None;
            settling = false;
            if !watching {
                match inner.watch(&path, RecursiveMode::NonRecursive) {
                    Ok(()) => watching = true,
                    // Still gone (mid-save, or deleted): the read below says so and polls. kqueue
                    // reports a missing file as a generic error, so the file is looked at rather
                    // than the error's kind.
                    Err(_) if !path.exists() => {}
                    Err(e) => {
                        if !deliver(WatchEvent::Problem(format!(
                            "watching failed ({e}); r reloads by hand"
                        ))) {
                            return;
                        }
                    }
                }
            }
            // Never read blindly: the file may have been swapped for a FIFO or a device.
            let read = read_regular(&path, u64::MAX).and_then(|r| match r {
                Regular::Text { source, .. } => Ok(source),
                _ => Err(io::Error::other("not a regular file any more")),
            });
            let source = match read {
                Ok(source) => source,
                // Gone mid-save (renamed away before the new file is written): look once more
                // before saying it is missing.
                Err(e) if e.kind() == io::ErrorKind::NotFound && !missing_retried => {
                    missing_retried = true;
                    due = Some(Instant::now() + AFTER_REMOVE);
                    continue;
                }
                Err(e) => {
                    missing_retried = false;
                    // Nothing watches a file that is gone: look again until it is back.
                    if !watching {
                        due = Some(Instant::now() + MISSING_POLL);
                    }
                    if !problem_reported {
                        problem_reported = true;
                        if !deliver(WatchEvent::Problem(read_problem(&e))) {
                            return;
                        }
                    }
                    continue;
                }
            };
            missing_retried = false;
            problem_reported = false;
            if source.is_empty() && last.as_deref() != Some("") && !retried {
                retried = true;
                due = Some(Instant::now() + EMPTY_RETRY);
                continue;
            }
            retried = false;
            if last.as_deref() == Some(source.as_str()) {
                continue;
            }
            last = Some(source.clone());
            if !deliver(WatchEvent::Changed(source)) {
                return;
            }
        }
    });
    Ok(Watcher { control })
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{CreateKind, DataChange, RemoveKind, RenameMode};

    #[test]
    fn opens_and_reads_are_not_changes_but_writes_and_removals_are() {
        let open = EventKind::Access(AccessKind::Open(AccessMode::Any));
        let read = EventKind::Access(AccessKind::Close(AccessMode::Read));
        assert_eq!(touch(&open), None);
        assert_eq!(touch(&read), None);
        let written = EventKind::Access(AccessKind::Close(AccessMode::Write));
        let modified = EventKind::Modify(ModifyKind::Data(DataChange::Any));
        assert_eq!(touch(&written), Some(false));
        assert_eq!(touch(&modified), Some(false));
        assert_eq!(touch(&EventKind::Create(CreateKind::File)), Some(false));
        let renamed = EventKind::Modify(ModifyKind::Name(RenameMode::From));
        assert_eq!(touch(&EventKind::Remove(RemoveKind::File)), Some(true));
        assert_eq!(touch(&renamed), Some(true));
    }

    #[test]
    fn reports_a_change_and_ignores_an_identical_write() {
        let dir = std::env::temp_dir().join(format!("scribe-watch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("doc.md");
        std::fs::write(&file, "one\n").unwrap();
        let (tx, rx) = mpsc::channel();
        let _watcher = watch_file(&file, "one\n", move |e| tx.send(e).is_ok()).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        std::fs::write(&file, "one\n").unwrap();
        std::thread::sleep(Duration::from_millis(200));
        std::fs::write(&file, "two\n").unwrap();
        let got = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(got, WatchEvent::Changed("two\n".into()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_save_that_renames_the_file_away_first_reports_no_problem() {
        let dir = std::env::temp_dir().join(format!("scribe-watch-rename-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("doc.md");
        std::fs::write(&file, "one\n").unwrap();
        let (tx, rx) = mpsc::channel();
        let _watcher = watch_file(&file, "one\n", move |e| tx.send(e).is_ok()).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        // vim's way: the original renamed to a backup, then a new file written in its place.
        std::fs::rename(&file, dir.join("doc.md~")).unwrap();
        std::thread::sleep(Duration::from_millis(30));
        std::fs::write(&file, "two\n").unwrap();
        let got = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(got, WatchEvent::Changed("two\n".into()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn open_descriptors() -> usize {
        std::fs::read_dir("/dev/fd").unwrap().count()
    }

    #[test]
    fn a_folder_added_next_to_the_file_opens_no_descriptors() {
        let dir = std::env::temp_dir().join(format!("scribe-watch-fds-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("doc.md");
        std::fs::write(&file, "one\n").unwrap();
        for i in 0..500 {
            std::fs::write(dir.join(format!("f{i}")), "").unwrap();
        }
        let (tx, _rx) = mpsc::channel();
        let _watcher = watch_file(&file, "one\n", move |e| tx.send(e).is_ok()).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        let before = open_descriptors();
        std::fs::create_dir(dir.join("sub")).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        // A watch on the folder took one per file here (500); other tests share the process.
        assert!(open_descriptors() < before + 100);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_file_deleted_and_put_back_later_is_seen() {
        let dir = std::env::temp_dir().join(format!("scribe-watch-back-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("doc.md");
        std::fs::write(&file, "one\n").unwrap();
        let (tx, rx) = mpsc::channel();
        let _watcher = watch_file(&file, "one\n", move |e| tx.send(e).is_ok()).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        std::fs::remove_file(&file).unwrap();
        let missing = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(
            missing,
            WatchEvent::Problem(read_problem(&io::ErrorKind::NotFound.into()))
        );
        std::fs::write(&file, "two\n").unwrap();
        let got = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(got, WatchEvent::Changed("two\n".into()));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
