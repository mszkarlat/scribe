// The viewer's main loop: threads read the terminal, wait for signals, watch the file and
// highlight code, and all of them send events down one channel to this thread, which owns the
// terminal and all state.
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM, SIGWINCH};
use signal_hook::iterator::Signals;

use crate::diagram::cache::{DiagramCache, cache_dir};
use crate::diagram::service::DiagramService;
use crate::diagram::worker::Finished;
use crate::document::read::{Regular, read_regular};
use crate::document::{Doc, parse_file};
use crate::explorer::commits::{Commit, recent_commits};
use crate::explorer::files::{
    FILE_LIMIT, FOLDER_LIMIT, FileList, FileScope, ListedFrom, PREFETCH_INDEX_LIMIT, git_files,
    ignored_paths, index_size, list_files, walk_repos,
};
use crate::explorer::finder::{FinderKind, Listed};
use crate::explorer::grep::{GrepResult, grep_files};
use crate::explorer::load::{Loaded, PREVIEW_MAX_BYTES, from_source, load_file, notice};
use crate::explorer::pane::{Explorer, Ticket};
use crate::explorer::preview::{self, Content, Previews, Request};
use crate::explorer::status::{ChangeList, base_source, changed_files};
use crate::explorer::watch::{Stale, TreeEvent, TreeWatcher, watch_tree};
use crate::highlight::Highlighter;
use crate::highlight::worker::{self, Progress};
use crate::layout::DiagramText;
use crate::nav::clipboard::{clipboard_tool, copy_with_tool, osc52};
use crate::nav::command::{self, CommandResult};
use crate::nav::editor::{edit_outcome, editor_command, editor_string};
use crate::nav::links::open_external;
use crate::nav::select::copied_message;
use crate::nav::shell::{shell_command, shell_outcome};
use crate::nav::state::SavedPosition;
use crate::nav::state::{load_saved_position, save_position, state_dir};
use crate::style::text::sanitise;
use crate::term::caps::{
    Caps, GRAPHICS_QUERY, LATE_SETTLE_MS, Probe, QUERY, ReplyKind, TIMEOUT_MS,
};
use crate::term::child::ChildExit;
use crate::term::child::{reclaim_foreground, run_in_terminal};
use crate::term::input::{Key, KeyDecoder};
use crate::term::screen::{Screen, install_panic_hook};
use crate::watch::{WatchEvent, Watcher, watch_file};
use std::collections::{HashMap, HashSet};

use super::highlights::Highlights;
use super::paint::{Term, draw};
use super::viewer::{CommittedFile, Job, NOTE_MS, Outcome, Viewer, clock};

/// When a walk's files so far are worth sending to the box: each time they have at least doubled
/// since the last sent. The first are the top folder's, the shallowest, which rank first; and all
/// the copies together (and the box filtering each again) cost no more than the whole list once,
/// however the walk's depths are timed.
struct Pace {
    sent: usize,
}

impl Pace {
    fn new() -> Pace {
        Pace { sent: 0 }
    }

    /// Whether to send `count` files; a yes counts as sent.
    fn due(&mut self, count: usize) -> bool {
        if count == 0 || count < self.sent * 2 {
            return false;
        }
        self.sent = count;
        true
    }
}

enum Event {
    Input(Vec<u8>),
    /// The terminal closed (read returned 0) or failed.
    InputEnded(Option<io::Error>),
    Resize,
    /// SIGTERM, SIGHUP or SIGINT: quit as `q` does.
    Terminate,
    Highlight(Progress),
    /// From the watcher of this generation (see `watch_generation`).
    Watch(u64, WatchEvent),
    /// The browsed folder changed on disk: names (read the folders again) or contents (list the
    /// changes again); or watching it failed.
    Tree(TreeEvent),
    /// A diagram render finished in the worker.
    Diagram(Finished),
    /// The preview thread loaded the file selected in the find box.
    Preview(Request, Content),
    /// The browsed folder's files in a scope, listed for the finder.
    Files(FileScope, Ticket, Result<Listed, String>),
    /// The files a walk for a scope has listed so far, while it goes on.
    FilesSoFar(FileScope, Ticket, Listed),
    /// The git projects under the project roots, walked for the project box.
    Projects(Ticket, Result<Listed, String>),
    /// The projects a walk has found so far, while it goes on.
    ProjectsSoFar(Ticket, Listed),
    /// A git work tree's usual files, listed by git alone before the find box asked; None when
    /// git listed none.
    Prefetched(Ticket, Result<Option<Listed>, String>),
    /// What git ignores in the browsed folder.
    Ignored(Ticket, Result<Option<HashSet<String>>, String>),
    /// What differs from HEAD, or the commit picked with `B`, in the browsed folder (`c`, `d`).
    Changes(Ticket, Result<Option<ChangeList>, String>),
    /// The files containing the content search's text.
    Grep(Ticket, Result<Option<GrepResult>, String>),
    /// `d`: the file shown as HEAD (or the picked commit) has it, read for this generation.
    Base(u64, PathBuf, Result<String, String>),
    /// `B`: the recent commits, listed for this generation.
    Commits(u64, Result<Option<Vec<Commit>>, String>),
    /// A `!` command ended.
    CommandDone(Result<CommandResult, String>),
    /// The clipboard tool did not take a copy (OSC 52 still went out): the note to show.
    CopyProblem(String),
}

/// OSC 52 copies up to this size when a clipboard tool takes the copy too, and up to the larger
/// one when it is the only way.
const OSC52_WITH_TOOL_MAX_BYTES: usize = 100 * 1024;
const OSC52_MAX_BYTES: usize = 1024 * 1024;

/// `e` compares the file before and after the editor up to this size; a larger one is edited
/// without the comparison (and without reading it whole twice).
const EDIT_COMPARE_MAX_BYTES: u64 = 256 * 1024 * 1024;

/// Highlight progress re-lays out the document at most this often, or less often when a layout
/// is slow (twice its cost), so a big file colouring in never starves the keys.
const HIGHLIGHT_LAYOUT_EVERY: Duration = Duration::from_millis(100);

pub struct ViewerOptions {
    pub mouse: bool,
    /// Browse mode: Nerd Font icons in the explorer, and its width at start (None: 40).
    pub icons: bool,
    pub explorer_width: Option<usize>,
    /// Diagrams as images when the terminal shows them; text listings otherwise.
    pub images: bool,
    /// Read and write the diagram cache on disk.
    pub cache: bool,
    /// Reopen at, and remember, the reading position.
    pub restore: bool,
    /// Reload when the file changes on disk.
    pub watch: bool,
    /// Start with long lines wrapped (`w` toggles it).
    pub wrap: bool,
    /// The widest the document is laid out, in columns.
    pub max_width: Option<usize>,
    /// Remapped keys: the key pressed → the built-in key it acts as.
    pub keys: HashMap<String, String>,
    /// Folder names the finder does not walk into outside a git repo.
    pub skip_folders: Vec<String>,
    /// Where the project box looks for git projects.
    pub project_roots: Vec<PathBuf>,
    /// The home folder, shown as `~` in the project box.
    pub home: Option<PathBuf>,
}

