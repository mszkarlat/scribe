// Watch one file and report its new contents, debounced, tolerant of editors that save by
// writing a temporary file and renaming it over the original.
//
// Only the file is watched (FSEvents on macOS, inotify on Linux); in browse mode the folder has its
// own watcher (`explorer::watch`). A save by rename can take the watch with the old file (inotify);
// the new one is watched again before it is read. While the file is missing it is looked for
// every 500 ms, so one put back later (a checkout) is seen.
//
// After a quiet spell, a save is read as soon as its writer closes the file (`Touch::Written`). On
// macOS the same event also comes when a save empties the file first, so there only text added to
// what is on screen is taken at once, and anything else is read again after the wait below.
// Any other first event is read 25 ms later (each event meanwhile starting that wait again), so a
// file written in a few quick chunks is not read half way; events after that read are debounced
// (read 50 ms after the last one). A removal is read 200 ms later, or 25 ms when a file is already
// at the path: a save that renames a finished file over the original leaves no gap to wait out.
// An identical write is ignored, and a file read back empty is read once more 150 ms later: a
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

/// Whether `Touch::Written` proves that the writer is done. inotify has an event for the close;
/// FSEvents reports new contents at the close, but also when opening the file empties it.
const CLOSE_IS_CERTAIN: bool = !cfg!(target_os = "macos");

#[derive(Debug, PartialEq, Eq)]
pub enum WatchEvent {
    /// The file's new contents.
    Changed(String),
    /// A problem worded for the status bar.
    Problem(String),
}

/// What an event says happened to the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Touch {
    /// Its writer closed it: the contents are whole (on macOS, unless it was only emptied so far;
    /// see `CLOSE_IS_CERTAIN`).
    Written,
    /// It may have changed, and may still be being written.
    Changed,
    /// It was deleted, renamed away or renamed over (a rename-save starts so), which ends its watch.
    Removed,
}

