// Watch one file and report its new contents, debounced, tolerant of editors that save by
// writing a temporary file and renaming it over the original.
//
// The file's folder is watched (not the file), so a save by rename keeps being seen. The first
// event after a quiet spell is read at once, so a save shows without waiting; events that follow
// are debounced (read 50 ms after the last one; 200 ms after a removal, which a rename-save starts with),
// an identical write is ignored, and a file read back empty is read once more 150 ms later: a
// truncate-then-write editor leaves it empty for a moment.
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};

const DEBOUNCE: Duration = Duration::from_millis(50);
const AFTER_REMOVE: Duration = Duration::from_millis(200);
const EMPTY_RETRY: Duration = Duration::from_millis(150);

#[derive(Debug, PartialEq, Eq)]
pub enum WatchEvent {
    /// The file's new contents.
    Changed(String),
    /// A problem worded for the status bar.
    Problem(String),
}

enum Control {
    /// Something happened to the file; `removed` when it went away (a rename-save starts so).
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

/// Watch `path`; `deliver` gets each change and problem (and returns false once nobody listens).
/// The file is read once when watching begins, so a write before then is not missed.
pub fn watch_file(
    path: &Path,
    shown: &str,
    deliver: impl Fn(WatchEvent) -> bool + Send + 'static,
) -> notify::Result<Watcher> {
    let path = std::path::absolute(path)?;
    let folder = path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("/"));
    let name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    let (control, events) = mpsc::channel::<Control>();
    let to_thread = control.clone();
    let folder_seen = folder.clone();
    let mut inner = notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
        let message = match result {
            Ok(event) => {
                // The file, or (kqueue) the folder itself when an entry in it changed.
                let ours = event
                    .paths
                    .iter()
                    .any(|p| p.file_name() == Some(name.as_os_str()) || *p == folder_seen);
                if !ours {
                    return;
                }
                Control::Touched {
                    removed: matches!(event.kind, EventKind::Remove(_)),
                }
            }
            Err(e) => Control::Failed(format!("watching failed ({e}); r reloads by hand")),
        };
        let _ = to_thread.send(message);
    })?;
    inner.watch(&folder, RecursiveMode::NonRecursive)?;
    // The file too: kqueue (macOS) reports a write only on the file itself, at once, where a
    // folder watch on FSEvents takes about 70 ms.
    inner.watch(&path, RecursiveMode::NonRecursive)?;
    let shown = shown.to_string();
    thread::spawn(move || {
        let mut inner: RecommendedWatcher = inner;
        let mut last = Some(shown);
        let mut retried = false;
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
                    // A save by rename put a new file in place: watch that one. Gone for now
                    // (mid-save): the folder watch reports when it is back.
                    let _ = inner.unwatch(&path);
                    if let Err(e) = inner.watch(&path, RecursiveMode::NonRecursive)
                        && !matches!(e.kind, notify::ErrorKind::PathNotFound)
                        && !matches!(&e.kind, notify::ErrorKind::Io(io) if io.kind() == io::ErrorKind::NotFound)
                        && !deliver(WatchEvent::Problem(format!(
                            "watching failed ({e}); r reloads by hand"
                        )))
                    {
                        return;
                    }
                    let now = Instant::now();
                    // The first event after a quiet spell is read at once, and the other events
                    // of the same save (a write, then a close) do not delay it; events after that
                    // read push one more read to the end of the burst.
                    let quiet = last_touch.is_none_or(|t| now.duration_since(t) >= DEBOUNCE);
                    last_touch = Some(now);
                    due = match due {
                        _ if removed => Some(now + AFTER_REMOVE),
                        Some(at) if at <= now => Some(at),
                        None if quiet => Some(now),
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
            let source = match std::fs::read(&path) {
                Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
                Err(e) => {
                    if !deliver(WatchEvent::Problem(read_problem(&e))) {
                        return;
                    }
                    continue;
                }
            };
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
}
