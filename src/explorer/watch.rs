// Watch the browsed folder with the operating system's own events (FSEvents on macOS, inotify on
// Linux, through notify): one stream for the whole folder and its repository's git folder, no
// descriptor per file, and no work at all while nothing changes. Each event is classified: a name
// added, removed or renamed makes the tree out of date (the caller reads the folders again), and a
// file that git does not ignore makes its own changes out of date (`c` and `d` list that file
// again; git's index, HEAD or refs moving, every file). Events are gathered for a moment and
// reported once.
//
// No polling, and not notify's kqueue backend: that one re-watches a folder recursively with an
// open descriptor per file under it. See ARCHITECTURE.md (Choices).
use std::collections::{BTreeSet, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use notify::event::ModifyKind;
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};

use super::files::{Ignored, ListError, ignored_at, run_git};
use super::status::Pathspec;

/// Events are gathered this long after the first, then reported once: a save by rename (the file
/// gone for a moment) is over by then, and a burst of writes costs one listing.
const SETTLE: Duration = Duration::from_millis(200);

/// Longest the repository's git folders are looked for: `git rev-parse` is instant, but a FIFO in
/// a hostile repository's config holds it for ever, and the watcher thread with it.
const GIT_DIRS_WITHIN: Duration = Duration::from_secs(5);

/// What changes on disk made out of date.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stale {
    /// A name was added, removed or renamed: read the folders again.
    pub tree: bool,
    /// The files whose changes may differ now; None: none.
    pub changes: Option<Pathspec>,
}

impl Stale {
    fn everything() -> Stale {
        Stale {
            tree: true,
            changes: Some(Pathspec::All),
        }
    }

    fn add(&mut self, other: Stale) {
        self.tree |= other.tree;
        self.changes = match (self.changes.take(), other.changes) {
            (Some(a), Some(b)) => Some(a.merge(b)),
            (a, b) => a.or(b),
        };
    }

