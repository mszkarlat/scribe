// The viewer's main loop: threads read the terminal, wait for signals, watch the file and
// highlight code, and all of them send events down one channel to this thread, which owns the
// terminal and all state.
use std::fs::File;
use std::io::{self, IsTerminal, Read, Write};
use std::os::fd::{AsFd, AsRawFd};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM, SIGWINCH};
use signal_hook::iterator::Signals;

use crate::diagram::cache::{DiagramCache, cache_dir};
use crate::diagram::kitty::DELETE_ALL;
use crate::diagram::service::DiagramService;
use crate::diagram::worker::Finished;
use crate::document::{Doc, parse_file};
use crate::highlight::Highlighter;
use crate::highlight::worker::{self, Progress};
use crate::layout::DiagramText;
use crate::nav::clipboard::{clipboard_tool, copy_with_tool, osc52};
use crate::nav::editor::{edit_outcome, editor_command, editor_string};
use crate::nav::links::open_external;
use crate::nav::select::copied_message;
use crate::nav::state::{load_saved_position, save_position, state_dir};
use crate::term::caps::{LATE_SETTLE_MS, Probe, QUERY, ReplyKind, TIMEOUT_MS};
use crate::term::child::run_in_terminal;
use crate::term::input::{Key, KeyDecoder};
use crate::term::screen::{Screen, install_panic_hook};
use crate::watch::{WatchEvent, Watcher, watch_file};

use super::highlights::Highlights;
use super::paint::{Term, draw};
use super::viewer::{NOTE_MS, Outcome, Viewer, clock};

enum Event {
    Input(Vec<u8>),
    /// The terminal closed (read returned 0) or failed.
    InputEnded(Option<io::Error>),
    Resize,
    /// SIGTERM, SIGHUP or SIGINT: quit as `q` does.
    Terminate,
    Highlight(Progress),
    Watch(WatchEvent),
    /// A diagram render finished in the worker.
    Diagram(Finished),
    /// The clipboard tool did not take a copy (OSC 52 still went out): the note to show.
    CopyProblem(String),
}

/// Highlight progress re-lays out the document at most this often, or less often when a layout
/// is slow (twice its cost), so a big file colouring in never starves the keys.
const HIGHLIGHT_LAYOUT_EVERY: Duration = Duration::from_millis(100);

pub struct ViewerOptions {
    pub mouse: bool,
    /// Diagrams as images when the terminal shows them; text listings otherwise.
    pub images: bool,
    /// Read and write the diagram cache on disk.
    pub cache: bool,
    /// Reopen at, and remember, the reading position.
    pub restore: bool,
    /// Reload when the file changes on disk.
    pub watch: bool,
}

/// The stream keys come from: stdin when it is the terminal; otherwise (the document was piped
/// in) the terminal itself, as `less` does.
fn key_input() -> io::Result<File> {
    let stdin = io::stdin();
    if stdin.is_terminal() {
        return Ok(File::from(stdin.as_fd().try_clone_to_owned()?));
    }
    File::open("/dev/tty")
}

/// Lets the main thread stop the input thread reading while a child (the editor) has the
/// terminal: otherwise both would read the keys typed into it.
#[derive(Default)]
struct InputGate {
    paused: AtomicBool,
    /// The input thread is between a check of `paused` and the end of its read.
    reading: AtomicBool,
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
    Ok(n > 0)
}

