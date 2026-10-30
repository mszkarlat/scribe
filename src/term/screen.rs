// Raw mode, the alternate screen, mouse and paste reporting, and putting the terminal back:
// on quit, on a signal, and from the panic hook.
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};

const ALT_ON: &str = "\x1b[?1049h";
const ALT_OFF: &str = "\x1b[?1049l";
const CURSOR_HIDE: &str = "\x1b[?25l";
const CURSOR_SHOW: &str = "\x1b[?25h";
// Button-event tracking (press, release, and motion while a button is held) with SGR coordinates.
// Not crossterm's mouse capture, which also asks for every motion (?1003h).
const MOUSE_ON: &str = "\x1b[?1002h\x1b[?1006h";
const MOUSE_OFF: &str = "\x1b[?1006l\x1b[?1002l\x1b[?1000l";
// Bracketed paste: pasted text arrives as one unit, never as keystrokes.
const PASTE_ON: &str = "\x1b[?2004h";
const PASTE_OFF: &str = "\x1b[?2004l";
pub const SYNC_ON: &str = "\x1b[?2026h";
pub const SYNC_OFF: &str = "\x1b[?2026l";
const CLEAR: &str = "\x1b[2J";
const RESET: &str = "\x1b[0m";

/// Whether a screen is entered, and with the mouse: what the panic hook must undo.
static ACTIVE: AtomicBool = AtomicBool::new(false);
static MOUSE: AtomicBool = AtomicBool::new(false);

fn leave_sequence(mouse: bool) -> String {
    let mouse_off = if mouse { MOUSE_OFF } else { "" };
    format!("{mouse_off}{PASTE_OFF}{RESET}{CURSOR_SHOW}{ALT_OFF}")
}

/// The terminal in the viewer's modes while this lives. Leave it with `leave`; dropping it
/// without leaving (an early return) leaves too.
pub struct Screen {
    mouse: bool,
    active: bool,
}

impl Screen {
    pub fn enter(mouse: bool) -> io::Result<Screen> {
        let mut screen = Screen {
            mouse,
            active: false,
        };
        screen.resume()?;
        Ok(screen)
    }

    /// Take the terminal (again, after a child had it): raw mode, the alternate screen, the modes.
    pub fn resume(&mut self) -> io::Result<()> {
        crossterm::terminal::enable_raw_mode()?;
        let mouse_on = if self.mouse { MOUSE_ON } else { "" };
        let mut out = io::stdout().lock();
        out.write_all(format!("{ALT_ON}{CURSOR_HIDE}{PASTE_ON}{mouse_on}{CLEAR}").as_bytes())?;
        out.flush()?;
        MOUSE.store(self.mouse, Ordering::SeqCst);
        ACTIVE.store(true, Ordering::SeqCst);
        self.active = true;
        Ok(())
    }

    /// Put the terminal back; `extra` is written first (deleting images, say).
    pub fn leave(&mut self, extra: &str) -> io::Result<()> {
        if !self.active {
            return Ok(());
        }
        self.active = false;
        ACTIVE.store(false, Ordering::SeqCst);
        let mut out = io::stdout().lock();
        let written = out
            .write_all(format!("{extra}{}", leave_sequence(self.mouse)).as_bytes())
            .and_then(|()| out.flush());
        // Raw mode goes even when the write failed, so the shell gets a usable terminal.
        let cooked = crossterm::terminal::disable_raw_mode();
        written.and(cooked)
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        if let Err(e) = self.leave("") {
            eprintln!("scribe: could not restore the terminal: {e}");
        }
    }
}

/// Put the terminal back from anywhere (the panic hook), if a screen is entered.
pub fn restore_now() {
    if !ACTIVE.swap(false, Ordering::SeqCst) {
        return;
    }
    let sequence = leave_sequence(MOUSE.load(Ordering::SeqCst));
    let mut out = io::stdout();
    // Best effort on the way down: there is nowhere left to report a failed write.
    let _ = out.write_all(sequence.as_bytes());
    let _ = out.flush();
    let _ = crossterm::terminal::disable_raw_mode();
}

/// A panic restores the terminal before the panic message is printed, so the message lands on
/// the normal screen and the shell is usable. A panic on another thread (highlighting, a listing,
/// the watcher) then ends the process: the viewer cannot go on once the terminal is restored, and
/// would otherwise paint onto the normal screen.
pub fn install_panic_hook() {
    let main = std::thread::current().id();
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // Caught by `catch_quietly`: the caller reports it; the terminal stays as it is.
        if CATCHING.get() {
            return;
        }
        restore_now();
        default(info);
        if std::thread::current().id() != main {
            std::process::abort();
        }
    }));
}

thread_local! {
    /// This thread is inside `catch_quietly`.
    static CATCHING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Run `f`, turning a panic into an `Err` the caller reports, without the panic hook restoring
/// the terminal or ending the process: for work that may fail on one input (a grammar).
pub fn catch_quietly<R>(f: impl FnOnce() -> R + std::panic::UnwindSafe) -> std::thread::Result<R> {
    CATCHING.set(true);
    let result = std::panic::catch_unwind(f);
    CATCHING.set(false);
    result
}