    fn is_empty(&self) -> bool {
        !self.tree && self.changes.is_none()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum TreeEvent {
    Stale(Stale),
    /// Watching failed; said once (until another folder is browsed).
    Problem(String),
}

/// What `classify` knows about the folder watched.
#[derive(Clone, Debug, Default)]
pub struct Scope {
    /// The browsed folder, canonical: FSEvents reports real paths (`/private/var` for `/var`).
    pub root: PathBuf,
    /// The repository's git folders, canonical, the longest first: a worktree's own one (its
    /// `HEAD`, `index`) sits inside the shared one (its refs).
    pub git_dirs: Vec<PathBuf>,
    /// What git ignores, relative to `root` (as `files::ignored_paths` lists it).
    pub ignored: HashSet<String>,
}

enum Message {
    Follow(PathBuf, HashSet<String>),
    /// From the stream of this generation: one started for an earlier folder is dropped.
    Fs(u64, notify::Result<Event>),
    Stop,
}

/// Stops watching when dropped.
pub struct TreeWatcher {
    messages: Sender<Message>,
}

impl TreeWatcher {
    /// Watch `root` (the stream starts again only when it is another folder); `ignored` (relative
    /// paths) replaces what git ignores in it.
    pub fn follow(&self, root: PathBuf, ignored: HashSet<String>) {
        // The thread ends only when stopped, or once `deliver` reports nobody listens.
        let _ = self.messages.send(Message::Follow(root, ignored));
    }
}

impl Drop for TreeWatcher {
    fn drop(&mut self) {
        let _ = self.messages.send(Message::Stop);
    }
}

/// Watch the folder given to `follow`; `deliver` gets what each burst of changes made out of date,
/// and problems (and returns false once nobody listens).
pub fn watch_tree(deliver: impl Fn(TreeEvent) -> bool + Send + 'static) -> TreeWatcher {
    let (messages, inbox) = mpsc::channel();
    let events = messages.clone();
    thread::spawn(move || run(&inbox, &events, deliver));
    TreeWatcher { messages }
}

/// The watcher thread: starts a stream for each folder followed, gathers what its events make out
/// of date, and reports it `SETTLE` after the first. Waits with no timeout while nothing is due.
fn run(inbox: &Receiver<Message>, events: &Sender<Message>, deliver: impl Fn(TreeEvent) -> bool) {
    // The folder as `follow` gave it, and what is known of it once its stream started.
    let mut given: Option<PathBuf> = None;
    let mut scope: Option<Scope> = None;
    // Kept for as long as its folder is followed: dropping it stops the stream.
    let mut _stream: Option<RecommendedWatcher> = None;
    let mut generation = 0;
    let mut pending = Stale::default();
    let mut due: Option<Instant> = None;
    let mut reported = false;
    loop {
        let message = match due {
            Some(at) => inbox.recv_timeout(at.saturating_duration_since(Instant::now())),
            None => inbox.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        let mut problem = None;
        match message {
            Err(RecvTimeoutError::Disconnected) | Ok(Message::Stop) => return,
            Err(RecvTimeoutError::Timeout) => {
                due = None;
                if !deliver(TreeEvent::Stale(std::mem::take(&mut pending))) {
                    return;
                }
                continue;
            }
            Ok(Message::Follow(root, ignored)) if given.as_ref() == Some(&root) => {
                if let Some(s) = scope.as_mut() {
                    s.ignored = ignored;
                }
            }
            Ok(Message::Follow(root, ignored)) => {
                _stream = None;
                scope = None;
                reported = false;
                generation += 1;
                match start(&root, generation, events.clone()) {
                    Ok((s, w)) => {
                        scope = Some(Scope { ignored, ..s });
                        _stream = Some(w);
                        // Writes before the stream started went unseen: list once to catch up.
                        pending.add(Stale {
                            tree: false,
                            changes: Some(Pathspec::All),
                        });
                    }
                    Err(e) => problem = Some(e),
                }
                given = Some(root);
            }
            Ok(Message::Fs(g, _)) if g != generation => {}
            Ok(Message::Fs(_, Ok(event))) => {
                if let Some(s) = &scope {
                    pending.add(classify(&event, s));
                }
            }
            Ok(Message::Fs(_, Err(e))) => {
                problem = Some(format!(
                    "watching the folder failed ({e}); r reads it again"
                ));
            }
        }
        if let Some(message) = problem.filter(|_| !reported) {
            reported = true;
            if !deliver(TreeEvent::Problem(message)) {
                return;
            }
        }
        if !pending.is_empty() {
            due.get_or_insert_with(|| Instant::now() + SETTLE);
        }
    }
}

/// Start one stream on `root` and the git folders outside it: added together, so no event falls
/// between two starts (each FSEvents watch call restarts its stream).
fn start(
    root: &Path,
    generation: u64,
    events: Sender<Message>,
) -> Result<(Scope, RecommendedWatcher), String> {
    let failed =
        |e: &dyn std::fmt::Display| format!("cannot watch the folder ({e}); r reads it again");
    let root = root.canonicalize().map_err(|e| failed(&e))?;
    let git_dirs = git_dirs(&root).map_err(|e| failed(&e))?;
    let mut stream = notify::recommended_watcher(move |result| {
        // Gone only when the thread has ended.
        let _ = events.send(Message::Fs(generation, result));
    })
    .map_err(|e| failed(&e))?;
    let mut paths = stream.paths_mut();
    paths
        .add(&root, RecursiveMode::Recursive)
        .map_err(|e| failed(&e))?;
    for dir in git_dirs.iter().filter(|d| !d.starts_with(&root)) {
        paths
            .add(dir, RecursiveMode::Recursive)
            .map_err(|e| failed(&e))?;
    }
    paths.commit().map_err(|e| failed(&e))?;
    let scope = Scope {
        root,
        git_dirs,
        ignored: HashSet::new(),
    };
    Ok((scope, stream))
}

/// The repository's git folder and, for a worktree, the shared one, canonical, the longest first;
/// none outside a repository. An error when git takes longer than `GIT_DIRS_WITHIN` (it is killed).
fn git_dirs(root: &Path) -> Result<Vec<PathBuf>, String> {
    let args = [
        "rev-parse",
        "--path-format=absolute",
        "--git-dir",
        "--git-common-dir",
    ];
    let expired = AtomicBool::new(false);
    let done = AtomicBool::new(false);
    let run = thread::scope(|scope| {
        let timer = scope.spawn(|| {
            let until = Instant::now() + GIT_DIRS_WITHIN;
            while !done.load(Ordering::SeqCst) {
                let now = Instant::now();
                if now >= until {
                    expired.store(true, Ordering::SeqCst);
                    return;
                }
                thread::park_timeout(until - now);
            }
        });
        let run = run_git(root, &args, 1, &expired, &[0]);
        done.store(true, Ordering::SeqCst);
        timer.thread().unpark();
        run
    });
    let run = match run {
        // Only the deadline stops it.
        Err(ListError::Cancelled) => {
            return Err(format!(
                "git rev-parse took over {} s",
                GIT_DIRS_WITHIN.as_secs()
            ));
        }
        other => other.map_err(|e| e.to_string())?,
    };
    let Some(run) = run else {
        return Ok(Vec::new());
    };
    let mut dirs: Vec<PathBuf> = Vec::new();
    for line in run.entries.iter().flat_map(|e| e.lines()) {
        let dir = Path::new(line)
            .canonicalize()
            .map_err(|e| format!("{line}: {e}"))?;
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    dirs.sort_by_key(|d| std::cmp::Reverse(d.as_os_str().len()));
    Ok(dirs)
}

/// What `event` makes out of date. Opening and reading are never changes: inotify reports git's
/// and the tree's own reads as opens, which would start each listing from the last.
pub fn classify(event: &Event, scope: &Scope) -> Stale {
    if event.need_rescan() {
        return Stale::everything();
    }
    if matches!(event.kind, EventKind::Access(_) | EventKind::Other) {
        return Stale::default();
    }
    if event.paths.is_empty() {
        return Stale::everything();
    }
    // A name may have been added, removed or renamed. FSEvents coalesces what happened to a
    // path, so a kind it cannot tell (`Any`) counts too.
    let named = matches!(
        event.kind,
        EventKind::Any
            | EventKind::Create(_)
            | EventKind::Remove(_)
            | EventKind::Modify(ModifyKind::Name(_) | ModifyKind::Any)
    );
    let mut stale = Stale::default();
    for path in &event.paths {
        stale.add(classify_path(path, named, scope));
    }
    stale
}

fn classify_path(path: &Path, named: bool, scope: &Scope) -> Stale {
    // The folder itself renamed or deleted (FSEvents' root-changed event).
    if path == scope.root {
        return Stale::everything();
    }
    if let Some(dir) = scope.git_dirs.iter().find(|d| path.starts_with(d)) {
        let record = path.strip_prefix(dir).is_ok_and(is_git_record);
        return Stale {
            tree: false,
            changes: record.then_some(Pathspec::All),
        };
    }
    // Only watched folders send events; a path outside them is the root spelt another way (in
    // another case on a case-insensitive disk): assume the worst.
    let Ok(rel) = path.strip_prefix(&scope.root) else {
        return Stale::everything();
    };
    match ignored_at(rel, &scope.ignored) {
        Ignored::Inside => Stale::default(),
        // Listed greyed: the tree, never the changes.
        Ignored::Itself => Stale {
            tree: named,
            changes: None,
        },
        // A `.gitignore` rule changes what is greyed and which new files are listed, anywhere.
        Ignored::No if rel.ends_with(".gitignore") => Stale::everything(),
        Ignored::No => Stale {
            tree: named,
            // A name git could not be given as it is (not UTF-8): every file.
            changes: Some(match rel.to_str() {
                Some(rel) => Pathspec::Paths(BTreeSet::from([rel.to_string()])),
                None => Pathspec::All,
            }),
        },
    }
}

/// Whether a path in the git folder is part of git's record of what is committed and staged: the
/// index, HEAD and the refs. Lock files are skipped: git renames each onto its final name, which
/// sends its own event.
fn is_git_record(rel: &Path) -> bool {
    if rel
        .file_name()
        .is_some_and(|n| n.to_string_lossy().ends_with(".lock"))
    {
        return false;
    }
    let mut parts = rel.components();
    let Some(Component::Normal(first)) = parts.next() else {
        return false;
    };
    let alone = parts.next().is_none();
    match first.to_string_lossy().as_ref() {
        "index" | "HEAD" | "packed-refs" => alone,
        "refs" | "reftable" => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{AccessKind, CreateKind, DataChange, Flag, RemoveKind, RenameMode};

    fn scope() -> Scope {
        Scope {
            root: PathBuf::from("/r"),
            git_dirs: vec![
                PathBuf::from("/r/.git/worktrees/w"),
                PathBuf::from("/r/.git"),
            ],
            ignored: ["target".to_string(), "out.log".to_string()].into(),
        }
    }

    fn classified(kind: EventKind, path: &str) -> Stale {
        classify(&Event::new(kind).add_path(PathBuf::from(path)), &scope())
    }

    fn write() -> EventKind {
        EventKind::Modify(ModifyKind::Data(DataChange::Content))
    }

    fn created() -> EventKind {
        EventKind::Create(CreateKind::File)
    }

    fn paths(tree: bool, list: &[&str]) -> Stale {
        let set = list.iter().map(|p| p.to_string()).collect();
        Stale {
            tree,
            changes: Some(Pathspec::Paths(set)),
        }
    }

    fn all_changes() -> Stale {
        Stale {
            tree: false,
            changes: Some(Pathspec::All),
        }
    }

    #[test]
    fn opening_or_reading_a_file_is_never_a_change() {
        for kind in [
            EventKind::Access(AccessKind::Read),
            EventKind::Access(AccessKind::Any),
            EventKind::Other,
        ] {
            assert_eq!(classified(kind, "/r/a.md"), Stale::default());
        }
    }

    #[test]
    fn a_write_lists_that_file_and_a_new_name_reads_the_tree_too() {
        assert_eq!(
            classified(write(), "/r/src/a.rs"),
            paths(false, &["src/a.rs"])
        );
        assert_eq!(
            classified(created(), "/r/src/b.rs"),
            paths(true, &["src/b.rs"])
        );
        let removed = EventKind::Remove(RemoveKind::Any);
        assert_eq!(classified(removed, "/r/b.rs"), paths(true, &["b.rs"]));
        let coalesced = EventKind::Modify(ModifyKind::Any);
        assert_eq!(classified(coalesced, "/r/c.rs"), paths(true, &["c.rs"]));
        let renamed = EventKind::Modify(ModifyKind::Name(RenameMode::Both));
        let both = Event::new(renamed)
            .add_path(PathBuf::from("/r/old.md"))
            .add_path(PathBuf::from("/r/new.md"));
        assert_eq!(
            classify(&both, &scope()),
            paths(true, &["new.md", "old.md"])
        );
    }

    #[test]
    fn inside_an_ignored_folder_nothing_changes_but_the_entry_itself_reads_the_tree() {
        assert_eq!(classified(created(), "/r/target/debug/x"), Stale::default());
        assert_eq!(classified(write(), "/r/target/debug/x"), Stale::default());
        let tree = Stale {
            tree: true,
            changes: None,
        };
        assert_eq!(classified(created(), "/r/target"), tree);
        assert_eq!(classified(write(), "/r/out.log"), Stale::default());
        // Not a prefix match on the name: `targets/` is not ignored.
        assert_eq!(
            classified(write(), "/r/targets/a"),
            paths(false, &["targets/a"])
        );
    }

    #[test]
    fn in_git_only_the_index_head_and_refs_count_and_never_a_lock() {
        for path in [
            "/r/.git/index",
            "/r/.git/HEAD",
            "/r/.git/packed-refs",
            "/r/.git/refs/heads/main",
            "/r/.git/reftable/tables.list",
            "/r/.git/worktrees/w/HEAD",
            "/r/.git/worktrees/w/index",
        ] {
            assert_eq!(classified(write(), path), all_changes(), "{path}");
        }
        for path in [
            "/r/.git/objects/ab/cdef",
            "/r/.git/logs/HEAD",
            "/r/.git/index.lock",
            "/r/.git/refs/heads/main.lock",
            "/r/.git/FETCH_HEAD",
            "/r/.git/worktrees/w/logs/HEAD",
            "/r/.git/HEAD/x",
        ] {
            assert_eq!(classified(write(), path), Stale::default(), "{path}");
        }
    }

    #[test]
    fn the_root_a_rescan_a_gitignore_or_an_unknown_path_reads_everything() {
        let renamed = EventKind::Modify(ModifyKind::Name(RenameMode::From));
        assert_eq!(classified(renamed, "/r"), Stale::everything());
        let rescan = Event::new(EventKind::Other).set_flag(Flag::Rescan);
        assert_eq!(classify(&rescan, &scope()), Stale::everything());
        assert_eq!(classified(write(), "/R/a.md"), Stale::everything());
        assert_eq!(
            classified(write(), "/r/sub/.gitignore"),
            Stale::everything()
        );
    }

    #[test]
    fn many_paths_become_every_file() {
        let mut stale = Stale::default();
        for i in 0..150 {
            stale.add(classified(write(), &format!("/r/f{i}")));
        }
        assert_eq!(stale, all_changes());
    }

    /// The next report within `wait`, if any.
    fn next(rx: &Receiver<TreeEvent>, wait: Duration) -> Option<TreeEvent> {
        rx.recv_timeout(wait).ok()
    }

    /// A repository at `tag` with `files` committed, watched; the catch-up report taken.
    fn watched(
        tag: &str,
        files: &[&str],
    ) -> (PathBuf, impl Fn(&[&str]), TreeWatcher, Receiver<TreeEvent>) {
        let (root, git) = crate::explorer::test_repo::temp_repo(tag);
        for file in files {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "one\n").unwrap();
        }
        git(&["init", "-q"]);
        git(&["add", "."]);
        git(&["commit", "-qm", "start"]);
        let (tx, rx) = mpsc::channel();
        let watcher = watch_tree(move |e| tx.send(e).is_ok());
        watcher.follow(root.clone(), ["target".to_string()].into());
        let started = next(&rx, Duration::from_secs(5));
        assert_eq!(started, Some(TreeEvent::Stale(all_changes())));
        assert_eq!(next(&rx, Duration::from_millis(600)), None, "settled");
        (root, git, watcher, rx)
    }

    /// The paths a report lists the changes of; None for every file or none.
    fn listed(event: &Option<TreeEvent>) -> Option<&BTreeSet<String>> {
        match event {
            Some(TreeEvent::Stale(Stale {
                changes: Some(Pathspec::Paths(p)),
                ..
            })) => Some(p),
            _ => None,
        }
    }

    #[test]
    fn edits_new_files_and_commits_are_reported_and_ignored_ones_are_not() {
        let (root, git, watcher, rx) = watched("tree-watch", &["sub/a.md", "keep.md"]);
        std::fs::create_dir_all(root.join("target")).unwrap();
        // Creating `target` itself reads the tree; what is built in it changes nothing.
        let target = next(&rx, Duration::from_secs(5));
        let tree_only = Stale {
            tree: true,
            changes: None,
        };
        assert_eq!(target, Some(TreeEvent::Stale(tree_only)));
        std::fs::write(root.join("target/out.o"), "built\n").unwrap();
        assert_eq!(next(&rx, Duration::from_secs(1)), None);
        std::fs::write(root.join("sub/a.md"), "two\n").unwrap();
        let edited = next(&rx, Duration::from_secs(5));
        assert!(
            listed(&edited).is_some_and(|p| p.contains("sub/a.md")),
            "{edited:?}"
        );
        std::fs::write(root.join("sub/new.md"), "new\n").unwrap();
        let created = next(&rx, Duration::from_secs(5));
        assert!(
            listed(&created).is_some_and(|p| p.contains("sub/new.md")),
            "{created:?}"
        );
        git(&["commit", "-qam", "edit"]);
        let committed = next(&rx, Duration::from_secs(5));
        assert!(
            matches!(
                &committed,
                Some(TreeEvent::Stale(Stale {
                    changes: Some(Pathspec::All),
                    ..
                }))
            ),
            "{committed:?}"
        );
        drop(watcher);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn scribes_own_git_listings_set_off_nothing() {
        use crate::explorer::commits::{Span, recent_commits};
        use crate::explorer::files::ignored_paths;
        use crate::explorer::grep::grep_files;
        use crate::explorer::status::{base_source, changed_files};
        use crate::explorer::tree::{DiskFs, FileTree};
        let (root, _git, watcher, rx) = watched("tree-watch-own", &["a.md"]);
        let cancel = AtomicBool::new(false);
        let head = Span::default();
        changed_files(&root, &head, &Pathspec::All, &cancel).unwrap();
        let one = Pathspec::Paths(BTreeSet::from(["a.md".to_string()]));
        changed_files(&root, &head, &one, &cancel).unwrap();
        ignored_paths(&root, &cancel).unwrap();
        base_source(&root, "HEAD", "a.md").unwrap();
        grep_files(&root, "one", &cancel).unwrap();
        recent_commits(&root, &cancel).unwrap();
        FileTree::new(root.clone(), Box::new(DiskFs)).rows();
        assert_eq!(next(&rx, Duration::from_secs(2)), None);
        drop(watcher);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_git_stuck_on_a_fifo_is_a_problem_within_the_deadline() {
        use crate::explorer::test_repo::{make_fifo, release_fifo, temp_repo};
        let (root, git) = temp_repo("tree-watch-fifo");
        git(&["init", "-q"]);
        // Every git run in the repository reads its config, and blocks for ever on a FIFO there.
        let fifo = root.join("included");
        make_fifo(&fifo);
        let config = root.join(".git/config");
        let mut text = std::fs::read_to_string(&config).unwrap();
        text.push_str(&format!("[include]\n\tpath = {}\n", fifo.display()));
        std::fs::write(&config, text).unwrap();
        let (tx, rx) = mpsc::channel();
        let watcher = watch_tree(move |e| tx.send(e).is_ok());
        watcher.follow(root.clone(), HashSet::new());
        let event = next(&rx, GIT_DIRS_WITHIN + Duration::from_secs(5));
        let held = release_fifo(&fifo);
        assert!(
            matches!(&event, Some(TreeEvent::Problem(m)) if m.contains("rev-parse")),
            "{event:?}"
        );
        assert!(!held, "git was killed and reaped");
        drop(watcher);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
