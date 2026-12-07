// The preview thread: loads the file (or, in the project box, the project's root folder) selected
// in the find box off the main thread, so moving through the list never waits on a read, a parse
// or git. Requests queued while one loads are skipped but for the newest: holding a key down
// loads the file it stops on, not each it passes.
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread;

use crate::highlight::Highlighter;

use super::load::{Loaded, preview_file};
use super::projects::preview_project;
use super::tree::TreeRow;

/// What a preview shows of its path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shows {
    /// The file, laid out as it would open.
    File,
    /// The project's root folder, as the explorer lists it.
    Project,
}

/// What the thread sends back: a document to lay out, or a folder's rows to draw as the explorer
/// does.
#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Doc(Loaded),
    Tree(Vec<TreeRow>),
}

/// A path to load, numbered: the viewer keeps only the result of its newest request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub generation: u64,
    pub path: PathBuf,
    pub shows: Shows,
}

/// Start the thread; send it requests. `deliver` receives each load and returns false once
/// nobody listens, which ends the thread, as does dropping the sender.
pub fn spawn(
    highlighter: Arc<Highlighter>,
    deliver: impl Fn(Request, Content) -> bool + Send + 'static,
) -> Sender<Request> {
    let (tx, rx) = mpsc::channel::<Request>();
    thread::spawn(move || {
        while let Some(request) = next(&rx) {
            let content = match request.shows {
                Shows::File => Content::Doc(preview_file(&request.path, |ext| {
                    highlighter.knows_extension(ext)
                })),
                Shows::Project => preview_project(&request.path),
            };
            if !deliver(request, content) {
                return;
            }
        }
    });
    tx
}

/// The newest request, waiting for one when none is queued; None once the sender is gone and
/// every request is taken.
fn next(rx: &Receiver<Request>) -> Option<Request> {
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
            path: PathBuf::from(format!("{generation}.md")),
            shows: Shows::File,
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
        let requests = spawn(Arc::new(Highlighter::new()), move |request, loaded| {
            back.send((request, loaded)).is_ok()
        });
        let sent = Request {
            generation: 7,
            path: path.clone(),
            shows: Shows::File,
        };
        requests.send(sent.clone()).unwrap();
        let (request, content) = got.recv().unwrap();
        assert_eq!(request, sent);
        let Content::Doc(loaded) = content else {
            panic!("a file is a document");
        };
        assert!(loaded.text);
        assert_eq!(loaded.source, "fn main() {}\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