/// The terminal keys are read from: the terminal's own device, opened fresh as `less` does, also
/// when stdin is the terminal, so the descriptor is scribe's own. It is non-blocking: a read never
/// waits, so the input thread can always be paused within one poll. (A copy of stdin would share
/// its flags, and non-blocking mode would leak into the editor's and the shell's stdin.)
///
/// The device is found by name (`/dev/ttys004`), not opened as `/dev/tty`: macOS's poll does not
/// support that alias device and reports it invalid at once, which read as "readable" and spun
/// the input thread at a full core for as long as scribe ran.
fn key_input() -> io::Result<File> {
    let device = terminal_device();
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(&device)
        .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", device.display())))
}

/// The device behind the first standard descriptor that is a terminal; `/dev/tty` when none is.
fn terminal_device() -> PathBuf {
    [libc::STDIN_FILENO, libc::STDOUT_FILENO, libc::STDERR_FILENO]
        .into_iter()
        .find_map(terminal_name)
        .unwrap_or_else(|| PathBuf::from("/dev/tty"))
}

/// `ttyname` of a descriptor: the device path, or None when it is not a terminal.
fn terminal_name(fd: i32) -> Option<PathBuf> {
    let mut name = vec![0u8; libc::PATH_MAX as usize];
    // SAFETY: `name` is writable for its whole length for the duration of the call; ttyname_r
    // writes a NUL-terminated path within that length or returns an error code.
    let code = unsafe { libc::ttyname_r(fd, name.as_mut_ptr().cast(), name.len()) };
    if code != 0 {
        return None;
    }
    let end = name.iter().position(|byte| *byte == 0)?;
    Some(PathBuf::from(OsStr::from_bytes(&name[..end])))
}

/// Lets the main thread stop the input thread reading while a child (the editor) has the
/// terminal: otherwise both would read the keys typed into it.
#[derive(Default)]
struct InputGate {
    paused: AtomicBool,
    /// The input thread is between a check of `paused` and the end of its read.
    reading: AtomicBool,
    /// Chunks read and sent, not yet decoded: while any wait, nothing held is expired (the rest
    /// of a sequence may be among them, behind other events).
    unread: AtomicUsize,
}

