// Watch the explorer's folders by polling: twice a second the names in each folder the tree has
// read are read again and compared with the names it shows. When any differ, the caller is told
// once, and reads the tree again (as `r` does). Only names are compared, so editing a file's
// contents is not a change here (the file watcher handles the file shown).
//
// Polling rather than kqueue / inotify: notify's kqueue backend re-watches a folder recursively
// (an open descriptor per file under it) when a subfolder is added or removed, so a watch on a
// browsed folder could take thousands of descriptors. See ARCHITECTURE.md (Choices).
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

/// How often the folders are read.
const INTERVAL: Duration = Duration::from_millis(500);
/// A change is reported this long after it is seen: a save by rename (the file gone for a moment)
/// is over by then, so the explorer's cursor does not leave the file.
const SETTLE: Duration = Duration::from_millis(200);

/// A folder and the names in it, as the tree shows them.
pub type Folder = (PathBuf, Vec<String>);

/// Stops polling when dropped (the thread sees its channel close).
pub struct TreeWatcher {
    folders: Sender<Vec<Folder>>,
}

impl TreeWatcher {
    /// The folders the tree shows now and what each holds; these replace the ones before.
    pub fn follow(&self, folders: Vec<Folder>) {
        // The thread ends only once `deliver` reports nobody listens: the viewer has quit.
        let _ = self.folders.send(folders);
    }
}

/// Poll the folders given to `follow`; `deliver` is called once per change seen (and returns
/// false once nobody listens).
pub fn watch_tree(deliver: impl Fn() -> bool + Send + 'static) -> TreeWatcher {
    let (folders, updates) = mpsc::channel::<Vec<Folder>>();
    thread::spawn(move || poll(&updates, deliver));
    TreeWatcher { folders }
}

/// A folder's names, sorted; None when it cannot be read (gone, or no longer readable).
fn names_in(dir: &Path) -> Option<Vec<String>> {
    let read = || -> io::Result<Vec<String>> {
        let mut names = Vec::new();
        for entry in std::fs::read_dir(dir)? {
            // The same lossy form the tree shows, so an odd name is not a change on every poll.
            names.push(entry?.file_name().to_string_lossy().into_owned());
        }
        names.sort();
        Ok(names)
    };
    // A folder that cannot be read is reported as a change, not swallowed: the caller reads the
    // tree again, which shows the folder gone or its row says why it cannot be read.
    read().ok()
}

fn poll(updates: &Receiver<Vec<Folder>>, deliver: impl Fn() -> bool) {
    // Folder → its names as last shown (or seen), sorted.
    let mut shown: HashMap<PathBuf, Option<Vec<String>>> = HashMap::new();
    let mut next = Instant::now() + INTERVAL;
    loop {
        match updates.recv_timeout(next.saturating_duration_since(Instant::now())) {
            Ok(folders) => {
                shown = folders
                    .into_iter()
                    .map(|(dir, mut names)| {
                        names.sort();
                        (dir, Some(names))
                    })
                    .collect();
                continue;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        next = Instant::now() + INTERVAL;
        let mut changed = false;
        for (dir, names) in shown.iter_mut() {
            let now = names_in(dir);
            if now != *names {
                // Taken as shown, so one change is reported once, even if the tree read again
                // does not tell us its folders (nothing new to tell).
                *names = now;
                changed = true;
            }
        }
        if !changed {
            continue;
        }
        thread::sleep(SETTLE);
        if !deliver() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_a_deleted_file_but_not_an_edited_one() {
        let dir = std::env::temp_dir().join(format!("scribe-tree-watch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.md"), "one\n").unwrap();
        std::fs::write(dir.join("b.md"), "one\n").unwrap();
        let (tx, rx) = mpsc::channel();
        let watcher = watch_tree(move || tx.send(()).is_ok());
        watcher.follow(vec![(dir.clone(), vec!["b.md".into(), "a.md".into()])]);
        std::fs::write(dir.join("a.md"), "two\n").unwrap();
        assert!(rx.recv_timeout(INTERVAL * 2 + SETTLE).is_err());
        std::fs::remove_file(dir.join("b.md")).unwrap();
        assert!(rx.recv_timeout(Duration::from_secs(5)).is_ok());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