fn spawn_input(mut input: File, gate: Arc<InputGate>, events: Sender<Event>) {
    thread::spawn(move || {
        let mut buf = vec![0u8; 65536];
        loop {
            if gate.paused.load(Ordering::SeqCst) {
                gate.reading.store(false, Ordering::SeqCst);
                thread::sleep(Duration::from_millis(10));
                continue;
            }
            gate.reading.store(true, Ordering::SeqCst);
            if gate.paused.load(Ordering::SeqCst) {
                continue;
            }
            let ready = match readable(input.as_raw_fd(), 50) {
                Ok(ready) => ready,
                Err(e) => {
                    let _ = events.send(Event::InputEnded(Some(e)));
                    return;
                }
            };
            if !ready {
                continue;
            }
            match input.read(&mut buf) {
                Ok(0) => {
                    let _ = events.send(Event::InputEnded(None));
                    return;
                }
                Ok(n) => {
                    if events.send(Event::Input(buf[..n].to_vec())).is_err() {
                        return;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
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
}

/// Signals while a child has the terminal: Ctrl-C typed in the editor reaches the whole
/// foreground group, scribe included, and is ignored; SIGTERM or SIGHUP quit once it is back
/// (quitting at once would reset the terminal's modes under the editor).
fn spawn_signals(suspension: Arc<Suspension>, events: Sender<Event>) -> io::Result<()> {
    let mut signals = Signals::new([SIGWINCH, SIGTERM, SIGHUP, SIGINT])?;
    thread::spawn(move || {
        for signal in signals.forever() {
            let suspended = suspension.active.load(Ordering::SeqCst);
            let event = match signal {
                SIGWINCH => Event::Resize,
                SIGINT if suspended => continue,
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

fn screen_size(terminal: &Term) -> io::Result<(usize, usize)> {
    let size = terminal.size()?;
    Ok((usize::from(size.width), usize::from(size.height)))
}

/// Problems to report on the normal screen once the viewer has left the terminal.
pub struct Leftovers {
    pub warnings: Vec<String>,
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
    /// The file shown; None for stdin.
    path: Option<PathBuf>,
    highlighter: Arc<Highlighter>,
    watcher: Option<Watcher>,
    /// For threads started later (the clipboard tool, the diagram worker) to report back.
    events: Sender<Event>,
    probe: Probe,
    probe_state: ProbeState,
    images: bool,
    cache: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProbeState {
    /// The query is out; the answers count until DA1 or the deadline.
    Waiting { deadline: Instant },
    /// Finished; later replies that change the result are taken after a quiet spell.
    Done { late: Option<Instant> },
}

/// Show `doc` (parsed from `source`) until the reader quits. `path` is the file (None for stdin):
/// it is watched, reloaded, edited and its position remembered, as the options say.
pub fn run_viewer(
    doc: Doc,
    source: String,
    name: &str,
    path: Option<&Path>,
    highlighter: Arc<Highlighter>,
    options: &ViewerOptions,
) -> io::Result<Leftovers> {
    let input = key_input().map_err(|e| {
        io::Error::new(
            e.kind(),
            format!("stdin is not a terminal and /dev/tty cannot be opened ({e}); pipe the output instead (scribe FILE.md | less -R)"),
        )
    })?;
    let remembered_at: Option<PathBuf> = path.filter(|_| options.restore).map(Path::to_path_buf);
    let dir = state_dir();
    let mut warnings = Vec::new();

    install_panic_hook();
    let screen = Screen::enter(options.mouse)?;
    let terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
    let (cols, rows) = screen_size(&terminal)?;
    let (tx, rx) = mpsc::channel();
    let to_main = tx.clone();
    let jobs = worker::spawn(highlighter.clone(), move |progress| {
        to_main.send(Event::Highlight(progress)).is_ok()
    });
    // Relative links resolve from the file's folder; text from stdin has none: the working folder.
    let link_base = std::path::absolute(path.unwrap_or(Path::new("stdin")))?;
    let mut viewer = Viewer::new(
        doc,
        source,
        name,
        link_base,
        cols,
        rows,
        Some(Highlights::new(jobs)),
    );
    let start = Instant::now();
    if let Some(file) = &remembered_at {
        match load_saved_position(file, &dir) {
            Ok(Some(pos)) => {
                viewer.open_at(pos);
                viewer.notify(
                    &format!("back at line {}, where you left off", pos.line),
                    NOTE_MS,
                    start,
                );
            }
            Ok(None) => {}
            Err(e) => viewer.notify(
                &format!("cannot read remembered positions: {e}"),
                4000,
                start,
            ),
        }
    }
    let watcher = match path.filter(|_| options.watch) {
        Some(file) => {
            let to_main = tx.clone();
            match watch_file(file, viewer.source(), move |event| {
                to_main.send(Event::Watch(event)).is_ok()
            }) {
                Ok(w) => Some(w),
                Err(e) => {
                    viewer.notify(
                        &format!("watching failed ({e}); r reloads by hand"),
                        4000,
                        start,
                    );
                    None
                }
            }
        }
        None => None,
    };

    let copy_problems = tx.clone();
    let gate = Arc::new(InputGate::default());
    let suspension = Arc::new(Suspension::default());
    spawn_input(input, gate.clone(), tx.clone());
    spawn_signals(suspension.clone(), tx)?;
    let mut session = Session {
        terminal,
        screen,
        viewer,
        decoder: KeyDecoder::default(),
        start,
        gate,
        suspension,
        path: path.map(Path::to_path_buf),
        highlighter,
        watcher,
        events: copy_problems,
        probe: Probe::default(),
        probe_state: ProbeState::Done { late: None },
        images: options.images,
        cache: options.cache,
    };
    session.paint(Instant::now())?;
    session.start_probe()?;
    let result = session.event_loop(&rx);

    if let Some(file) = &remembered_at
        && let Err(e) = save_position(file, session.viewer.top_position(), &dir)
    {
        warnings.push(format!("scribe: cannot remember the reading position: {e}"));
    }
    // Images are deleted before the screen goes, or they would stay on the terminal.
    let extra = if session.viewer.shows_images() {
        DELETE_ALL
    } else {
        ""
    };
    session.screen.leave(extra)?;
    result?;
    Ok(Leftovers { warnings })
}

impl Session {
    fn ms(&self, at: Instant) -> u64 {
        at.duration_since(self.start).as_millis() as u64
    }

    fn event_loop(&mut self, rx: &Receiver<Event>) -> io::Result<()> {
        let mut highlighted_since_layout = false;
        let mut next_highlight_layout = Instant::now();
        loop {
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
                    let now = Instant::now();
                    let keys = self.decoder.feed_bytes(&bytes, self.ms(now));
                    for key in keys {
                        if let Key::Reply(seq) = &key {
                            paint |= self.take_reply(seq, now);
                            continue;
                        }
                        let outcome = self.viewer.handle(&key, now);
                        match self.act(outcome)? {
                            Flow::Quit => return Ok(()),
                            Flow::Go { paint: p } => paint |= p,
                        }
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
                Ok(Event::Watch(event)) => paint |= self.file_changed(event),
                Ok(Event::Diagram(finished)) => {
                    if self.viewer.take_diagram(finished, Instant::now()) {
                        self.viewer.refresh();
                        paint = true;
                    }
                }
                Ok(Event::CopyProblem(note)) => {
                    self.viewer.notify(&note, 4000, Instant::now());
                    paint = true;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            }
            let now = Instant::now();
            let expired = self.decoder.expire(self.ms(now));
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
            if paint {
                self.paint(now)?;
            }
        }
    }

    fn act(&mut self, outcome: Outcome) -> io::Result<Flow> {
        match outcome {
            Outcome::Quit => Ok(Flow::Quit),
            Outcome::Paint => Ok(Flow::Go { paint: true }),
            Outcome::Ignore => Ok(Flow::Go { paint: false }),
            Outcome::Reload => {
                self.reload();
                Ok(Flow::Go { paint: true })
            }
            Outcome::Edit => self.edit(),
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
                let Some(path) = self.path.clone() else {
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

    /// Ask the terminal what it can do: images, cell size, colours. Sent after the first paint.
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

    /// Put `text` on the clipboard: OSC 52 to the terminal, and the platform tool on a thread,
    /// because multiplexers often drop OSC 52.
    fn copy(&mut self, text: &str) -> io::Result<()> {
        let backend = self.terminal.backend_mut();
        backend.write_all(osc52(text).as_bytes())?;
        backend.flush()?;
        let Some(tool) = clipboard_tool(|key| std::env::var(key).ok()) else {
            return Ok(());
        };
        let text = text.to_string();
        let problems = self.events.clone();
        thread::spawn(move || {
            if let Err(problem) = copy_with_tool(&text, &tool) {
                // Gone only when the viewer has quit, and then there is no one to tell.
                let _ = problems.send(Event::CopyProblem(format!(
                    "{} by OSC 52 only: {problem}",
                    copied_message(&text)
                )));
            }
        });
        Ok(())
    }

    /// `r`: read the file again and show it.
    fn reload(&mut self) {
        let now = Instant::now();
        let Some(path) = self.path.clone() else {
            self.viewer
                .notify("nothing to reload: the text came from stdin", NOTE_MS, now);
            return;
        };
        match std::fs::read(&path) {
            Ok(bytes) => {
                let source = String::from_utf8_lossy(&bytes).into_owned();
                let doc = self.parse(&path, &source);
                if let Some(w) = &self.watcher {
                    w.prime(&source);
                }
                self.viewer
                    .apply_content(doc, source, "reloaded", "reloaded", now);
            }
            Err(e) => self
                .viewer
                .notify(&format!("reload failed: {e}"), NOTE_MS, now),
        }
    }

    /// `e`: hand the terminal to the editor at the line being read, take it back, re-read the
    /// file and keep the reading position, the changes marked.
    fn edit(&mut self) -> io::Result<Flow> {
        let Some(path) = self.path.clone() else {
            self.viewer.notify(
                "no file to edit: the text came from stdin",
                NOTE_MS,
                Instant::now(),
            );
            return Ok(Flow::Go { paint: true });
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
        let before = std::fs::read(&path).ok();

        self.hand_over()?;
        let exit = run_in_terminal("sh", &cmd.argv, None);
        let after = std::fs::read(&path).ok();
        self.take_back()?;
        if self.suspension.quit_when_back.load(Ordering::SeqCst) {
            return Ok(Flow::Quit);
        }

        let now = Instant::now();
        let changed = after.is_some() && after != before;
        let hunks = match &after {
            Some(bytes) => {
                let source = String::from_utf8_lossy(bytes).into_owned();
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
        let outcome = edit_outcome(&cmd, &exit, changed, after.is_none());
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
        let extra = if self.viewer.shows_images() {
            DELETE_ALL
        } else {
            ""
        };
        self.screen.leave(extra)
    }

    /// Take the terminal back and repaint every cell (the child drew over them).
    fn take_back(&mut self) -> io::Result<()> {
        self.screen.resume()?;
        self.suspension.active.store(false, Ordering::SeqCst);
        // Not `Terminal::clear`, which asks the terminal for the cursor position (the input thread
        // would take the reply): resizing to the full area clears it and resets ratatui's buffers.
        let area = self.terminal.size()?;
        self.terminal
            .resize(ratatui::layout::Rect::new(0, 0, area.width, area.height))?;
        self.gate.resume();
        // The images were deleted on the way out (and the child may have cleared them too).
        self.viewer.forget_transmissions();
        let (cols, rows) = screen_size(&self.terminal)?;
        self.viewer.resize(cols, rows);
        Ok(())
    }
}
