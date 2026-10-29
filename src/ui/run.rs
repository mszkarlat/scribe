// The viewer's main loop: one thread reads the terminal, one waits for signals, and both send
// events down a channel to this thread, which owns the terminal and all state.
use std::fs::File;
use std::io::{self, IsTerminal, Read};
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM, SIGWINCH};
use signal_hook::iterator::Signals;

use crate::document::Doc;
use crate::highlight::Highlighter;
use crate::highlight::worker::{self, Progress};
use crate::nav::state::{load_saved_position, save_position, state_dir};
use crate::term::input::KeyDecoder;
use crate::term::screen::{Screen, install_panic_hook};

use super::highlights::Highlights;
use super::paint::{Term, draw};
use super::viewer::{Outcome, Viewer};

enum Event {
    Input(Vec<u8>),
    /// The terminal closed (read returned 0) or failed.
    InputEnded(Option<io::Error>),
    Resize,
    /// SIGTERM, SIGHUP or SIGINT: quit as `q` does.
    Terminate,
    Highlight(Progress),
}

/// Highlight progress re-lays out the document at most this often, or less often when a
/// layout is slow (twice its cost), so a big file colouring in never starves the keys.
const HIGHLIGHT_LAYOUT_EVERY: Duration = Duration::from_millis(100);

pub struct ViewerOptions {
    pub mouse: bool,
    /// Reopen at, and remember, the reading position.
    pub restore: bool,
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

fn spawn_input(mut input: File, events: Sender<Event>) {
    thread::spawn(move || {
        let mut buf = vec![0u8; 65536];
        loop {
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

fn spawn_signals(events: Sender<Event>) -> io::Result<()> {
    let mut signals = Signals::new([SIGWINCH, SIGTERM, SIGHUP, SIGINT])?;
    thread::spawn(move || {
        for signal in signals.forever() {
            let event = if signal == SIGWINCH {
                Event::Resize
            } else {
                Event::Terminate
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

/// Show `doc` until the reader quits. `path` is the file (None for stdin): its position is
/// remembered when `restore` is on.
pub fn run_viewer(
    doc: Doc,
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
    let mut screen = Screen::enter(options.mouse)?;
    let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
    let (cols, rows) = screen_size(&terminal)?;
    let (tx, rx) = mpsc::channel();
    let to_main = tx.clone();
    let jobs = worker::spawn(highlighter, move |progress| {
        to_main.send(Event::Highlight(progress)).is_ok()
    });
    let mut viewer = Viewer::new(doc, name, cols, rows, Some(Highlights::new(jobs)));
    let start = Instant::now();
    if let Some(file) = &remembered_at {
        match load_saved_position(file, &dir) {
            Ok(Some(pos)) => {
                viewer.open_at(pos);
                viewer.notify(
                    &format!("back at line {}, where you left off", pos.line),
                    super::viewer::NOTE_MS,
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

    spawn_input(input, tx.clone());
    spawn_signals(tx)?;
    draw(&mut terminal, &viewer.frame(Instant::now()))?;
    let result = event_loop(&mut terminal, &mut viewer, &rx, start);

    if let Some(file) = &remembered_at
        && let Err(e) = save_position(file, viewer.top_position(), &dir)
    {
        warnings.push(format!("scribe: cannot remember the reading position: {e}"));
    }
    screen.leave("")?;
    result?;
    Ok(Leftovers { warnings })
}

fn event_loop(
    terminal: &mut Term,
    viewer: &mut Viewer,
    rx: &Receiver<Event>,
    start: Instant,
) -> io::Result<()> {
    let mut decoder = KeyDecoder::default();
    let ms = |at: Instant| at.duration_since(start).as_millis() as u64;
    let mut highlighted_since_layout = false;
    let mut next_highlight_layout = Instant::now();
    loop {
        let now = Instant::now();
        let key_wait = decoder.next_expiry(ms(now)).map(Duration::from_millis);
        let note_wait = viewer
            .note_expiry()
            .map(|until| until.saturating_duration_since(now));
        let layout_wait =
            highlighted_since_layout.then(|| next_highlight_layout.saturating_duration_since(now));
        let wait = [key_wait, note_wait, layout_wait]
            .into_iter()
            .flatten()
            .min()
            .unwrap_or(Duration::from_secs(3600));
        let mut paint = false;
        match rx.recv_timeout(wait) {
            Ok(Event::Input(bytes)) => {
                let now = Instant::now();
                for key in decoder.feed_bytes(&bytes, ms(now)) {
                    match viewer.handle(&key, now) {
                        Outcome::Quit => return Ok(()),
                        Outcome::Paint => paint = true,
                        Outcome::Ignore => {}
                    }
                }
            }
            Ok(Event::InputEnded(None)) => return Ok(()),
            Ok(Event::InputEnded(Some(e))) => return Err(e),
            Ok(Event::Resize) => {
                let (cols, rows) = screen_size(terminal)?;
                viewer.resize(cols, rows);
                paint = true;
            }
            Ok(Event::Terminate) => return Ok(()),
            Ok(Event::Highlight(progress)) => {
                if viewer.take_highlight(progress, Instant::now()) {
                    highlighted_since_layout = true;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
        let now = Instant::now();
        for key in decoder.expire(ms(now)) {
            match viewer.handle(&key, now) {
                Outcome::Quit => return Ok(()),
                Outcome::Paint => paint = true,
                Outcome::Ignore => {}
            }
        }
        if viewer.expire_note(now) {
            paint = true;
        }
        if highlighted_since_layout && now >= next_highlight_layout {
            let started = Instant::now();
            viewer.refresh();
            next_highlight_layout =
                Instant::now() + HIGHLIGHT_LAYOUT_EVERY.max(started.elapsed() * 2);
            highlighted_since_layout = false;
            paint = true;
        }
        if paint {
            draw(terminal, &viewer.frame(now))?;
        }
    }
}
