// The preview thread: loads what the find box's selection shows off the main thread (a file, a
// folder's top rows, or the changes a pick in the commit box would compare), so moving through the
// list never waits on a read, a parse or git. Requests queued while one loads are skipped but for
// the newest: holding a key down loads the entry it stops on, not each it passes. A newer request
// stops git in the one loading (a repository's FIFO can hold it for ever); a file or folder being
// read is not stopped, and the newer request waits for it.
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SendError, Sender, TryRecvError};
use std::thread;

use crate::highlight::Highlighter;

use super::commits::Span;
use super::load::{Loaded, notice, preview_file};
use super::status::{ChangeList, Pathspec, changed_files};
use super::tree::{DiskFs, FileTree, TreeRow};

/// What a preview shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// The file, laid out as it would open.
    File(PathBuf),
    /// The folder's top level, as the explorer lists it (`l`, and a project in `p`).
    Folder(PathBuf),
    /// What the commit box's pick would compare under the browsed folder `root`.
    Changes { root: PathBuf, span: Span },
}

/// What the thread sends back: a document to lay out, a folder's rows to draw as the explorer
/// does, or the files a span changes.
#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Doc(Loaded),
    Tree(Vec<TreeRow>),
    Changes(ChangeList),
}

/// A target to load, numbered: the viewer keeps only the result of its newest request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub generation: u64,
    pub target: Target,
}

/// The preview thread's end held by the run loop: each request goes with its own stop flag, set
/// when a newer request is sent, when `stop` is called or when this is dropped.
pub struct Previews {
    requests: Sender<(Request, Arc<AtomicBool>)>,
    /// The latest request's flag.
    latest: Arc<AtomicBool>,
}

impl Previews {
    /// Hand the thread `request`, stopping git in the one before it; an error once the thread is
    /// gone.
    pub fn send(&mut self, request: Request) -> Result<(), SendError<Request>> {
        self.stop();
        self.latest = Arc::new(AtomicBool::new(false));
        self.requests
            .send((request, self.latest.clone()))
            .map_err(|SendError((request, _))| SendError(request))
    }

    /// Nothing is wanted any more (the box closed, or shows no preview): git in the latest
    /// request's load is stopped.
    pub fn stop(&self) {
        self.latest.store(true, Ordering::SeqCst);
    }
}