enum Control {
    Touched(Touch),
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

/// What an event means for the file; None when it cannot have changed it. Opening or reading is
/// not a change: inotify (Linux) reports the watcher's own reads as opens, and counting them would
/// read the file again forever. inotify says when a writer closes the file; FSEvents (macOS)
/// reports changed contents then, and when the file is emptied.
fn touch(kind: &EventKind) -> Option<Touch> {
    match kind {
        EventKind::Access(AccessKind::Close(AccessMode::Write)) => Some(Touch::Written),
        EventKind::Access(_) => None,
        EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_)) => Some(Touch::Removed),
        EventKind::Modify(ModifyKind::Data(_)) if !CLOSE_IS_CERTAIN => Some(Touch::Written),
        _ => Some(Touch::Changed),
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
                let Some(touch) = touch(&event.kind) else {
                    return;
                };
                Control::Touched(touch)
            }
            Err(e) => Control::Failed(format!("watching failed ({e}); r reloads by hand")),
        };
        let _ = to_thread.send(message);
    })?;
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
        // The pending read was set off by the writer closing the file, without the short wait.
        let mut at_close = false;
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
                Some(Control::Touched(touch)) => {
                    if touch == Touch::Removed && watching {
                        // The watch is on the file that went away. notify may have dropped it
                        // already, so failing to remove it is expected.
                        let _ = inner.unwatch(&path);
                        watching = false;
                    }
                    let now = Instant::now();
                    // The first event after a quiet spell is read after a short wait, which further
                    // events of the same save restart and the writer closing the file ends; events
                    // after that read push one more read to the end of the burst.
                    let quiet = last_touch.is_none_or(|t| now.duration_since(t) >= DEBOUNCE);
                    last_touch = Some(now);
                    due = match due {
                        // Renamed over: the new file is there already.
                        _ if touch == Touch::Removed && path.exists() => {
                            settling = true;
                            Some(now + SETTLE)
                        }
                        _ if touch == Touch::Removed => {
                            settling = false;
                            Some(now + AFTER_REMOVE)
                        }
                        // About to be read: the other events of the same save do not delay it.
                        Some(at) if at <= now => Some(at),
                        Some(_) if settling && touch == Touch::Written => {
                            at_close = true;
                            Some(now)
                        }
                        None if quiet && touch == Touch::Written => {
                            at_close = true;
                            Some(now)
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
            let early = std::mem::take(&mut at_close) && !CLOSE_IS_CERTAIN;
            if !watching {
                match inner.watch(&path, RecursiveMode::NonRecursive) {
                    Ok(()) => watching = true,
                    // Still gone (mid-save, or deleted): the read below says so and polls. The
                    // file is looked at rather than the error's kind, which backends report
                    // differently.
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
            // Perhaps emptied and still being written, unless it only adds to what is on screen.
            if early && !last.as_deref().is_some_and(|l| source.starts_with(l)) {
                settling = true;
                due = Some(Instant::now() + SETTLE);
                continue;
            }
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
        let closed = EventKind::Access(AccessKind::Close(AccessMode::Write));
        assert_eq!(touch(&closed), Some(Touch::Written));
        // FSEvents has no event for the close alone, inotify reports each write as well.
        let modified = EventKind::Modify(ModifyKind::Data(DataChange::Any));
        let expected = if cfg!(target_os = "macos") {
            Touch::Written
        } else {
            Touch::Changed
        };
        assert_eq!(touch(&modified), Some(expected));
        let created = EventKind::Create(CreateKind::File);
        assert_eq!(touch(&created), Some(Touch::Changed));
        let renamed = EventKind::Modify(ModifyKind::Name(RenameMode::From));
        let removed = EventKind::Remove(RemoveKind::File);
        assert_eq!(touch(&removed), Some(Touch::Removed));
        assert_eq!(touch(&renamed), Some(Touch::Removed));
    }

    /// Saves the watched file with `save` a few times: every report, and the quickest time from the
    /// end of a save to its report (the quickest, so a busy machine does not fail the test).
    fn watch_saves(name: &str, save: impl Fn(&Path, &str)) -> (Vec<WatchEvent>, Duration) {
        let dir = std::env::temp_dir().join(format!("scribe-watch-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("doc.md");
        std::fs::write(&file, "old\n").unwrap();
        let (tx, rx) = mpsc::channel();
        let deliver = move |e| tx.send((Instant::now(), e)).is_ok();
        let _watcher = watch_file(&file, "old\n", deliver).unwrap();
        let mut reports = Vec::new();
        let mut quickest = Duration::MAX;
        for i in 0..5 {
            std::thread::sleep(Duration::from_millis(300));
            save(&file, &format!("start {i}\nend {i}\n"));
            let saved = Instant::now();
            let (at, event) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
            quickest = quickest.min(at.saturating_duration_since(saved));
            reports.push(event);
        }
        std::fs::remove_dir_all(&dir).unwrap();
        println!("{name}: quickest report {quickest:?} after the save");
        (reports, quickest)
    }

    fn whole_saves() -> Vec<WatchEvent> {
        (0..5)
            .map(|i| WatchEvent::Changed(format!("start {i}\nend {i}\n")))
            .collect()
    }

    #[test]
    fn a_file_written_in_chunks_is_read_whole_once_its_writer_closes_it() {
        let (reports, quickest) = watch_saves("chunks", |file, text| {
            use std::io::Write as _;
            let (start, end) = text.split_at(text.find("end").unwrap());
            let mut out = std::fs::File::create(file).unwrap();
            out.write_all(start.as_bytes()).unwrap();
            std::thread::sleep(Duration::from_millis(1));
            out.write_all(end.as_bytes()).unwrap();
        });
        assert_eq!(reports, whole_saves());
        if CLOSE_IS_CERTAIN {
            assert!(quickest < SETTLE, "{quickest:?}");
        }
    }

    #[test]
    fn an_append_is_read_without_the_short_wait() {
        let (reports, quickest) = watch_saves("append", |file, text| {
            use std::io::Write as _;
            let mut out = std::fs::OpenOptions::new().append(true).open(file).unwrap();
            out.write_all(text.as_bytes()).unwrap();
        });
        let mut shown = "old\n".to_string();
        for (i, report) in reports.into_iter().enumerate() {
            shown += &format!("start {i}\nend {i}\n");
            assert_eq!(report, WatchEvent::Changed(shown.clone()));
        }
        assert!(quickest < SETTLE, "{quickest:?}");
    }

    #[test]
    fn a_finished_file_renamed_over_the_original_is_read_without_the_wait_for_a_missing_one() {
        let (reports, quickest) = watch_saves("over", |file, text| {
            let new = file.with_extension("tmp");
            std::fs::write(&new, text).unwrap();
            std::fs::rename(&new, file).unwrap();
        });
        assert_eq!(reports, whole_saves());
        assert!(quickest < AFTER_REMOVE / 2, "{quickest:?}");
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