impl InputGate {
    fn pause(&self) {
        self.paused.store(true, Ordering::SeqCst);
        // The thread polls in 50 ms steps: it is out of its read well within this.
        let deadline = Instant::now() + Duration::from_millis(500);
        while self.reading.load(Ordering::SeqCst) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn resume(&self) {
        self.paused.store(false, Ordering::SeqCst);
    }
}

/// Wait up to `ms` for `fd` to have bytes to read.
fn readable(fd: i32, ms: i32) -> io::Result<bool> {
    let mut poll = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one pollfd, owned here, for the duration of the call.
    let n = unsafe { libc::poll(&mut poll, 1, ms) };
    if n < 0 {
        let e = io::Error::last_os_error();
        return if e.kind() == io::ErrorKind::Interrupted {
            Ok(false)
        } else {
            Err(e)
        };
    }
    if n == 0 {
        return Ok(false);
    }
    // An invalid or failed descriptor is reported as an event too, not as readiness: a read
    // would fail with nothing to wait on, and the caller would poll again at once, forever.
    if poll.revents & (libc::POLLNVAL | libc::POLLERR) != 0 {
        return Err(io::Error::other(format!(
            "the terminal cannot be polled for keys (revents {:#x})",
            poll.revents
        )));
    }
    Ok(true)
}

/// The thread reading keys. While paused (a child has the terminal) it closes its descriptor and
/// opens a fresh one on resuming: a terminal descriptor held while a shell takes the terminal
/// fails with EIO afterwards.
fn spawn_input(first: File, gate: Arc<InputGate>, events: Sender<Event>) {
    thread::spawn(move || {
        let mut buf = vec![0u8; 65536];
        let mut input = Some(first);
        loop {
            if gate.paused.load(Ordering::SeqCst) {
                input = None;
                gate.reading.store(false, Ordering::SeqCst);
                thread::sleep(Duration::from_millis(10));
                continue;
            }
            gate.reading.store(true, Ordering::SeqCst);
            if gate.paused.load(Ordering::SeqCst) {
                continue;
            }
            let file = match input.as_mut() {
                Some(file) => file,
                None => match key_input() {
                    Ok(file) => input.insert(file),
                    Err(e) => {
                        let _ = events.send(Event::InputEnded(Some(e)));
                        return;
                    }
                },
            };
            let ready = match readable(file.as_raw_fd(), 50) {
                Ok(ready) => ready,
                Err(e) => {
                    let _ = events.send(Event::InputEnded(Some(e)));
                    return;
                }
            };
            if !ready {
                continue;
            }
            match file.read(&mut buf) {
                Ok(0) => {
                    let _ = events.send(Event::InputEnded(None));
                    return;
                }
                Ok(n) => {
                    gate.unread.fetch_add(1, Ordering::SeqCst);
                    if events.send(Event::Input(buf[..n].to_vec())).is_err() {
                        return;
                    }
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                    ) => {}
                Err(e) => {
                    let _ = events.send(Event::InputEnded(Some(e)));
                    return;
                }
            }
        }
    });
}

/// Whether a child has the terminal, and whether a signal asked to quit meanwhile.
#[derive(Default)]
struct Suspension {
    active: AtomicBool,
    quit_when_back: AtomicBool,
    /// SIGINTs delivered, counted in the signal handler itself (synchronously, before the signal
    /// thread sees them), and how many there had been when the terminal was taken back: a Ctrl-C
    /// typed in the editor can reach the signal thread after the editor has exited (on Linux it
    /// often does), and must still be ignored.
    sigints: AtomicUsize,
    sigints_when_back: AtomicUsize,
}

/// Signals while a child has the terminal: Ctrl-C typed in the editor reaches the whole
/// foreground group, scribe included, and is ignored; SIGTERM or SIGHUP quit once it is back
/// (quitting at once would reset the terminal's modes under the editor).
fn spawn_signals(suspension: Arc<Suspension>, events: Sender<Event>) -> io::Result<()> {
    let counter = suspension.clone();
    // SAFETY: the action only increments an atomic, which is async-signal-safe.
    unsafe {
        signal_hook::low_level::register(SIGINT, move || {
            counter.sigints.fetch_add(1, Ordering::SeqCst);
        })?;
    }
    let mut signals = Signals::new([SIGWINCH, SIGTERM, SIGHUP, SIGINT])?;
    thread::spawn(move || {
        for signal in signals.forever() {
            let suspended = suspension.active.load(Ordering::SeqCst);
            // No SIGINT since the terminal was taken back: this one came while the child ran.
            let from_child_run = suspension.sigints.load(Ordering::SeqCst)
                == suspension.sigints_when_back.load(Ordering::SeqCst);
            let event = match signal {
                SIGWINCH => Event::Resize,
                SIGINT if suspended || from_child_run => continue,
                _ if suspended => {
                    suspension.quit_when_back.store(true, Ordering::SeqCst);
                    continue;
                }
                _ => Event::Terminate,
            };
            if events.send(event).is_err() {
                return;
            }
        }
    });
    Ok(())
}

/// A file as git has it (`Viewer::committed_copy`). A deleted one is not text to diff: it is shown
/// as the base has it, with nothing to mark.
fn committed_loaded(path: &Path, file: &CommittedFile, known: impl Fn(&str) -> bool) -> Loaded {
    match base_source(&file.root, &file.rev, &file.repo_path) {
        Ok(source) => {
            let bytes = source.len() as u64;
            let loaded = from_source(path, source, bytes, known);
            if !file.deleted {
                return loaded;
            }
            Loaded {
                text: false,
                ..loaded
            }
        }
        Err(e) if file.deleted => notice(&format!("deleted, and cannot be read as committed: {e}")),
        Err(e) => notice(&format!("cannot read it as committed: {e}")),
    }
}

fn screen_size(terminal: &Term) -> io::Result<(usize, usize)> {
    let size = terminal.size()?;
    Ok((usize::from(size.width), usize::from(size.height)))
}

/// Problems to report on the normal screen once the viewer has left the terminal.
pub struct Leftovers {
    pub warnings: Vec<String>,
    /// When each step was reached (`--timing`): the first paint, the capability probe's end.
    pub marks: Vec<(&'static str, Instant)>,
    /// What the terminal answered; None when scribe quit before the probe finished.
    pub caps: Option<Caps>,
}

/// What the loop does after an event.
enum Flow {
    Go { paint: bool },
    Quit,
}

struct Session {
    terminal: Term,
    screen: Screen,
    viewer: Viewer,
    decoder: KeyDecoder,
    start: Instant,
    gate: Arc<InputGate>,
    suspension: Arc<Suspension>,
    highlighter: Arc<Highlighter>,
    watcher: Option<Watcher>,
    /// Browsing with watching on: the browsed folder's events.
    tree_watcher: Option<TreeWatcher>,
    /// The explorer's watch version (root and ignored paths) the tree watcher was last given.
    tree_seen: u64,
    /// Config `skip-folders`, for the finder's usual listing and the project walk.
    skip_folders: Vec<String>,
    /// Config `project-roots`, expanded: where the project box looks.
    project_roots: Vec<PathBuf>,
    /// For threads started later (the clipboard tool, the diagram worker) to report back.
    events: Sender<Event>,
    /// Browse mode: the preview thread, loading what the find box's selection shows.
    previews: Option<Previews>,
    probe: Probe,
    probe_state: ProbeState,
    images: bool,
    cache: bool,
    restore: bool,
    watch: bool,
    state_dir: PathBuf,
    /// The file shown is text (not a notice): watched, edited, its position remembered.
    shown_text: bool,
    /// The file shown was read from git (`Viewer::committed_copy`), not from disk: never watched,
    /// read from disk or remembered.
    shown_committed: bool,
    /// Where the file shown was opened: browsing past a file writes a position only if it moved.
    opened_at: Option<SavedPosition>,
    warnings: Vec<String>,
    /// `--timing`: when each step was reached.
    marks: Vec<(&'static str, Instant)>,
    /// The probe finished (answered or timed out).
    probed: bool,
    /// Bumped for every watcher started: events from an older one are dropped.
    watch_generation: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProbeState {
    /// The query is out; the answers count until DA1 or the deadline.
    Waiting { deadline: Instant },
    /// Finished; later replies that change the result are taken after a quiet spell.
    Done { late: Option<Instant> },
}

/// What the viewer starts with.
pub enum Start {
    /// A document: a file (`path`), or stdin (no path).
    Document {
        doc: Doc,
        source: String,
        name: String,
        path: Option<PathBuf>,
    },
    /// A folder to browse; `diff`: start in `d` (`--diff`).
    Folder { root: PathBuf, diff: bool },
}

/// Show the document, or browse the folder, until the reader quits. A file is watched,
/// reloaded, edited and its position remembered, as the options say.
pub fn run_viewer(
    start: Start,
    highlighter: Arc<Highlighter>,
    options: &ViewerOptions,
) -> io::Result<Leftovers> {
    let input = key_input().map_err(|e| {
        io::Error::new(
            e.kind(),
            format!("the terminal cannot be opened for keys ({e}); pipe the output instead (scribe FILE.md | less -R)"),
        )
    })?;
    install_panic_hook();
    let screen = Screen::enter(options.mouse)?;
    let terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
    let (cols, rows) = screen_size(&terminal)?;
    let (tx, rx) = mpsc::channel();
    let to_main = tx.clone();
    let jobs = worker::spawn(highlighter.clone(), move |progress| {
        to_main.send(Event::Highlight(progress)).is_ok()
    });
    let now = Instant::now();
    let start_in_diff = matches!(start, Start::Folder { diff: true, .. });
    let (viewer, path, explorer) = match start {
        Start::Document {
            doc,
            source,
            name,
            path,
        } => {
            // Relative links resolve from the file's folder; text from stdin has none: the working folder.
            let link_base = std::path::absolute(path.as_deref().unwrap_or(Path::new("stdin")))?;
            let viewer = Viewer::new(
                doc,
                source,
                &name,
                link_base,
                cols,
                rows,
                Some(Highlights::new(jobs)),
            );
            (viewer, path, None)
        }
        Start::Folder { root, .. } => {
            let root = std::path::absolute(&root)?;
            let explorer = Explorer::new(root.clone(), options.icons);
            let empty = notice("pick a file in the explorer");
            let viewer = Viewer::new(
                empty.doc,
                empty.source,
                "",
                root.join("README.md"),
                cols,
                rows,
                Some(Highlights::new(jobs)),
            );
            (viewer, None, Some(explorer))
        }
    };
    let browsing = explorer.is_some();
    let from_stdin = path.is_none() && !browsing;
    let gate = Arc::new(InputGate::default());
    let suspension = Arc::new(Suspension::default());
    spawn_input(input, gate.clone(), tx.clone());
    spawn_signals(suspension.clone(), tx.clone())?;
    let tree_watcher = (browsing && options.watch).then(|| {
        let events = tx.clone();
        watch_tree(move |event| events.send(Event::Tree(event)).is_ok())
    });
    let previews = browsing.then(|| {
        let events = tx.clone();
        preview::spawn(highlighter.clone(), move |request, content| {
            events.send(Event::Preview(request, content)).is_ok()
        })
    });
    let mut session = Session {
        terminal,
        screen,
        viewer,
        decoder: KeyDecoder::default(),
        start: now,
        gate,
        suspension,
        highlighter,
        watcher: None,
        tree_watcher,
        tree_seen: 0,
        skip_folders: options.skip_folders.clone(),
        project_roots: options.project_roots.clone(),
        events: tx,
        previews,
        probe: Probe::default(),
        probe_state: ProbeState::Done { late: None },
        images: options.images,
        cache: options.cache,
        restore: options.restore,
        watch: options.watch,
        state_dir: state_dir(),
        shown_text: !browsing,
        shown_committed: false,
        opened_at: None,
        warnings: Vec::new(),
        marks: Vec::new(),
        probed: false,
        watch_generation: 0,
    };
    session
        .viewer
        .set_source_of(path.clone(), from_stdin, explorer, options.explorer_width);
    session
        .viewer
        .configure(options.wrap, options.max_width, options.keys.clone());
    session.viewer.set_home(options.home.clone());
    if let Some(file) = path {
        session.restore_position(&file, now);
        session.watch_shown();
    }
    if browsing {
        session.viewer.queue_ignored();
        match session.viewer.initial_file() {
            Some(first) => session.show(first)?,
            None => session.show_notice("this folder is empty"),
        }
        if start_in_diff {
            session.viewer.start_in_diff(Instant::now());
        }
        session.start_jobs();
    }
    session.ask_graphics()?;
    session.paint(Instant::now())?;
    session.marks.push(("first paint", Instant::now()));
    session.start_probe()?;
    let result = session.event_loop(&rx);
    session.remember_position();
    if let Err(e) = session.viewer.stop_running_command() {
        session
            .warnings
            .push(format!("scribe: cannot stop the running command: {e}"));
    }
    // Images are deleted before the screen goes, or they would stay on the terminal.
    let extra = session.viewer.delete_sent_images();
    session.screen.leave(&extra)?;
    result?;
    let caps = session.probed.then(|| session.probe.result.clone());
    Ok(Leftovers {
        warnings: session.warnings,
        marks: session.marks,
        caps,
    })
}

impl Session {
    fn ms(&self, at: Instant) -> u64 {
        at.duration_since(self.start).as_millis() as u64
    }

    fn event_loop(&mut self, rx: &Receiver<Event>) -> io::Result<()> {
        let mut highlighted_since_layout = false;
        let mut next_highlight_layout = Instant::now();
        loop {
            // Before waiting, so the folder browsed at start (or since) is watched.
            self.follow_tree();
            let now = Instant::now();
            let key_wait = self
                .decoder
                .next_expiry(self.ms(now))
                .map(Duration::from_millis);
            let timer_wait = self
                .viewer
                .next_expiry()
                .map(|until| until.saturating_duration_since(now));
            let layout_wait = highlighted_since_layout
                .then(|| next_highlight_layout.saturating_duration_since(now));
            let probe_wait = self.probe_due().map(|at| at.saturating_duration_since(now));
            let wait = [key_wait, timer_wait, layout_wait, probe_wait]
                .into_iter()
                .flatten()
                .min()
                .unwrap_or(Duration::from_secs(3600));
            let mut paint = false;
            match rx.recv_timeout(wait) {
                Ok(Event::Input(bytes)) => {
                    self.gate.unread.fetch_sub(1, Ordering::SeqCst);
                    let now = Instant::now();
                    let keys = self.decoder.feed_bytes(&bytes, self.ms(now));
                    for key in keys {
                        if let Key::Reply(seq) = &key {
                            paint |= self.take_reply(seq, now);
                            continue;
                        }
                        let outcome = self.viewer.handle(&key, now);
                        // Keys typed with `e` (or the shell) in one read were meant for the
                        // child, which has had the terminal since: they are dropped.
                        let handed_over = matches!(outcome, Outcome::Edit | Outcome::Shell(_));
                        match self.act(outcome)? {
                            Flow::Quit => return Ok(()),
                            Flow::Go { paint: p } => paint |= p,
                        }
                        if handed_over {
                            break;
                        }
                    }
                    // A scroll onto code coloured off screen: lay it out (throttled, as for
                    // highlight progress).
                    if self.viewer.skipped_highlight_on_screen() {
                        highlighted_since_layout = true;
                    }
                }
                Ok(Event::InputEnded(None)) => return Ok(()),
                Ok(Event::InputEnded(Some(e))) => return Err(e),
                Ok(Event::Resize) => {
                    let (cols, rows) = screen_size(&self.terminal)?;
                    self.viewer.resize(cols, rows);
                    paint = true;
                }
                Ok(Event::Terminate) => return Ok(()),
                Ok(Event::Highlight(progress)) => {
                    if self.viewer.take_highlight(progress, Instant::now()) {
                        highlighted_since_layout = true;
                    }
                }
                // A watcher of a file no longer shown may have queued one last event.
                Ok(Event::Watch(generation, event)) if generation == self.watch_generation => {
                    paint |= self.file_changed(event)
                }
                Ok(Event::Watch(..)) => {}
                Ok(Event::Tree(TreeEvent::Stale(stale))) => {
                    // The find box's preview is loaded again if its file may have changed.
                    self.viewer.preview_stale(&stale);
                    match self.tree_stale(stale)? {
                        Flow::Quit => return Ok(()),
                        Flow::Go { paint: p } => paint |= p,
                    }
                }
                Ok(Event::Tree(TreeEvent::Problem(message))) => {
                    self.viewer.notify(&message, 4000, Instant::now());
                    paint = true;
                }
                Ok(Event::Diagram(finished)) => {
                    if self.viewer.take_diagram(finished, Instant::now()) {
                        self.viewer.refresh();
                        paint = true;
                    }
                }
                Ok(Event::Preview(request, content)) => {
                    paint |= self.viewer.take_preview(request, content);
                }
                Ok(Event::FilesSoFar(scope, ticket, listed)) => {
                    self.viewer.take_files_so_far(scope, &ticket, listed);
                    paint = true;
                }
                Ok(Event::ProjectsSoFar(ticket, listed)) => {
                    self.viewer.take_projects_so_far(&ticket, listed);
                    paint = true;
                }
                Ok(Event::Projects(ticket, result)) => {
                    self.viewer.take_projects(&ticket, result);
                    // Opened again while it ran: walk once more.
                    self.list_projects();
                    paint = true;
                }
                Ok(Event::Prefetched(ticket, result)) => {
                    self.viewer.take_prefetch(&ticket, result, Instant::now());
                    // A box opened while it ran lists its folder now if git listed nothing.
                    self.list_files();
                    paint = true;
                }
                Ok(Event::Files(scope, ticket, result)) => {
                    self.viewer.take_files(scope, &ticket, result);
                    // The folders changed while it ran: the open finder's files are listed again.
                    self.list_files();
                    paint = true;
                }
                Ok(Event::Ignored(ticket, result)) => {
                    if let Err(e) = self.viewer.take_ignored(&ticket, result) {
                        self.viewer.notify(
                            &format!("cannot ask git what it ignores: {e}"),
                            4000,
                            Instant::now(),
                        );
                    }
                    // Now known to be a git work tree or not: list its files ahead of the box.
                    self.prefetch_files();
                    paint = true;
                }
                Ok(Event::Changes(ticket, result)) => {
                    let outcome = self.viewer.take_changes(&ticket, result, Instant::now());
                    match self.act(outcome)? {
                        Flow::Quit => return Ok(()),
                        Flow::Go { paint: p } => paint |= p,
                    }
                }
                Ok(Event::Grep(ticket, result)) => {
                    let outcome = self.viewer.take_grep(&ticket, result, Instant::now());
                    match self.act(outcome)? {
                        Flow::Quit => return Ok(()),
                        Flow::Go { paint: p } => paint |= p,
                    }
                }
                Ok(Event::Base(generation, path, result)) => {
                    let outcome = self
                        .viewer
                        .take_base(generation, &path, result, Instant::now());
                    match self.act(outcome)? {
                        Flow::Quit => return Ok(()),
                        Flow::Go { paint: p } => paint |= p,
                    }
                }
                Ok(Event::Commits(generation, result)) => {
                    let outcome = self.viewer.take_commits(generation, result, Instant::now());
                    match self.act(outcome)? {
                        Flow::Quit => return Ok(()),
                        Flow::Go { paint: p } => paint |= p,
                    }
                }
                Ok(Event::CommandDone(result)) => {
                    let outcome = self.viewer.command_finished(result, Instant::now());
                    match self.act(outcome)? {
                        Flow::Quit => return Ok(()),
                        Flow::Go { .. } => {}
                    }
                    self.reload_if_changed()?;
                    // The command may have changed the folder: an open finder lists it again.
                    self.list_files();
                    paint = true;
                }
                Ok(Event::CopyProblem(note)) => {
                    self.viewer.notify(&note, 4000, Instant::now());
                    paint = true;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            }
            let now = Instant::now();
            let expired = if self.gate.unread.load(Ordering::SeqCst) == 0 {
                self.decoder.expire(self.ms(now))
            } else {
                Vec::new()
            };
            for key in expired {
                let outcome = self.viewer.handle(&key, now);
                match self.act(outcome)? {
                    Flow::Quit => return Ok(()),
                    Flow::Go { paint: p } => paint |= p,
                }
            }
            paint |= self.viewer.expire(now);
            paint |= self.probe_timer(now);
            if highlighted_since_layout && now >= next_highlight_layout {
                let started = Instant::now();
                self.viewer.refresh();
                next_highlight_layout =
                    Instant::now() + HIGHLIGHT_LAYOUT_EVERY.max(started.elapsed() * 2);
                highlighted_since_layout = false;
                paint = true;
            }
            // Listings the viewer asked for meanwhile (`c`, `d`, a content search, a re-root).
            paint |= self.start_jobs();
            self.request_preview();
            if paint {
                self.paint(now)?;
            }
        }
    }

    /// The browsed folder changed on disk. Names: as after a `!` command, the folders read again
    /// (and the changes in what changed listed again), the cursor's file shown if the one shown
    /// is gone, and an open finder's files listed again, unless a listing is running: it keeps
    /// running, and lists again once it lands. Only contents (or git's record): `c` / `d` list
    /// their changes again.
    fn tree_stale(&mut self, stale: Stale) -> io::Result<Flow> {
        if stale.tree {
            self.viewer.refresh_tree(stale.changes);
            self.list_files();
            let outcome = self.viewer.sync_explorer();
            return self.act(outcome);
        }
        if let Some(pathspec) = stale.changes {
            self.viewer.changes_stale(pathspec);
        }
        Ok(Flow::Go { paint: false })
    }

    /// Hand the preview thread what the find box's selection shows, when not asked for yet (git
    /// in the load before it stopped). With nothing wanted (the box closed, or no preview pane),
    /// git in a load still running is stopped.
    fn request_preview(&mut self) {
        let Some(previews) = self.previews.as_mut() else {
            return;
        };
        let Some(request) = self.viewer.request_preview() else {
            if !self.viewer.preview_wanted() {
                previews.stop();
            }
            return;
        };
        if previews.send(request).is_err() {
            // The thread is gone only after a panic, which ends the process.
            self.previews = None;
        }
    }

    /// Start the listings the viewer queued, each on its own thread; true when any started.
    fn start_jobs(&mut self) -> bool {
        let jobs = self.viewer.take_jobs();
        let started = !jobs.is_empty();
        for job in jobs {
            let events = self.events.clone();
            match job {
                Job::Changes {
                    ticket,
                    root,
                    span,
                    pathspec,
                } => {
                    thread::spawn(move || {
                        let result = changed_files(&root, &span, &pathspec, &ticket.cancel)
                            .map_err(|e| e.to_string());
                        // Gone only when the viewer has quit.
                        let _ = events.send(Event::Changes(ticket, result));
                    });
                }
                Job::Base {
                    generation,
                    path,
                    root,
                    rev,
                    base_path,
                } => {
                    thread::spawn(move || {
                        let result = base_source(&root, &rev, &base_path);
                        let _ = events.send(Event::Base(generation, path, result));
                    });
                }
                Job::Commits {
                    generation,
                    root,
                    cancel,
                } => {
                    thread::spawn(move || {
                        let result = recent_commits(&root, &cancel).map_err(|e| e.to_string());
                        let _ = events.send(Event::Commits(generation, result));
                    });
                }
                Job::Ignored { ticket, root } => {
                    thread::spawn(move || {
                        let result =
                            ignored_paths(&root, &ticket.cancel).map_err(|e| e.to_string());
                        let _ = events.send(Event::Ignored(ticket, result));
                    });
                }
                Job::Grep { ticket, root, text } => {
                    thread::spawn(move || {
                        let result =
                            grep_files(&root, &text, &ticket.cancel).map_err(|e| e.to_string());
                        let _ = events.send(Event::Grep(ticket, result));
                    });
                }
            }
        }
        started
    }

    fn act(&mut self, outcome: Outcome) -> io::Result<Flow> {
        match outcome {
            Outcome::Quit => Ok(Flow::Quit),
            Outcome::Paint => Ok(Flow::Go { paint: true }),
            Outcome::Ignore => Ok(Flow::Go { paint: false }),
            Outcome::Reload => {
                self.reload()?;
                Ok(Flow::Go { paint: true })
            }
            Outcome::Edit => self.edit(),
            Outcome::Select(path) => {
                self.show(path)?;
                Ok(Flow::Go { paint: true })
            }
            Outcome::Notice(message) => {
                self.show_notice(message);
                Ok(Flow::Go { paint: true })
            }
            Outcome::ListFiles => {
                self.list_files();
                Ok(Flow::Go { paint: true })
            }
            Outcome::ListProjects => {
                self.list_projects();
                Ok(Flow::Go { paint: true })
            }
            Outcome::RunCommand {
                line,
                folder,
                target,
            } => {
                self.run_command(line, folder, &target);
                Ok(Flow::Go { paint: true })
            }
            Outcome::Shell(folder) => self.shell(&folder),
            Outcome::Copy(text) => {
                self.copy(&text)?;
                Ok(Flow::Go { paint: true })
            }
            Outcome::Open(target) => {
                if let Err(e) = open_external(&target) {
                    self.viewer.notify(
                        &format!("could not open link: {e}"),
                        NOTE_MS,
                        Instant::now(),
                    );
                }
                Ok(Flow::Go { paint: true })
            }
        }
    }

    fn parse(&self, path: &Path, source: &str) -> Doc {
        parse_file(path, source, |ext| self.highlighter.knows_extension(ext))
    }

    /// The watcher saw new contents. Contents already shown (read back after `e`, or queued
    /// while the editor ran) are not news.
    fn file_changed(&mut self, event: WatchEvent) -> bool {
        let now = Instant::now();
        match event {
            WatchEvent::Problem(message) => self.viewer.notify(&message, 4000, now),
            WatchEvent::Changed(source) => {
                if source == self.viewer.source() {
                    return false;
                }
                let Some(path) = self.viewer.path().map(Path::to_path_buf) else {
                    return false;
                };
                let doc = self.parse(&path, &source);
                self.viewer.apply_content(
                    doc,
                    source,
                    &format!("updated {}", clock()),
                    "updated",
                    now,
                );
            }
        }
        true
    }

    fn paint(&mut self, now: Instant) -> io::Result<()> {
        let prefix = self.viewer.pending_sequences();
        draw(&mut self.terminal, &self.viewer.frame(now), &prefix)
    }

    /// Ask for images: before the first paint, on the screen still blank, at its top left. A
    /// terminal that prints the query as text has it wiped before the frame goes out.
    fn ask_graphics(&mut self) -> io::Result<()> {
        self.terminal
            .backend_mut()
            .write_all(format!("\x1b[H{GRAPHICS_QUERY}\x1b[2J").as_bytes())
    }

    /// Ask the terminal the rest: cell size, colours, and that it is done. Sent after the first
    /// paint; the answer about images is read with these.
    fn start_probe(&mut self) -> io::Result<()> {
        let backend = self.terminal.backend_mut();
        backend.write_all(QUERY.as_bytes())?;
        backend.flush()?;
        self.probe_state = ProbeState::Waiting {
            deadline: Instant::now() + Duration::from_millis(TIMEOUT_MS),
        };
        Ok(())
    }

    fn probe_due(&self) -> Option<Instant> {
        match self.probe_state {
            ProbeState::Waiting { deadline } => Some(deadline),
            ProbeState::Done { late } => late,
        }
    }

    /// A terminal reply; true when the screen may change.
    fn take_reply(&mut self, seq: &str, now: Instant) -> bool {
        let before = self.probe.result.clone();
        let kind = self.probe.reply(seq);
        match (self.probe_state, kind) {
            (ProbeState::Waiting { .. }, ReplyKind::Done) => self.finish_probe(),
            (ProbeState::Waiting { .. }, _) => false,
            // After the probe gave up: what changed is taken once DA1 says all is in, or after a
            // quiet spell, never per reply (the graphics answer comes before the cell size).
            (ProbeState::Done { late }, ReplyKind::Done) => late.is_some() && self.take_late(),
            (ProbeState::Done { .. }, _) => {
                if self.probe.result != before {
                    self.probe_state = ProbeState::Done {
                        late: Some(now + Duration::from_millis(LATE_SETTLE_MS)),
                    };
                }
                false
            }
        }
    }

    fn probe_timer(&mut self, now: Instant) -> bool {
        match self.probe_state {
            ProbeState::Waiting { deadline } if deadline <= now => self.finish_probe(),
            ProbeState::Done { late: Some(at) } if at <= now => self.take_late(),
            _ => false,
        }
    }

    fn finish_probe(&mut self) -> bool {
        self.probe_state = ProbeState::Done { late: None };
        self.probed = true;
        self.marks.push(("caps probe", Instant::now()));
        self.apply_caps();
        true
    }

    fn take_late(&mut self) -> bool {
        self.probe_state = ProbeState::Done { late: None };
        if self.viewer.shows_images() {
            return false;
        }
        self.apply_caps();
        true
    }

    /// Diagrams as images when the terminal shows them (and `--no-images` is off), else listings.
    fn apply_caps(&mut self) {
        let caps = self.probe.result.clone();
        // The explorer is drawn a shade darker than this.
        self.viewer.set_background(caps.bg.clone());
        if !(self.images && caps.graphics) {
            self.viewer.set_diagrams(None, DiagramText::Listing);
            return;
        }
        let events = self.events.clone();
        let service = DiagramService::new(
            caps.cell_w,
            caps.cell_h,
            caps.bg.unwrap_or_else(|| "#0d1117".into()),
            caps.fg.unwrap_or_else(|| "#e6edf3".into()),
            DiagramCache::new(cache_dir(), self.cache),
            move |finished| events.send(Event::Diagram(finished)).is_ok(),
        );
        self.viewer.set_diagrams(Some(service), DiagramText::Source);
    }

    /// Browse mode: show another file. The position in the old one is remembered, the new one
    /// opens where it was left, and the watcher follows.
    fn show(&mut self, path: PathBuf) -> io::Result<()> {
        self.show_with(path, PREVIEW_MAX_BYTES)
    }

    /// `show`, reading at most `max_bytes` (a larger file is a notice).
    fn show_with(&mut self, path: PathBuf, max_bytes: u64) -> io::Result<()> {
        self.remember_position();
        let highlighter = self.highlighter.clone();
        let known = |ext: &str| highlighter.knows_extension(ext);
        // A file `c` / `d` lists as deleted, or from a span that ends at a commit: shown as git
        // has it, read-only (not watched, no position remembered).
        let committed = self.viewer.committed_copy(&path);
        let loaded = match &committed {
            None => self.load(&path, max_bytes),
            Some(file) => committed_loaded(&path, file, known),
        };
        self.shown_text = loaded.text;
        self.shown_committed = committed.is_some();
        let initial = if self.restore && loaded.text && !self.shown_committed {
            self.saved_position(&path, Instant::now())
        } else {
            None
        };
        self.opened_at = initial;
        self.viewer.open(path, loaded, initial, Instant::now());
        if committed.is_some_and(|file| file.deleted) {
            self.viewer
                .notify("deleted: shown as committed", 4000, Instant::now());
        }
        self.watch_shown();
        Ok(())
    }

    /// Browse mode: show a notice in place of the file. The position in the old one is
    /// remembered and the watcher stops.
    fn show_notice(&mut self, message: &str) {
        self.remember_position();
        self.shown_text = false;
        self.shown_committed = false;
        self.opened_at = None;
        self.viewer.open_notice(notice(message));
        self.watch_shown();
    }

    fn saved_position(&mut self, file: &Path, now: Instant) -> Option<SavedPosition> {
        match load_saved_position(file, &self.state_dir) {
            Ok(pos) => pos,
            Err(e) => {
                self.viewer
                    .notify(&format!("cannot read remembered positions: {e}"), 4000, now);
                None
            }
        }
    }

    /// Open the file at its remembered position (single-file mode, at start).
    fn restore_position(&mut self, file: &Path, now: Instant) {
        if !self.restore {
            return;
        }
        if let Some(pos) = self.saved_position(file, now) {
            self.opened_at = Some(pos);
            self.viewer.open_at(pos);
            self.viewer.notify(
                &format!("back at line {}, where you left off", pos.line),
                NOTE_MS,
                now,
            );
        }
    }

    /// Remember where the reader is in the file shown. Browsing past a file writes nothing.
    fn remember_position(&mut self) {
        if !self.restore || !self.shown_text || self.shown_committed {
            return;
        }
        let Some(path) = self.viewer.path().map(Path::to_path_buf) else {
            return;
        };
        let pos = self.viewer.top_position();
        if self.viewer.browsing() && pos.is_none() && self.opened_at.is_none() {
            return;
        }
        if let Err(e) = save_position(&path, pos, &self.state_dir) {
            self.warnings
                .push(format!("scribe: cannot remember the reading position: {e}"));
        }
    }

    /// Watch the file shown (a text file, with watching on); stop watching anything else.
    fn watch_shown(&mut self) {
        self.watcher = None;
        self.watch_generation += 1;
        let generation = self.watch_generation;
        let Some(path) = self.viewer.path().map(Path::to_path_buf) else {
            return;
        };
        if !self.watch || !self.shown_text || self.shown_committed {
            return;
        }
        let events = self.events.clone();
        match watch_file(&path, self.viewer.source(), move |event| {
            events.send(Event::Watch(generation, event)).is_ok()
        }) {
            Ok(w) => self.watcher = Some(w),
            Err(e) => self.viewer.notify(
                &format!("watching failed ({e}); r reloads by hand"),
                4000,
                Instant::now(),
            ),
        }
    }

    /// Give the tree watcher the browsed folder and what git ignores in it, when either changed.
    fn follow_tree(&mut self) {
        let Some(watcher) = &self.tree_watcher else {
            return;
        };
        let Some((version, root, ignored)) = self.viewer.watch_scope_since(self.tree_seen) else {
            return;
        };
        self.tree_seen = version;
        watcher.follow(root, ignored);
    }

    /// List the browsed folder's files for the finder, in the background.
    fn list_files(&mut self) {
        // The list held first: with files changing steadily it is always stale, and listing it
        // again each time would leave a box that needs it prepared waiting for good.
        if self.prepare_search() {
            return;
        }
        let Some((ticket, root, scope, kind)) = self.viewer.request_files() else {
            return;
        };
        let events = self.events.clone();
        let skip = self.skip_folders.clone();
        thread::spawn(move || {
            // A walk's files so far go to the box as they double, so it fills while deeper
            // folders are read; each costs a copy, so not at every depth.
            let mut pace = Pace::new();
            let mut progress = |paths: &[String], folders: &[String]| {
                let shown = match kind {
                    FinderKind::Folder => folders.len(),
                    _ => paths.len(),
                };
                if !pace.due(shown) {
                    return;
                }
                let list = FileList {
                    paths: paths.to_vec(),
                    folders: folders.to_vec(),
                    from: ListedFrom::Walk,
                    partial: false,
                };
                let listed = Listed::new(list, kind);
                let _ = events.send(Event::FilesSoFar(scope, ticket.clone(), listed));
            };
            let result = list_files(
                &root,
                scope,
                &skip,
                &ticket.cancel,
                FILE_LIMIT,
                &mut progress,
            )
            .map(|list| Listed::new(list, kind))
            .map_err(|e| e.to_string());
            let _ = events.send(Event::Files(scope, ticket, result));
        });
    }

    /// Walk the project roots for the project box, in the background.
    fn list_projects(&mut self) {
        let Some(ticket) = self.viewer.request_projects() else {
            return;
        };
        let events = self.events.clone();
        let roots = self.project_roots.clone();
        let skip = self.skip_folders.clone();
        thread::spawn(move || {
            // As a file walk's: the projects so far each time they have doubled.
            let mut pace = Pace::new();
            let mut progress = |paths: &[String]| {
                if !pace.due(paths.len()) {
                    return;
                }
                let list = FileList {
                    folders: Vec::new(),
                    paths: paths.to_vec(),
                    from: ListedFrom::Walk,
                    partial: false,
                };
                let listed = Listed::new(list, FinderKind::Project);
                let _ = events.send(Event::ProjectsSoFar(ticket.clone(), listed));
            };
            let result = walk_repos(&roots, FOLDER_LIMIT, &skip, &ticket.cancel, &mut progress)
                .map(|list| Listed::new(list, FinderKind::Project))
                .map_err(|e| e.to_string());
            let _ = events.send(Event::Projects(ticket, result));
        });
    }

    /// List a git work tree's usual files for the find box before it is opened: with git alone,
    /// never a walk (see `Viewer::request_prefetch`).
    fn prefetch_files(&mut self) {
        let Some((ticket, root)) = self.viewer.request_prefetch() else {
            return;
        };
        let events = self.events.clone();
        thread::spawn(move || {
            // A repo past the limit, or one whose index cannot be found, is not prefetched: its
            // box lists when opened, and shows git's error there if there is one.
            let small = matches!(index_size(&root), Ok(size) if size <= PREFETCH_INDEX_LIMIT);
            if !small {
                let _ = events.send(Event::Prefetched(ticket, Ok(None)));
                return;
            }
            let result = match git_files(&root, FILE_LIMIT, &ticket.cancel) {
                Ok(Some(list)) if !list.paths.is_empty() => {
                    Ok(Some(Listed::new(list, FinderKind::File)))
                }
                Ok(_) => Ok(None),
                Err(e) => Err(e.to_string()),
            };
            let _ = events.send(Event::Prefetched(ticket, result));
        });
    }

    /// Prepare the listing held for the open box, in the background. False: it needs nothing.
    fn prepare_search(&mut self) -> bool {
        let Some((ticket, scope, kind, held)) = self.viewer.request_search() else {
            return false;
        };
        let events = self.events.clone();
        thread::spawn(move || {
            let listed = held.ready_for(kind);
            let _ = events.send(Event::Files(scope, ticket, Ok(listed)));
        });
        true
    }

    /// Run a `!` command line on a thread; its end comes back as an event.
    fn run_command(&mut self, line: String, folder: PathBuf, target: &str) {
        let events = self.events.clone();
        let previous = self.viewer.previous_root().map(Path::to_path_buf);
        let started =
            command::run_command(&line, &folder, target, previous.as_deref(), move |result| {
                let _ = events.send(Event::CommandDone(result));
            });
        match started {
            Ok(running) => self.viewer.command_started(running, line, folder),
            Err(e) => self
                .viewer
                .command_failed_to_start(&e.to_string(), Instant::now()),
        }
    }

    /// Enter on an empty `!` prompt: hand the terminal to $SHELL in `folder`, then take it back,
    /// read the folders again and reload the file shown if it changed.
    fn shell(&mut self, folder: &Path) -> io::Result<Flow> {
        let cmd = shell_command(std::env::var("SHELL").ok().as_deref());
        let exit = match std::fs::metadata(folder) {
            Ok(meta) if meta.is_dir() => {
                self.hand_over()?;
                println!(
                    "scribe: {} in {}; type exit to come back",
                    cmd.name,
                    sanitise(&folder.display().to_string())
                );
                let exit = run_in_terminal(&cmd.file, &[], Some(folder));
                self.take_back()?;
                exit
            }
            Ok(_) => ChildExit::Failed(format!("not a folder: {}", folder.display())),
            Err(e) => ChildExit::Failed(e.to_string()),
        };
        if self.suspension.quit_when_back.load(Ordering::SeqCst) {
            return Ok(Flow::Quit);
        }
        match shell_outcome(&cmd, &exit) {
            Some(note) => self.viewer.notify(&note, 4000, Instant::now()),
            None => {
                self.viewer.refresh_explorer();
                self.reload_if_changed()?;
            }
        }
        Ok(Flow::Go { paint: true })
    }

    /// Read the file shown again and show it if it changed (after a command or a shell).
    fn reload_if_changed(&mut self) -> io::Result<()> {
        let Some(path) = self.viewer.path().map(Path::to_path_buf) else {
            return Ok(());
        };
        if !self.shown_text || self.shown_committed {
            return Ok(());
        }
        // While browsing the path may have become anything (a FIFO, a folder): shown afresh.
        if self.viewer.browsing() {
            let loaded = self.load(&path, u64::MAX);
            if !loaded.text {
                return self.show_with(path, u64::MAX);
            }
            if loaded.source != self.viewer.source() {
                self.take_reloaded(loaded.doc, loaded.source);
            }
            return Ok(());
        }
        if let Ok(Regular::Text { source, .. }) = read_regular(&path, u64::MAX)
            && source != self.viewer.source()
        {
            let doc = self.parse(&path, &source);
            self.take_reloaded(doc, source);
        }
        Ok(())
    }

    /// The file's contents, read again: shown, the watcher told so it does not report them again.
    fn take_reloaded(&mut self, doc: Doc, source: String) {
        if let Some(w) = &self.watcher {
            w.prime(&source);
        }
        self.viewer
            .apply_content(doc, source, "reloaded", "reloaded", Instant::now());
    }

    /// A file for browse mode, as `explorer::load` loads it.
    fn load(&self, path: &Path, max_bytes: u64) -> Loaded {
        load_file(path, max_bytes, |ext| self.highlighter.knows_extension(ext))
    }

    /// Put `text` on the clipboard: OSC 52 to the terminal, and the platform tool on a thread,
    /// because multiplexers often drop OSC 52.
    fn copy(&mut self, text: &str) -> io::Result<()> {
        let tool = clipboard_tool(|key| std::env::var(key).ok());
        // A huge OSC 52 write stalls or cuts off terminals and multiplexers: past a size it is
        // left to the clipboard tool, and with none the copy is refused.
        let osc52_max = if tool.is_some() {
            OSC52_WITH_TOOL_MAX_BYTES
        } else {
            OSC52_MAX_BYTES
        };
        if text.len() <= osc52_max {
            let backend = self.terminal.backend_mut();
            backend.write_all(osc52(text).as_bytes())?;
            backend.flush()?;
        }
        let Some(tool) = tool else {
            if text.len() > osc52_max {
                self.viewer.notify(
                    "too large to copy through the terminal, and no clipboard tool (pbcopy, wl-copy, xclip)",
                    4000,
                    Instant::now(),
                );
            }
            return Ok(());
        };
        let text = text.to_string();
        let sent_osc52 = text.len() <= osc52_max;
        let problems = self.events.clone();
        thread::spawn(move || {
            if let Err(problem) = copy_with_tool(&text, &tool) {
                let note = if sent_osc52 {
                    format!("{} by OSC 52 only: {problem}", copied_message(&text))
                } else {
                    format!("not copied: {problem}")
                };
                // Gone only when the viewer has quit, and then there is no one to tell.
                let _ = problems.send(Event::CopyProblem(note));
            }
        });
        Ok(())
    }

    /// `r`: read the file again and show it.
    fn reload(&mut self) -> io::Result<()> {
        let now = Instant::now();
        let Some(path) = self.viewer.path().map(Path::to_path_buf) else {
            let why = if self.viewer.browsing() {
                "nothing to reload: pick a file in the explorer"
            } else {
                "nothing to reload: the text came from stdin"
            };
            self.viewer.notify(why, NOTE_MS, now);
            return Ok(());
        };
        if self.viewer.browsing() {
            return self.reload_browsed(path);
        }
        // Never read blindly: the path may have been swapped for a FIFO or a device.
        let read = read_regular(&path, u64::MAX).and_then(|r| match r {
            Regular::Text { source, .. } => Ok(source),
            _ => Err(io::Error::other("not a regular file")),
        });
        match read {
            Ok(source) => {
                let doc = self.parse(&path, &source);
                self.take_reloaded(doc, source);
            }
            Err(e) => self
                .viewer
                .notify(&format!("reload failed: {e}"), NOTE_MS, now),
        }
        Ok(())
    }

    /// `r` while browsing. A notice (a large file, say) or a file shown from HEAD is loaded
    /// afresh, without the size limit; a path that is no longer a readable regular text file is
    /// shown afresh as a notice (never read blindly: it may be a FIFO now).
    fn reload_browsed(&mut self, path: PathBuf) -> io::Result<()> {
        if !self.shown_text || self.shown_committed {
            return self.show_with(path, u64::MAX);
        }
        let loaded = self.load(&path, u64::MAX);
        if !loaded.text {
            return self.show_with(path, u64::MAX);
        }
        self.take_reloaded(loaded.doc, loaded.source);
        Ok(())
    }

    /// `e`: hand the terminal to the editor at the line being read, take it back, re-read the
    /// file and keep the reading position, the changes marked.
    fn edit(&mut self) -> io::Result<Flow> {
        let now = Instant::now();
        let Some(path) = self.viewer.path().map(Path::to_path_buf) else {
            let why = if self.viewer.browsing() {
                "no file to edit: pick one in the explorer"
            } else {
                "no file to edit: the text came from stdin"
            };
            self.viewer.notify(why, NOTE_MS, now);
            return Ok(Flow::Go { paint: true });
        };
        // Never read blindly: browse mode can show a FIFO or a device as a notice. A huge file is
        // edited without comparing it before and after.
        let before = match read_regular(&path, EDIT_COMPARE_MAX_BYTES) {
            Ok(Regular::Text { source, .. }) => Some(source),
            Ok(Regular::Large { .. }) => None,
            Ok(_) => {
                self.viewer
                    .notify("not a regular file: nothing to edit", NOTE_MS, now);
                return Ok(Flow::Go { paint: true });
            }
            // Gone: the editor may make it again.
            Err(_) => None,
        };
        let editor = editor_string(
            std::env::var("VISUAL").ok().as_deref(),
            std::env::var("EDITOR").ok().as_deref(),
        );
        let absolute = std::path::absolute(&path)?;
        let cmd = editor_command(
            &editor,
            &absolute.to_string_lossy(),
            self.viewer.edit_line(),
        );

        self.hand_over()?;
        let exit = run_in_terminal("sh", &cmd.argv, None);
        let after = match read_regular(&path, EDIT_COMPARE_MAX_BYTES) {
            Ok(Regular::Text { source, .. }) => Some(source),
            _ => None,
        };
        self.take_back()?;
        if self.suspension.quit_when_back.load(Ordering::SeqCst) {
            return Ok(Flow::Quit);
        }

        let now = Instant::now();
        let changed = after.is_some() && after != before;
        let outcome = edit_outcome(&cmd, &exit, changed, after.is_none());
        // A notice (a binary or large file) is shown afresh, as it is now, without the size limit.
        if !self.shown_text {
            self.show_with(path, u64::MAX)?;
            self.viewer.notify(&outcome, 4000, now);
            return Ok(Flow::Go { paint: true });
        }
        let hunks = match after {
            Some(source) => {
                let doc = self.parse(&path, &source);
                if let Some(w) = &self.watcher {
                    w.prime(&source);
                }
                // Coming back never jumps: the reader returns to where they were.
                self.viewer.take_content(doc, source)
            }
            None => {
                self.viewer.refresh();
                Vec::new()
            }
        };
        if hunks.is_empty() {
            self.viewer.notify(&outcome, 4000, now);
        } else {
            self.viewer
                .notify_change(&outcome, &outcome, &hunks, 4000, now);
        }
        Ok(Flow::Go { paint: true })
    }

    /// Give the terminal to a child: keys no longer read, a half-received sequence dropped, the
    /// normal screen, cursor, no mouse, cooked mode.
    fn hand_over(&mut self) -> io::Result<()> {
        self.gate.pause();
        self.decoder.flush();
        self.suspension.active.store(true, Ordering::SeqCst);
        let extra = self.viewer.delete_sent_images();
        self.screen.leave(&extra)
    }

    /// Take the terminal back and repaint every cell (the child drew over them).
    fn take_back(&mut self) -> io::Result<()> {
        reclaim_foreground()?;
        self.screen.resume()?;
        let seen = self.suspension.sigints.load(Ordering::SeqCst);
        self.suspension
            .sigints_when_back
            .store(seen, Ordering::SeqCst);
        self.suspension.active.store(false, Ordering::SeqCst);
        // Not `Terminal::clear`, which asks the terminal for the cursor position (the input thread
        // would take the reply): resizing to the full area clears it and resets ratatui's buffers.
        let area = self.terminal.size()?;
        self.terminal
            .resize(ratatui::layout::Rect::new(0, 0, area.width, area.height))?;
        self.gate.resume();
        // The images were deleted on the way out (`hand_over`) and marked unsent, so they are
        // sent again as they come into view.
        let (cols, rows) = screen_size(&self.terminal)?;
        self.viewer.resize(cols, rows);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_walks_files_so_far_go_out_each_time_they_double() {
        let mut pace = Pace::new();
        assert!(!pace.due(0), "nothing to show");
        assert!(pace.due(23), "the top folder's");
        assert!(!pace.due(45));
        assert!(pace.due(46));
        assert!(!pace.due(91));
        assert!(pace.due(70_000));
    }
}