impl Drop for Previews {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Start the thread; send it requests. `deliver` receives each load and returns false once
/// nobody listens, which ends the thread, as does dropping the handle.
pub fn spawn(
    highlighter: Arc<Highlighter>,
    deliver: impl Fn(Request, Content) -> bool + Send + 'static,
) -> Previews {
    let (requests, rx) = mpsc::channel::<(Request, Arc<AtomicBool>)>();
    thread::spawn(move || {
        while let Some((request, stop)) = next(&rx) {
            let content = match &request.target {
                Target::File(path) => {
                    Content::Doc(preview_file(path, |ext| highlighter.knows_extension(ext)))
                }
                Target::Folder(path) => preview_folder(path),
                Target::Changes { root, span } => preview_changes(root, span, &stop),
            };
            if !deliver(request, content) {
                return;
            }
        }
    });
    Previews {
        requests,
        latest: Arc::new(AtomicBool::new(false)),
    }
}

/// A folder's top level as the explorer lists it (folders first, a chain of single folders one
/// row), nothing opened and no git run, so it costs one folder read and a peek into each folder.
/// An empty folder is a notice.
pub fn preview_folder(root: &Path) -> Content {
    let mut tree = FileTree::new(root.to_path_buf(), Box::new(DiskFs));
    let rows = tree.rows().to_vec();
    if rows.is_empty() {
        return Content::Doc(notice("empty folder"));
    }
    Content::Tree(rows)
}

/// The files `span` changes under `root`, as a pick would list them; a notice when there are none
/// or git fails, or when `cancel` is set (git is then killed).
pub fn preview_changes(root: &Path, span: &Span, cancel: &AtomicBool) -> Content {
    match changed_files(root, span, &Pathspec::All, cancel) {
        Ok(Some(list)) if list.files.is_empty() => Content::Doc(notice("no changes")),
        Ok(Some(list)) => Content::Changes(list),
        Ok(None) => Content::Doc(notice("not in a git work tree")),
        Err(e) => Content::Doc(notice(&e.to_string())),
    }
}

/// The newest request, waiting for one when none is queued; None once the sender is gone and
/// every request is taken.
fn next<T>(rx: &Receiver<T>) -> Option<T> {
    let mut latest = rx.recv().ok()?;
    loop {
        match rx.try_recv() {
            Ok(request) => latest = request,
            Err(TryRecvError::Empty | TryRecvError::Disconnected) => return Some(latest),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(generation: u64) -> Request {
        Request {
            generation,
            target: Target::File(PathBuf::from(format!("{generation}.md"))),
        }
    }

    #[test]
    fn requests_queued_meanwhile_are_skipped_but_for_the_newest() {
        let (tx, rx) = mpsc::channel();
        for generation in 1..=3 {
            tx.send(request(generation)).unwrap();
        }
        assert_eq!(next(&rx), Some(request(3)));
        tx.send(request(4)).unwrap();
        drop(tx);
        assert_eq!(
            next(&rx),
            Some(request(4)),
            "the last one sent is still loaded"
        );
        assert_eq!(next(&rx), None);
    }

    #[test]
    fn the_thread_loads_the_file_and_sends_it_back() {
        let dir = std::env::temp_dir().join(format!("scribe-preview-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.rs");
        std::fs::write(&path, "fn main() {}\n").unwrap();
        let (back, got) = mpsc::channel();
        let mut previews = spawn(Arc::new(Highlighter::new()), move |request, loaded| {
            back.send((request, loaded)).is_ok()
        });
        let sent = Request {
            generation: 7,
            target: Target::File(path.clone()),
        };
        previews.send(sent.clone()).unwrap();
        let (request, content) = got.recv().unwrap();
        assert_eq!(request, sent);
        let Content::Doc(loaded) = content else {
            panic!("a file is a document");
        };
        assert!(loaded.text);
        assert_eq!(loaded.source, "fn main() {}\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_folder_is_its_top_level_as_the_explorer_lists_it() {
        use crate::explorer::tree::RowKind;
        let (root, _) = crate::explorer::test_repo::temp_repo("folder-preview");
        assert_eq!(preview_folder(&root), Content::Doc(notice("empty folder")));
        std::fs::create_dir_all(root.join("docs/guide")).unwrap();
        std::fs::write(root.join("docs/guide/a.md"), "").unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/lib.rs"), "").unwrap();
        std::fs::write(root.join("README.md"), "").unwrap();
        std::fs::write(root.join(".gitignore"), "").unwrap();
        let Content::Tree(rows) = preview_folder(&root) else {
            panic!("a folder's rows");
        };
        let shown: Vec<(&str, RowKind, bool)> = rows
            .iter()
            .map(|r| (r.name.as_str(), r.kind, r.open))
            .collect();
        assert_eq!(
            shown,
            vec![
                ("docs/guide", RowKind::Dir, false),
                ("src", RowKind::Dir, false),
                (".gitignore", RowKind::File, false),
                ("README.md", RowKind::File, false),
            ],
            "folders first, a chain joined, nothing opened"
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn changes_are_those_the_pick_would_compare() {
        use crate::explorer::commits::{CommitRow, recent_commits, span_of};
        use crate::explorer::status::ChangeKind;
        let (root, git) = crate::explorer::test_repo::temp_repo("changes-preview");
        std::fs::write(root.join("a.md"), "a\n").unwrap();
        git(&["init", "-q"]);
        git(&["add", "."]);
        git(&["commit", "-qm", "one"]);
        std::fs::write(root.join("a.md"), "a\nb\n").unwrap();
        std::fs::write(root.join("new.md"), "n\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "two"]);
        let commits = recent_commits(&root, &AtomicBool::new(false))
            .unwrap()
            .unwrap();
        let newest = CommitRow::Commit(commits[0].clone());
        let Content::Changes(list) =
            preview_changes(&root, &span_of(&newest, &newest), &AtomicBool::new(false))
        else {
            panic!("the newest commit's changes");
        };
        let files: Vec<(&str, ChangeKind)> = list
            .files
            .iter()
            .map(|f| (f.path.as_str(), f.kind))
            .collect();
        assert_eq!(
            files,
            vec![("a.md", ChangeKind::M), ("new.md", ChangeKind::A)]
        );
        let clean = span_of(&CommitRow::WorkTree, &CommitRow::WorkTree);
        assert_eq!(
            preview_changes(&root, &clean, &AtomicBool::new(false)),
            Content::Doc(notice("no changes")),
            "nothing uncommitted"
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_newer_request_stops_a_git_stuck_on_a_fifo() {
        use crate::explorer::test_repo::{make_fifo, release_fifo, temp_repo};
        use std::time::Duration;
        let (root, git) = temp_repo("changes-preview-fifo");
        std::fs::write(root.join("a.md"), "a\n").unwrap();
        git(&["init", "-q"]);
        git(&["add", "."]);
        git(&["commit", "-qm", "one"]);
        // `git diff` opens `.gitattributes`, and blocks for ever on a FIFO.
        let fifo = root.join(".gitattributes");
        make_fifo(&fifo);
        let (back, got) = mpsc::channel();
        let mut previews = spawn(Arc::new(Highlighter::new()), move |request, content| {
            back.send((request, content)).is_ok()
        });
        let changes = Target::Changes {
            root: root.clone(),
            span: Span::default(),
        };
        previews.send(request_for(1, changes)).unwrap();
        // Long enough for git to be waiting on the FIFO.
        std::thread::sleep(Duration::from_millis(500));
        let file = Target::File(root.join("a.md"));
        previews.send(request_for(2, file)).unwrap();
        let first = got.recv_timeout(Duration::from_secs(5));
        let second = got.recv_timeout(Duration::from_secs(5));
        let held = release_fifo(&fifo);
        let generations = [&first, &second].map(|got| got.as_ref().map(|(r, _)| r.generation).ok());
        assert_eq!(
            generations,
            [Some(1), Some(2)],
            "the stuck load stopped, then the newer one"
        );
        assert!(!held, "git was killed and reaped");
        std::fs::remove_dir_all(&root).unwrap();
    }

    fn request_for(generation: u64, target: Target) -> Request {
        Request { generation, target }
    }
}
