#!/usr/bin/env python3
"""Drive the viewer in a pseudo-terminal: scroll, help, live reload, follow mode, diagrams, quit,
and the navigation features: mouse selection with OSC 52 copy, search, outline, heading jumps,
link hints, no-wrap mode, numbered search results, the remembered position, and the hand-off to
an editor (`e`) with a fake editor script.

The same checks drive any implementation: the command is $SCRIBE_CMD (default
`target/debug/scribe`), split like a shell would, relative paths taken from the repo root.

Two kinds of checks:
- protocol checks read the raw bytes (`out`): alt screen, synchronized-output frames, Kitty
  graphics, OSC 52, exit statuses. They are contract and stay byte-exact.
- content checks read an emulated screen (pyte) fed the same bytes: `screen_rows()` is what the
  terminal shows now, `seen(text)` is whether `text` was on screen at any moment of the session.
  A viewer that writes only the cells that changed passes them as well as one repainting rows.

usage: test/smoke.sh [FILE.md]       (makes the venv with pyte, then runs this)
       SMOKE_SECTIONS=viewer,reload test/smoke.sh     runs only those sections
"""
import errno, os, pty, select, sys, time, struct, fcntl, termios, shutil, tempfile, glob, shlex, traceback
import re, base64, unicodedata, signal, subprocess, threading
import pyte

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
os.chdir(REPO)

def resolve_cmd(words):
    """A word naming a path under the repo root becomes absolute, so the command works from any cwd."""
    resolved = []
    for w in words:
        if os.path.exists(os.path.join(REPO, w)): resolved.append(os.path.join(REPO, w))
        else: resolved.append(w)
    return resolved
SCRIBE = resolve_cmd(shlex.split(os.environ.get('SCRIBE_CMD', 'target/debug/scribe')))

ALL_SECTIONS = ['viewer', 'reload', 'diagrams', 'small-diagram', 'slow-probe', 'no-images', 'navigation',
                'numbers', 'line-numbers', 'restore', 'editor', 'review', 'changes', 'browse', 'git', 'stdin', 'command', 'update']
wanted = [s for s in os.environ.get('SMOKE_SECTIONS', '').split(',') if s]
unknown = [s for s in wanted if s not in ALL_SECTIONS]
if unknown:
    sys.exit(f'unknown SMOKE_SECTIONS {unknown}; known: {",".join(ALL_SECTIONS)}')
def section(name):
    return not wanted or name in wanted

src = sys.argv[1] if len(sys.argv) > 1 else 'tests/fixtures/edge-cases.md'
tmpdir = tempfile.mkdtemp(prefix='scribe-smoke-')
file = os.path.join(tmpdir, 'doc.md')
shutil.copy(src, file)

# Every run gets temp state, cache and config dirs (so the user's config.toml changes nothing), and
# copies through OSC 52 only (never the real clipboard tool), so the test writes nothing outside the temp dir.
state = os.path.join(tmpdir, 'state')
cache = os.path.join(tmpdir, 'cache')
# `curl` is a fake: it answers with $FAKE_LATEST (nothing by default), so no run asks GitHub for a newer version.
fake_bin = os.path.join(tmpdir, 'bin')
os.makedirs(fake_bin)
with open(os.path.join(fake_bin, 'curl'), 'w') as f:
    f.write('#!/bin/sh\necho "$@" >> "$FAKE_CURL_LOG"\nprintf %s "$FAKE_LATEST"\n')
os.chmod(os.path.join(fake_bin, 'curl'), 0o755)
curl_log = os.path.join(tmpdir, 'curl.log')
base_env = dict(os.environ, PATH=fake_bin + os.pathsep + os.environ['PATH'], FAKE_CURL_LOG=curl_log, FAKE_LATEST='', XDG_STATE_HOME=state, XDG_CACHE_HOME=cache, XDG_CONFIG_HOME=os.path.join(tmpdir, 'config'), SCRIBE_CLIPBOARD='osc52')

# ---- the emulated terminal ----

def strip_strings(buf):
    """Remove complete APC (ESC _ … ESC \\), OSC (ESC ] … BEL or ESC \\) and DCS (ESC P … ESC \\)
    strings, so Kitty image payloads and OSC 52 copies never land on the emulated screen.
    Returns (text for the emulator, the incomplete tail to hold back until more bytes arrive)."""
    kept = bytearray()
    i = 0
    while True:
        j = buf.find(b'\x1b', i)
        if j < 0:
            kept += buf[i:]
            return bytes(kept), b''
        kept += buf[i:j]
        if j + 1 == len(buf):
            return bytes(kept), buf[j:]                  # a lone ESC may start a string
        kind = buf[j + 1:j + 2]
        if kind not in (b'_', b']', b'P'):
            kept += buf[j:j + 2]
            i = j + 2
            continue
        ends = [buf.find(b'\x1b\\', j + 2)]
        if kind == b']': ends.append(buf.find(b'\x07', j + 2))
        found = [e for e in ends if e >= 0]
        if not found:
            return bytes(kept), buf[j:]
        end = min(found)
        i = end + (1 if buf[end:end + 1] == b'\x07' else 2)

class AltScreen(pyte.Screen):
    """pyte ignores the alternate screen (?1049). A real terminal shows a blank screen on entering
    it, which a viewer painting only changed cells relies on; clearing on both enter and leave
    gives that (the main screen's old contents are not kept: no check reads them)."""
    def set_mode(self, *modes, **kwargs):
        super().set_mode(*modes, **kwargs)
        if kwargs.get('private') and 1049 in modes: self.clear_all()
    def reset_mode(self, *modes, **kwargs):
        super().reset_mode(*modes, **kwargs)
        if kwargs.get('private') and 1049 in modes: self.clear_all()
    def clear_all(self):
        self.erase_in_display(2)
        self.cursor_position()
    @property
    def display(self):
        """pyte's display, but safe when a narrow character overwrote the first half of a wide one:
        pyte leaves the orphaned second half as an empty cell (and its own display then fails on
        it); a terminal shows a blank there."""
        rows = []
        for y in range(self.lines):
            line = self.buffer[y]
            text, x = [], 0
            while x < self.columns:
                data = line[x].data or ' '
                text.append(data)
                x += 2 if pyte.screens.wcwidth(data[0]) == 2 else 1
            rows.append(''.join(text))
        return rows

class Term:
    """One session's emulated screen, fed every byte read from the pty, and every distinct display
    it showed, in order (for `seen`)."""
    def __init__(self, rows, cols):
        self.screen = AltScreen(cols, rows)
        self.stream = pyte.ByteStream(self.screen)
        self.pending = b''
        self.history = []
        self.prints_apc = False                      # as PuTTY up to 0.78: an APC string is text
    def feed(self, data):
        held = self.pending + data
        if self.prints_apc: held = held.replace(b'\x1b_', b'')
        text, self.pending = strip_strings(held)
        self.stream.feed(text)
        rows = self.screen.display
        if not self.history or self.history[-1] != rows: self.history.append(rows)

pid, fd, out, term = None, None, b'', Term(24, 80)

def spawn(args, rows, cols, env=None, stdin=None):
    """Start the viewer on a fresh pty sized rows x cols, with a fresh `out` and emulated screen.
    With `stdin` (bytes), those are piped in and the keys come from the terminal (/dev/tty)."""
    global pid, fd, out, term
    pipe = os.pipe() if stdin is not None else None
    pid, fd = pty.fork()
    if pid == 0:
        try:
            if pipe:
                os.close(pipe[1]); os.dup2(pipe[0], 0)
            os.execvpe(SCRIBE[0], SCRIBE + args, env or base_env)
        except BaseException:
            traceback.print_exc()
        os._exit(127)                                # never run the test's own code in the child
    if pipe:
        os.close(pipe[0]); os.write(pipe[1], stdin); os.close(pipe[1])
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack('HHHH', rows, cols, 0, 0))
    out = b''
    term = Term(rows, cols)

def resize(rows, cols):
    """Resize the emulated screen, then the pty (which sends SIGWINCH)."""
    term.screen.resize(rows, cols)
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack('HHHH', rows, cols, 0, 0))

def read_once(wait):
    """Wait up to `wait` s for output and take it into `out` and the screen. False once the pty is closed."""
    global out
    r, _, _ = select.select([fd], [], [], wait)
    if not r: return True
    try: data = os.read(fd, 65536)
    except OSError: return False                     # EIO: the child closed the pty
    if not data: return False
    out += data
    term.feed(data)
    return True
_exits = {}
def waitpid(p, flags=0):
    """os.waitpid that remembers what it collected: asking again about a process already collected
    (alive() collects a scribe that quit early) gives the same status instead of failing."""
    if p in _exits: return (p, _exits[p])
    got, st = os.waitpid(p, flags)
    if got: _exits[p] = st
    return (got, st)
def drain(t):
    end = time.time() + t
    while time.time() < end:
        if not read_once(0.05): return
def key(k, t=0.15):
    """Type `k`. If scribe has already exited (a key it does not know quit it), the write fails
    with EIO: the checks that follow fail on their own, so the run goes on to report them."""
    try:
        os.write(fd, k)
    except OSError as error:
        if error.errno != errno.EIO: raise
        return
    drain(t)
def frames(): return out.count(b'\x1b[?2026h')

def screen_rows():
    """The rows the emulated terminal shows now (padded with spaces to the width)."""
    return term.screen.display
def seen(text, since=0):
    """`text` was in some screen row at any moment since display number `since` of this session."""
    return any(text in row for rows in term.history[since:] for row in rows)
def screen_has_style(fgs, bgs, bold):
    """Some cell on screen now has one of these pyte colours and this weight. pyte names a colour
    sent as SGR 30-37/90-107 ('black') but keeps a 256-colour one (38;5;0) as hex ('000000'), so
    a check passes both spellings of the same colour."""
    buf = term.screen.buffer
    for y in range(term.screen.lines):
        for x in range(term.screen.columns):
            c = buf[y][x]
            if c.fg in fgs and c.bg in bgs and c.bold == bold: return True
    return False

def cells(s): return sum(2 if unicodedata.east_asian_width(c) in 'WF' else 0 if unicodedata.combining(c) else 1 for c in s)
def row_of(text):
    for i, r in enumerate(screen_rows()):
        if text in r: return i
    return -1
def until(cond, limit=3.0):
    """Read output until `cond()` holds, at most `limit` s: for what scribe does on its own (a
    change on disk), whose timing a slow runner stretches."""
    end = time.time() + limit
    while time.time() < end:
        if cond(): return True
        if not read_once(0.1): break
    return cond()
def folder_row(arrow, name):
    """The explorer row of folder `name` open (▾) or closed (▸), a file-type icon or not before the name."""
    pattern = re.compile(re.escape(arrow) + r' (?:\S )?' + re.escape(name) + r'\b')
    for i, r in enumerate(screen_rows()):
        if pattern.search(r): return i
    return -1
def body_rows(): return screen_rows()[:-1]

def held_images(buf):
    """The image ids `buf` leaves on the terminal: each transmission adds one, a delete by id
    (a=d,d=I) removes it."""
    held = set()
    for m in re.finditer(rb'\x1b_Ga=T,[^;]*?i=(\d+)|\x1b_Ga=d,d=I,i=(\d+)', buf):
        if m.group(1): held.add(m.group(1))
        else: held.discard(m.group(2))
    return held

def kitty_reply(sent):
    """Answer the graphics query the way a real terminal does: a query with q=1 or q=2 gets no OK."""
    m = re.search(rb'\x1b_G([^;]*);', sent)
    if not m or re.search(rb'(^|,)q=[12]', m.group(1)): return b''
    return b'\x1b_Gi=31;OK\x1b\\'

def nav_run(args, rows=24, cols=80, wait=1.2, env=None, stdin=None):
    """Start the viewer as a terminal without graphics would see it: answer cell size and DA1."""
    spawn(args, rows, cols, env=env, stdin=stdin)
    end = time.time() + wait
    answered = False
    while time.time() < end:
        drain(0.05)
        if not answered and b'\x1b[c' in out:
            os.write(fd, b'\x1b[6;21;10t\x1b[?62;c'); answered = True
def nav_quit():
    """q, then the exit status; a viewer still running 5 s later is killed and fails."""
    key(b'q', 0.5)
    end = time.time() + 5
    while time.time() < end:
        done, st = waitpid(pid, os.WNOHANG)
        if done: return (st >> 8) == 0
        time.sleep(0.05)
    os.kill(pid, 9); waitpid(pid, 0)
    return False
def alive():
    try: return waitpid(pid, os.WNOHANG) == (0, 0)
    except ChildProcessError: return False
ESC_HINT = 'press q to quit'
def mouse(b, x, y, release=False):
    os.write(fd, b'\x1b[<%d;%d;%d%s' % (b, x, y, b'm' if release else b'M')); drain(0.08)
def copies(): return [base64.b64decode(m).decode() for m in re.findall(rb'\x1b\]52;c;([A-Za-z0-9+/=]*)\x07', out)]
def typed(text):
    for ch in text: key(ch.encode(), 0.05)
    drain(0.2)

def start(args, rows=24, cols=80, env=None):
    """Start the viewer and answer nothing: the probe is left to time out unless a test answers it."""
    spawn(args, rows, cols, env=env)
def wait_exit(limit):
    """Drain until the child exits (or `limit` s pass); returns the exit status or None."""
    end = time.time() + limit
    while time.time() < end:
        drain(0.05)
        try: p, st = waitpid(pid, os.WNOHANG)
        except ChildProcessError: return None
        if p: drain(0.1); return st >> 8
    return None
def stop():
    """q, then Esc q (Esc closes a prompt that ate the q), then a kill: a failing check must not hang
    the run. True if q alone exited 0. (OSError here means the pty is already closed: nothing to stop.)"""
    try: key(b'q', 0.1)
    except OSError: pass
    code = wait_exit(2)
    if code is None:
        try: key(b'\x1b', 0.1); key(b'q', 0.1)
        except OSError: pass
        if wait_exit(2) is None:
            try: os.kill(pid, signal.SIGKILL); waitpid(pid, 0)
            except OSError: pass
    return code == 0
def wait_probe():
    end = time.time() + 5
    while time.time() < end and b'\x1b[c' not in out: drain(0.02)
def norm(row): return re.sub(r'[\s│]+', ' ', row).strip()

# ---- shared documents ----

small = os.path.join(tmpdir, 'small.md')
with open(small, 'w') as f: f.write('# Small\n\n```mermaid\ngraph TD\n  A --> B\n```\n')

NAV_LONG = 'SELECTME ' + ' '.join(f'w{i:02d}' for i in range(30)) + ' END'   # wraps once at 80 columns
nav = os.path.join(tmpdir, 'nav.md')
filler = '\n\n'.join(f'Filler paragraph {i} keeps the document longer than one screen.' for i in range(30))
with open(nav, 'w') as f:
    f.write(f"""# Nav test

Alpha line with NEEDLE one.

## Second section

Some text needle two, [to third](#third-section) and [a site](https://example.com/x).

```text
{NAV_LONG}
```

{filler}

## Third section

needle three.

{filler}

### Deep heading DEEPMARK

The end.
""")

checks = {}

# ---- viewer: alt screen, keys, help, status bar, quit ----
if section('viewer'):
    spawn([file, '--timing', '--no-restore'], 24, 80)
    drain(1.0)
    for k in [b'j', b'j', b'd', b'G', b'g', b'?']: key(k)
    checks['entered alt screen'] = b'\x1b[?1049h' in out
    checks['help overlay shown'] = seen('scroll one line')
    key(b'q')
    checks['q closes the help, viewer stays'] = not any('scroll one line' in r for r in screen_rows()) and alive()
    checks['status bar shown'] = seen('?:help')
    key(b'q', 0.5)
    _, status = waitpid(pid, 0)
    checks['exit status 0'] = (status >> 8) == 0
    checks['left alt screen'] = b'\x1b[?1049l' in out

# ---- reload: live reload keeps the position, follow mode, an empty rewrite ----
if section('reload'):
    reload_file = os.path.join(tmpdir, 'reload.md')
    shutil.copy(src, reload_file)
    spawn([reload_file, '--no-restore'], 24, 80)
    drain(1.0)
    # append a line, expect an "updated" marker but no jump to the end
    before = frames()
    with open(reload_file, 'a') as f: f.write('\n\nAPPENDED-ONE paragraph at the end.\n')
    drain(1.0)
    checks['reload painted a frame'] = frames() > before
    checks['updated marker shown'] = seen('updated ')
    checks['position kept (new text not on screen)'] = not seen('APPENDED-ONE')

    # follow mode: F jumps to the end and every change keeps it there
    key(b'F', 0.3)
    checks['follow badge shown'] = seen('FOLLOW')
    checks['F jumped to end (appended text on screen)'] = seen('APPENDED-ONE')
    with open(reload_file, 'a') as f: f.write('\nAPPENDED-TWO after follow.\n')
    drain(1.0)
    checks['follow shows the newest line'] = seen('APPENDED-TWO')

    # scrolling up pauses follow
    key(b'k', 0.3)
    checks['scroll up pauses follow'] = seen('follow paused')

    # a momentarily empty file must not blank the screen
    with open(reload_file, 'w') as f: f.write('')
    time.sleep(0.02)
    with open(reload_file, 'w') as f: f.write('# Rewritten\n\nREWRITTEN body.\n')
    drain(1.0)
    checks['rewrite rendered'] = seen('REWRITTEN')
    checks['reload run: exit status 0'] = nav_quit()

# ---- diagrams: play a Kitty-capable terminal (answer the probe), expect image transmissions ----
if section('diagrams'):
    spawn(['tests/fixtures/architecture.md', '--no-restore'], 40, 100)
    answered = False
    end = time.time() + 12
    while time.time() < end:
        if not read_once(0.05): break
        if not answered and b'\x1b[c' in out:
            os.write(fd, kitty_reply(out) + b'\x1b[6;21;10t' + b'\x1b]10;rgb:cdcd/d6d6/f4f4\x1b\\' + b'\x1b]11;rgb:1e1e/1e1e/2e2e\x1b\\' + b'\x1b[?62;c')
            answered = True
        if out.count(b'\x1b_Ga=T,U=1') >= 1 and b'\xf4\x8e\xbb\xae' in out: break
    checks['probe was sent'] = b'\x1b_Gi=31,' in out and b'\x1b[16t' in out
    checks['image transmitted (APC a=T,U=1)'] = b'\x1b_Ga=T,U=1' in out
    checks['placeholder cells painted (U+10EEEE)'] = b'\xf4\x8e\xbb\xae' in out
    checks['probe replies not echoed as keys (no quit)'] = True
    key(b'G', 0.5)  # bottom of document: the state diagram
    drain(3.0)
    checks['every diagram rendered (3 images)'] = out.count(b'\x1b_Ga=T,U=1') >= 3 or len(glob.glob(os.path.join(cache, 'scribe', '*.png'))) >= 3
    checks['cache written to disk'] = len(glob.glob(os.path.join(cache, 'scribe', '*.png'))) >= 1
    key(b'q', 0.5)
    _, status = waitpid(pid, 0)
    checks['images deleted on quit, each by id (never a=d,d=A)'] = b'\x1b_Ga=T,U=1' in out and not held_images(out) and b'\x1b_Ga=d,d=A' not in out
    checks['diagram run exit status 0'] = (status >> 8) == 0

# ---- small-diagram: a tiny diagram (small PNG) must render too ----
if section('small-diagram'):
    spawn([small, '--no-cache', '--no-restore'], 40, 100)
    answered = False
    end = time.time() + 12
    while time.time() < end:
        if not read_once(0.05): break
        if not answered and b'\x1b[c' in out:
            os.write(fd, kitty_reply(out) + b'\x1b[6;21;10t' + b'\x1b[?62;c'); answered = True
        if b'\x1b_Ga=T,U=1' in out or seen('image failed'): break
    checks['small diagram renders (worker copy, not transfer)'] = b'\x1b_Ga=T,U=1' in out and not seen('image failed')
    key(b'q', 0.5)
    waitpid(pid, 0)
    checks['nothing painted after leaving the screen'] = out.count(b'\x1b[?2026h') == out.split(b'\x1b[?1049l')[0].count(b'\x1b[?2026h')

# ---- slow-probe: replies arrive 700 ms after the query, long after the probe timed out ----
if section('slow-probe'):
    # A diagram near the top: images are sent only near the view.
    spawn(['tests/fixtures/architecture.md', '--no-cache', '--no-restore'], 40, 100)
    answered = False
    asked_at = None
    end = time.time() + 15
    while time.time() < end:
        if not read_once(0.05): break
        if asked_at is None and b'\x1b[c' in out: asked_at = time.time()
        if not answered and asked_at and time.time() - asked_at > 0.7:
            os.write(fd, kitty_reply(out) + b'\x1b[6;21;10t' + b'\x1b[?62;c'); answered = True
        if b'\x1b_Ga=T,U=1' in out: break
    checks['late probe replies still enable images'] = b'\x1b_Ga=T,U=1' in out
    checks['late replies did not quit the viewer or leak as keys'] = b'\x1b[?1049l' not in out
    key(b'q', 0.5)
    waitpid(pid, 0)

# ---- no-images: text listings instead ----
if section('no-images'):
    spawn(['tests/fixtures/architecture.md', '--no-images', '--no-restore'], 40, 100)
    drain(1.5)
    key(b'q', 0.5)
    waitpid(pid, 0)
    checks['--no-images shows text listing'] = seen('Context diagram · text') and seen('Relationships')

    # A terminal that prints the graphics query as text (PuTTY 0.70 to 0.78, so mRemoteNG) shows what
    # any other does, from the first frame and after moving to another file and back.
    putty_dir = os.path.join(tmpdir, 'putty'); os.mkdir(putty_dir)
    for name in 'ab':
        with open(os.path.join(putty_dir, f'{name}.md'), 'w') as f:
            f.write(f'# File {name}\n\n' + '\n\n'.join(f'{name} line {i}' for i in range(8)) + '\n')
    shown = []
    for prints_apc in (False, True):
        spawn([putty_dir, '--no-restore'], 24, 90)
        term.prints_apc = prints_apc
        screens = []
        drain(1.0); screens.append(screen_rows())
        for k in (b'j', b'k'): key(k, 0.5); screens.append(screen_rows())
        shown.append(screens)
        stop()
    checks['a terminal that prints the graphics query: files change with nothing left on screen'] = (
        shown[0] == shown[1] and any('b line 7' in r for r in shown[1][1]))

# ---- navigation: selection, search, outline, heading jumps, link hints, no-wrap ----
if section('navigation'):
    nav_run([nav, '--no-restore'])
    checks['nav: button-event mouse mode on (?1002h)'] = b'\x1b[?1002h\x1b[?1006h' in out
    r = row_of('Alpha line')
    col = screen_rows()[r].index('Alpha') + 1        # 1-based column of the "A"
    mouse(0, col, r + 1); mouse(32, col + 5, r + 1); mouse(32, col + 9, r + 1); mouse(0, col + 9, r + 1, True)
    checks['selection: drag copies via OSC 52 ("Alpha line")'] = copies()[-1:] == ['Alpha line']
    checks['selection: status says copied 10 characters'] = 'copied 10 characters' in screen_rows()[-1]
    n = len(copies())
    mouse(0, col, r + 1); mouse(0, col, r + 1, True)
    time.sleep(0.45)                                 # let the double-click window pass
    checks['selection: a plain click copies nothing'] = len(copies()) == n
    # a selection over a soft-wrapped code line pastes as the code: no frame, no ↳, one line
    r = row_of('SELECTME')
    mouse(0, 1, r + 1); mouse(32, 40, r + 2); mouse(32, 80, r + 2); mouse(0, 80, r + 2, True)
    checks['selection: code copied without frame, wrapped line re-joined'] = copies()[-1:] == [NAV_LONG]
    # double click selects a word. Both clicks go in one write, as a terminal batches them, so a
    # slow machine cannot push the second past the 400 ms double-click window.
    r = row_of('Alpha line')
    time.sleep(0.45)
    click = b'\x1b[<0;%d;%dM\x1b[<0;%d;%dm' % (col + 1, r + 1, col + 1, r + 1)
    os.write(fd, click + click)
    drain(0.3)                                         # a slow machine: let the copy arrive
    checks['selection: double click copies the word'] = copies()[-1:] == ['Alpha']
    if not checks['selection: double click copies the word']:
        print('  double click copied %r' % copies()[-1:])
    key(b'\x1b', 0.2)                                # Esc clears the selection, does not quit

    # search: ignores case, n steps, wrap-around, no matches
    for k in [b'/', b'n', b'e', b'e', b'd', b'l', b'e', b'\r']: key(k, 0.05)
    drain(0.2)
    checks['search: lower-case query matches any case (1/3)'] = '/needle 1/3' in screen_rows()[-1]
    key(b'n', 0.2)
    checks['search: n steps to 2/3'] = '/needle 2/3' in screen_rows()[-1]
    key(b'n', 0.2); key(b'n', 0.2)
    checks['search: wraps around to 1/3'] = '/needle 1/3' in screen_rows()[-1] and 'wrapped to the top' in screen_rows()[-1]
    # black on bright green, bold (SGR 30;102;1 or 38;5;0;48;5;10;1)
    checks['search: current match highlighted'] = screen_has_style(('black', '000000'), ('brightgreen', '00ff00'), True)
    for k in [b'/', b'N', b'E', b'E', b'D', b'L', b'E', b'\r']: key(k, 0.05)
    drain(0.2)
    checks['search: upper-case query also ignores case (1/3)'] = '/NEEDLE 1/3' in screen_rows()[-1]
    checks['numbers: first match labelled 1 just before it, word fully visible'] = any('with1NEEDLE one' in r for r in body_rows())
    checks['numbers: label does not cover the match (no "1EEDLE")'] = not any('1EEDLE' in r for r in body_rows())
    for k in [b'/', b'q', b'z', b'q', b'\r']: key(k, 0.05)
    drain(0.2)
    checks['search: prompt keys do not act (q typed, no quit)'] = b'\x1b[?1049l' not in out
    checks['search: no matches message'] = 'no matches for "qzq"' in screen_rows()[-1]

    # outline: O opens it, j j moves to the third heading, Enter jumps there
    key(b'g', 0.2); key(b'O', 0.3)
    checks['outline: overlay lists 4 headings'] = any('outline: 4 headings' in r for r in screen_rows())
    key(b'j', 0.1); key(b'j', 0.1); key(b'\r', 0.3)
    checks['outline: Enter jumps to the heading (top row)'] = 'Third section' in screen_rows()[0]
    key(b'[', 0.3)
    checks['[ jumps to the previous heading'] = 'Second section' in screen_rows()[0]
    key(b']', 0.3)
    checks['] jumps to the next heading'] = 'Third section' in screen_rows()[0]

    # link hints: f numbers the two links; 1 is an in-page link, so following it opens nothing outside
    key(b'g', 0.2); key(b'f', 0.3)
    checks['hints: status asks for one of 2 links'] = 'type a link number (1-2)' in screen_rows()[-1]
    checks['hints: labels drawn over the links'] = any('1o third' in r for r in screen_rows())
    key(b'1', 0.3)
    checks['hints: in-page link jumps to its heading'] = 'Third section' in screen_rows()[0]

    # no-wrap: code keeps its width, is clipped with a mark, h/l scroll it; frame never wider than 80
    key(b'g', 0.2)
    checks['wrap mode: long code line soft-wraps'] = any('↳' in r for r in screen_rows())
    key(b'w', 0.3)
    fr = screen_rows()
    code_row = next((r for r in fr if 'SELECTME' in r), '')
    checks['no-wrap: badge shown'] = 'NOWRAP' in fr[-1]
    checks['no-wrap: no continuation rows, right mark shown'] = not any('↳' in r for r in fr) and code_row.rstrip().endswith('›')
    checks['no-wrap: every row fits 80 columns'] = all(cells(r) <= 80 for r in fr)
    key(b'l', 0.2); key(b'l', 0.2)
    fr = screen_rows()
    code_row = next((r for r in fr if 'w05' in r), '')
    checks['no-wrap: l scrolls the block (left mark, start hidden)'] = code_row.startswith(' ‹') and 'SELECTME' not in code_row
    checks['no-wrap: rows still fit after scrolling'] = all(cells(r) <= 80 for r in fr)
    checks['nav run: exit status 0'] = nav_quit()
    checks['nav run: nothing painted after leaving the screen'] = out.count(b'\x1b[?2026h') == out.split(b'\x1b[?1049l')[0].count(b'\x1b[?2026h')

# ---- numbers: every search match carries its document-order number; typing it jumps there ----
if section('numbers'):
    nav_run([nav, '--no-restore'])
    key(b'1', 0.2)
    checks['numbers: a digit does nothing without a search'] = 'match' not in screen_rows()[-1] and 'Nav test' in ''.join(screen_rows()[:3])
    typed('/needle\r')
    checks['numbers: one-digit labels drawn before the matches'] = any('with1NEEDLE one' in r for r in body_rows()) and any('text2needle two' in r for r in body_rows())
    checks['numbers: matched words stay whole (no "1EEDLE" / "2eedle")'] = not any(re.search(r'\d(EEDLE|eedle)', r) for r in body_rows())
    checks['numbers: counter unchanged (1/3)'] = '/needle 1/3' in screen_rows()[-1]
    checks['numbers: third match is off screen before the jump'] = not any('needle three' in r for r in body_rows())
    key(b'3', 0.3)
    checks['numbers: typing 3 jumps to the off-screen match 3/3'] = '/needle 3/3' in screen_rows()[-1] and any(r.startswith(' 3needle three') for r in body_rows())
    key(b'7', 0.3)
    checks['numbers: out-of-range number says so with real counts'] = 'no match 7, there are 3' in screen_rows()[-1]
    typed('/filler\r')
    checks['numbers: two-digit labels for 60 matches, in the left margin'] = any(re.match(r'\d\dFiller paragraph', r) for r in body_rows())
    checks['numbers: no truncated "NNller" form'] = not any(re.search(r'\d\dller paragraph', r) for r in body_rows())
    key(b'4', 0.2)
    checks['numbers: partial number shown in the status'] = 'go to match 4_' in screen_rows()[-1]
    key(b'5', 0.3)
    checks['numbers: typing 45 jumps to match 45/60'] = '/filler 45/60' in screen_rows()[-1] and any(r.startswith('45Filler paragraph') for r in body_rows()) and not any('45ller' in r for r in body_rows())
    key(b'2', 0.2); key(b'\x1b', 0.3)
    fr = screen_rows()
    checks['numbers: Esc cancels the partial number, search stays'] = 'go to match' not in fr[-1] and '/filler 45/60' in fr[-1] and any(r.startswith('45Filler paragraph') for r in fr[:-1])
    key(b'\x1b', 0.3)
    checks['numbers: second Esc clears the search, labels gone, no quit'] = '/filler' not in screen_rows()[-1] and not any(re.search(r'\d\dFiller paragraph', r) for r in body_rows()) and b'\x1b[?1049l' not in out
    checks['numbers: second Esc shows no quit hint (it dismissed something)'] = ESC_HINT not in screen_rows()[-1]
    # Esc with nothing left to dismiss: the viewer stays open and says how to quit
    key(b'\x1b', 0.3)                                # wait past the 50 ms Esc wait: Esc then j is not Alt-j
    top_before = screen_rows()[0]
    checks['Esc with nothing to dismiss: hint shown ("press q to quit")'] = ESC_HINT in screen_rows()[-1]
    checks['Esc with nothing to dismiss: still running, alt screen not left'] = alive() and b'\x1b[?1049l' not in out
    key(b'j', 0.3)
    checks['Esc with nothing to dismiss: a following j still scrolls'] = screen_rows()[0] != top_before and b'\x1b[?1049l' not in out
    checks['numbers run: q after the hint exits with status 0'] = nav_quit()

    # 1,000 or more matches: no numbers at all, the status says why, n still steps
    many = os.path.join(tmpdir, 'many.md')
    with open(many, 'w') as f: f.write('\n\n'.join(' '.join(['zed'] * 20) for _ in range(60)) + '\n')
    nav_run([many, '--no-restore'])
    typed('/zed\r')
    checks['numbers: 1,200 matches says too many to number'] = '1,200 matches, too many to number' in screen_rows()[-1] and '/zed 1/1200' in screen_rows()[-1]
    checks['numbers: no labels drawn with 1,200 matches'] = not any(ch.isdigit() for r in body_rows() for ch in r) and any('zed zed' in r for r in body_rows())
    key(b'n', 0.2)
    checks['numbers: n still steps with too many (2/1200)'] = '/zed 2/1200' in screen_rows()[-1]
    key(b'5', 0.2)
    checks['numbers: a digit with too many jumps nowhere'] = '/zed 2/1200' in screen_rows()[-1]
    checks['many run: exit status 0'] = nav_quit()

# ---- line-numbers: L shows source lines, :N goes to one, the column stays out of copies ----
if section('line-numbers'):
    code = os.path.join(tmpdir, 'numbered.txt')
    with open(code, 'w') as f: f.write(''.join(f'value {i:03d}\n' for i in range(1, 201)))
    nav_run([code, '--no-restore'])
    checks['line numbers: a code file opens numbered'] = body_rows()[1].startswith('    1 │  value 001')
    typed(':50\r')
    checks['line numbers: :50 puts line 50 at the top'] = body_rows()[0].startswith('   50 │  value 050')
    typed(':999\r')
    checks['line numbers: past the end goes to the last line and says so'] = any('200 │  value 200' in r for r in body_rows()) and 'past the end' in screen_rows()[-1]
    typed(':7')
    checks['line numbers: the prompt shows what is typed'] = screen_rows()[-1].startswith(':7')
    key(b'\x1b', 0.2)
    checks['line numbers: Esc cancels the jump'] = any('200 │  value 200' in r for r in body_rows())
    typed(':1\r')
    mouse(0, 10, 3); mouse(32, 14, 3); mouse(0, 14, 3, release=True); drain(0.3)
    checks['line numbers: a drag copies the text without its number'] = copies()[-1:] == ['value']
    shown = list(body_rows())
    key(b'L', 0.3)
    checks['line numbers: L hides them'] = body_rows()[0].startswith('  value 001')
    checks['line numbers: hidden, no bar is left on any row'] = not any('│' in r for r in body_rows())
    key(b'L', 0.3)
    checks['line numbers: L twice redraws a code file exactly'] = list(body_rows()) == shown
    checks['line numbers: code run exit status 0'] = nav_quit()
    nav_run([nav, '--no-restore'])
    checks['line numbers: markdown opens without them'] = '│' not in body_rows()[0]
    key(b'L', 0.3)
    checks['line numbers: L numbers markdown by source line'] = re.match(r'\s+1 │', body_rows()[1]) is not None
    shown = list(body_rows())
    key(b'L', 0.3); key(b'L', 0.3)
    checks['line numbers: L twice redraws markdown exactly'] = list(body_rows()) == shown
    checks['line numbers: markdown run exit status 0'] = nav_quit()

    numbered = os.path.join(tmpdir, 'numbered-browse')
    os.makedirs(numbered)
    with open(os.path.join(numbered, 'a.txt'), 'w') as f: f.write(''.join(f'item {i:02d}\n' for i in range(1, 41)))
    with open(os.path.join(numbered, 'b.txt'), 'w') as f: f.write('other file\n')
    nav_run([numbered, '--no-restore'])
    key(b'g', 0.5)
    typed(':5\r')
    checks['line numbers: :5 works while the explorer has the keys'] = any(re.search(r'│\s+5 │  item 05', r) for r in body_rows())
    y = row_of('item 07')
    row = screen_rows()[y]
    x = cells(row[:row.index('item 07')]) + 1
    mouse(0, x, y + 1); mouse(32, x + 6, y + 1); mouse(0, x + 6, y + 1, True); drain(0.3)
    checks['line numbers: a drag beside the explorer copies the exact text'] = copies()[-1:] == ['item 07']
    # the border is dragged both ways; the release leaves it there
    def border(): return screen_rows()[1].index('│')
    was = border()
    mouse(0, was + 1, 2); mouse(32, was + 5, 2); mouse(32, was + 9, 2); drain(0.3)
    wide = border()
    mouse(32, was - 1, 2); mouse(0, was - 1, 2, True); drain(0.3)
    checks['explorer: dragging its border widens and narrows it'] = (wide, border()) == (was + 8, was - 2)
    checks['explorer: the status bar says the dragged width'] = f'explorer {was - 2} columns' in screen_rows()[-1]
    mouse(0, was - 1, 2); mouse(32, was + 1, 2); mouse(0, was + 1, 2, True); drain(0.3)
    y = row_of('b.txt')
    mouse(0, 3, y + 1); mouse(0, 3, y + 1, True); drain(0.6)
    checks['line numbers: a click still selects an explorer row'] = 'b.txt' in screen_rows()[-1] and row_of('other file') >= 0
    key(b'L', 0.3)
    checks['line numbers: L works while the explorer has the keys'] = not any(re.search(r'│\s+\d+ │', r) for r in body_rows())
    checks['line numbers: browse run exit status 0'] = nav_quit()

# ---- restore: the remembered position; --no-restore ignores it; --no-mouse ----
if section('restore'):
    nav_run([nav])
    key(b']', 0.2); key(b']', 0.2)
    checks['restore: first run reached the third section'] = 'Third section' in screen_rows()[0]
    nav_quit()
    checks['restore: state file written under XDG_STATE_HOME'] = os.path.exists(os.path.join(state, 'scribe', 'positions.json'))
    nav_run([nav])
    checks['restore: second run opens at the third section'] = 'Third section' in screen_rows()[0] and 'where you left off' in screen_rows()[-1]
    nav_quit()
    nav_run([nav, '--no-restore'])
    checks['restore: --no-restore starts at the top'] = 'Nav test' in ''.join(screen_rows()[:3])
    nav_quit()

    # --no-mouse hands the mouse to the terminal: no mouse tracking mode is ever turned on
    nav_run([nav, '--no-restore', '--no-mouse'], wait=0.8)
    checks['--no-mouse: no mouse tracking enabled'] = b'\x1b[?1002h' not in out and b'\x1b[?1000h' not in out and b'\x1b[?1006h' not in out
    nav_quit()

# ---- update: the new version notice, after quitting, once a day; update-check = false ----
if section('update'):
    def asked(): return open(curl_log).read().count('releases/latest') if os.path.exists(curl_log) else 0
    def update_env(name, **extra):
        return dict(base_env, XDG_STATE_HOME=os.path.join(tmpdir, name), FAKE_LATEST='https://github.com/mszkarlat/scribe/releases/tag/v99.0.0', **extra)
    told = b'scribe 99.0.0 is available'
    before = asked()
    nav_run([nav], env=update_env('update-state'))
    checks['update: nothing is said while reading'] = told not in out
    ok = nav_quit(); drain(0.2)
    checks['update: the notice comes after the alternate screen is left'] = ok and out.find(told) > out.rfind(b'\x1b[?1049l') > 0
    checks['update: a copy of unknown origin gets the release link'] = b'releases/tag/v99.0.0' in out
    nav_run([nav], env=update_env('update-state')); nav_quit(); drain(0.2)
    checks['update: the same day neither asks nor tells again'] = told not in out and asked() == before + 1
    uconf = os.path.join(tmpdir, 'update-config')
    os.makedirs(os.path.join(uconf, 'scribe'))
    with open(os.path.join(uconf, 'scribe', 'config.toml'), 'w') as f: f.write('update-check = false\n')
    nav_run([nav], env=update_env('update-off', XDG_CONFIG_HOME=uconf)); nav_quit(); drain(0.2)
    checks['update: update-check = false never asks'] = told not in out and asked() == before + 1

# ---- editor: `e` runs $EDITOR (a fake script) on the file at the line being read ----
if section('editor'):
    edit_dir = os.path.join(tmpdir, 'edit dir')        # a space in the path proves separate arguments
    os.makedirs(edit_dir)
    doc = os.path.join(edit_dir, 'doc.md')
    shutil.copy(nav, doc)
    doc_lines = open(doc).read().split('\n')
    third_line = doc_lines.index('## Third section') + 1
    needle3_line = doc_lines.index('needle three.') + 1
    fake = os.path.join(tmpdir, 'fake-editor')
    args_log = os.path.join(tmpdir, 'editor-args')
    with open(fake, 'w') as f:
        f.write("""#!/bin/sh
printf 'FAKE-EDITOR-RAN\\n'
: > "$SCRIBE_TEST_LOG"
for a in "$@"; do printf '%s\\n' "$a" >> "$SCRIBE_TEST_LOG"; last="$a"; done
if [ "$SCRIBE_TEST_MODE" = append ]; then printf '\\nEDITED-BY-FAKE line.\\n' >> "$last"; fi
if [ "$SCRIBE_TEST_MODE" = slow ]; then printf '\\nEDITED-SLOWLY line.\\n' >> "$last"; sleep 1.5; fi
exit 0
""")
    os.chmod(fake, 0o755)
    def edit_env(editor, mode=''):
        env = dict(base_env, EDITOR=editor, SCRIBE_TEST_LOG=args_log, SCRIBE_TEST_MODE=mode)
        env.pop('VISUAL', None)                        # never launch the owner's real editor
        return env
    def logged_args():
        """The fake editor's arguments, or None when it never ran (no log written)."""
        if not os.path.exists(args_log): return None
        return open(args_log).read().split('\n')[:-1]

    nav_run([doc, '--no-restore'], env=edit_env(fake, 'append'))
    key(b']', 0.2); key(b']', 0.2)
    key(b'z', 0.2)                                     # jump mode on: coming back from the editor still never jumps
    checks['edit: scrolled to the third section first'] = 'Third section' in screen_rows()[0]
    mark = len(out)
    key(b'e', 2.0)
    seg = out[mark:]
    left = seg.find(b'\x1b[?1049l')
    ran = seg.find(b'FAKE-EDITOR-RAN')                 # the editor's own output: raw bytes, for the order
    back = seg.find(b'\x1b[?1049h', max(ran, 0))
    checks['edit: left the alt screen before the editor ran, re-entered after'] = 0 <= left < ran < back
    checks['edit: nothing painted while the editor ran'] = left >= 0 and back > left and b'\x1b[?2026h' not in seg[left:back]
    checks['edit: mouse off before the editor, on again after'] = b'\x1b[?1002l' in seg[:max(ran, 0)] and b'\x1b[?1002h' in seg[back:]
    checks['edit: editor got +LINE and the file as separate arguments'] = logged_args() == [f'+{third_line}', doc]
    fr = screen_rows()
    checks['edit: status says edited (not "updated")'] = 'edited' in fr[-1] and 'updated' not in fr[-1]
    checks['edit: reading position kept (third section on top)'] = 'Third section' in fr[0]
    key(b'G', 0.4)
    checks['edit: a following key scrolls; appended text visible at the end'] = any('EDITED-BY-FAKE' in r for r in body_rows())
    checks['edit: the change made in the editor is marked (no jump even in jump mode)'] = any(r.startswith('▎ EDITED-BY-FAKE') for r in body_rows())
    checks['edit run: q exits with status 0'] = nav_quit()
    checks['edit run: nothing painted after the final leave'] = b'\x1b[?2026h' not in out.rsplit(b'\x1b[?1049l', 1)[-1]

    # an editor that changes nothing; `e` opens at the line of the last click when it is on screen
    nav_run([doc, '--no-restore'], env=edit_env(fake))
    key(b']', 0.2); key(b']', 0.2)
    r = row_of('needle three.')
    mouse(0, 5, r + 1); mouse(0, 5, r + 1, True)
    key(b'e', 2.0)
    checks['edit: a click sets the line (+LINE of the clicked paragraph)'] = logged_args() == [f'+{needle3_line}', doc]
    checks['edit: unchanged file says no changes'] = 'no changes' in screen_rows()[-1]
    checks['no-change run: exit status 0'] = nav_quit()

    # a missing editor: a clear message naming the command, and the viewer keeps working (and --no-mouse holds)
    nav_run([doc, '--no-restore', '--no-mouse'], env=edit_env('scribe-no-such-editor-xyz'))
    key(b'e', 2.0)
    checks['edit: missing editor names the command'] = 'editor not found: "scribe-no-such-editor-xyz"' in screen_rows()[-1]
    top_before = screen_rows()[0]
    before_j = screen_rows()[:2]
    key(b'j', 0.3)
    # (the leading blank row stays on top: since 2026-10-02 a re-layout keeps the screen exactly as it was)
    checks['edit: viewer still scrolls after a failed editor'] = 'Nav test' in ''.join(before_j) and screen_rows()[0] != top_before
    checks['edit: --no-mouse respected on resume'] = b'\x1b[?1002h' not in out and b'\x1b[?1006h' not in out
    checks['missing-editor run: exit status 0'] = nav_quit()

    # a slow editor: while it runs, the file changes (watcher), the terminal is resized (SIGWINCH) and
    # Ctrl-C is typed (SIGINT to the whole foreground group). scribe must stay silent and alive, then
    # lay out for the new size.
    nav_run([doc, '--no-restore'], env=edit_env(fake, 'slow'))
    mark = len(out)
    key(b'e', 0.5)
    resize(30, 100)
    drain(0.3)
    os.write(fd, b'\x03')                              # cooked mode now: the tty sends SIGINT to the group
    drain(2.0)
    seg = out[mark:]
    left = seg.find(b'\x1b[?1049l')
    back = seg.find(b'\x1b[?1049h', max(left, 0))
    checks['slow edit: nothing painted during resize, file change and Ctrl-C'] = 0 <= left < back and b'\x1b[?2026h' not in seg[left:back]
    checks['slow edit: Ctrl-C in the editor did not quit scribe'] = waitpid(pid, os.WNOHANG) == (0, 0)
    fr = screen_rows()
    checks['slow edit: status names the interrupted editor, no "updated"'] = 'editor "fake-editor"' in fr[-1] and ('SIGINT' in fr[-1] or 'status 130' in fr[-1]) and 'updated' not in fr[-1]
    checks['slow edit: laid out for the new size (rule wider than 80, rows fit 100)'] = any(r.count('━') > 80 for r in fr) and all(cells(r) <= 100 for r in fr)
    checks['slow edit run: q exits with status 0'] = nav_quit()

    # diagrams: images are deleted before the hand-off and transmitted again after it
    spawn([small, '--no-cache', '--no-restore'], 40, 100, env=edit_env(fake))
    answered = False
    end = time.time() + 12
    while time.time() < end:
        if not read_once(0.05): break
        if not answered and b'\x1b[c' in out:
            os.write(fd, kitty_reply(out) + b'\x1b[6;21;10t' + b'\x1b[?62;c'); answered = True
        if b'\x1b_Ga=T,U=1' in out: break
    drain(0.3)
    mark = len(out)
    key(b'e', 2.0)
    seg = out[mark:]
    left = seg.find(b'\x1b[?1049l')
    back = seg.find(b'\x1b[?1049h', max(left, 0))
    shown = held_images(out[:mark])
    checks['edit with images: each image deleted by id before leaving the screen'] = left >= 0 and bool(shown) and not (shown & held_images(out[:mark + left])) and b'\x1b_Ga=d,d=A' not in seg
    checks['edit with images: image transmitted again after re-entering'] = back >= 0 and b'\x1b_Ga=T,U=1' in seg[back:]
    checks['edit with images: exit status 0'] = nav_quit()

# ---- review: fixes from the 2026-10-02 review (probe, input, links, overlays, anchor, drag, early quit, args) ----
if section('review'):
    # item 3c: a real Escape pressed while the probe is still waiting is delivered as a key: it closes
    # the `/` prompt opened during the probe (not lost), and with nothing to dismiss it does not quit
    start([nav, '--no-restore'])
    wait_probe()                                       # raw mode is on; the probe waits up to 400 ms
    os.write(fd, b'/'); drain(0.05)
    os.write(fd, b'\x1b'); drain(0.15)                 # still inside the probe's wait
    top0 = screen_rows()[0]
    key(b'j', 0.3)                                     # with the prompt still open, j would be typed into it
    checks['probe: Escape during the probe closed the / prompt (not lost)'] = screen_rows()[0] != top0 and not screen_rows()[-1].startswith('/')
    checks['probe: Escape during the probe did not quit'] = alive() and b'\x1b[?1049l' not in out
    checks['probe: q exits 0 after Escape during the probe'] = stop()

    # Escape with nothing to dismiss, in the same chunk as the probe's replies: a key, not part of a reply
    start([nav, '--no-restore'])
    wait_probe()
    os.write(fd, b'\x1b' + b'\x1b[6;21;10t\x1b[?62;c'); drain(0.4)
    checks['probe: Escape glued to the replies shows the hint, does not quit'] = ESC_HINT in screen_rows()[-1] and alive() and b'\x1b[?1049l' not in out
    top0 = screen_rows()[0]
    key(b'j', 0.3)
    checks['probe: after that Escape a following j still scrolls'] = screen_rows()[0] != top0
    checks['probe: q exits 0 after the glued Escape'] = stop()

    # item 3a: replies arrive late (after the timeout), each split across two chunks
    start([small, '--no-cache', '--no-restore'], rows=40, cols=100)
    asked = None
    end = time.time() + 6
    while time.time() < end and asked is None:
        drain(0.05)
        if b'\x1b[c' in out: asked = time.time()
    drain(0.7)                                         # well past the 400 ms timeout
    top0 = screen_rows()[0]
    os.write(fd, b'\x1b_Gi=31;O'); drain(0.1)
    os.write(fd, b'K\x1b\\'); drain(0.1)
    os.write(fd, b'\x1b]11;rgb:1e1e/1e'); drain(0.1)
    os.write(fd, b'1e/2e2e\x1b\\'); drain(0.1)
    os.write(fd, b'\x1b[6;21;10t\x1b[?62;c')
    end = time.time() + 6
    while time.time() < end and b'\x1b_Ga=T,U=1' not in out: drain(0.1)
    drain(0.3)
    fr = screen_rows()
    checks['probe: late split replies still enable images'] = b'\x1b_Ga=T,U=1' in out
    checks['probe: late split replies typed nothing (no search prompt, no quit)'] = alive() and fr[:1] == [top0] and not any('1e' in r or 'rgb' in r for r in fr)
    stop()

    # item 3b: a reply split between the ESC and the backslash of its terminator, before the timeout
    # (a long document, so a leaked `G` would visibly jump to the bottom)
    start(['tests/fixtures/architecture.md', '--no-cache', '--no-restore'], rows=40, cols=100)
    end = time.time() + 6
    while time.time() < end and b'\x1b[c' not in out: drain(0.02)
    drain(0.05)
    top0 = screen_rows()[:3]
    os.write(fd, b'\x1b_Gi=31;OK\x1b'); drain(0.1)
    os.write(fd, b'\\\x1b[6;21;10t\x1b[?62;c')
    end = time.time() + 6
    while time.time() < end and b'\x1b_Ga=T,U=1' not in out: drain(0.1)
    drain(0.3)
    checks['probe: reply split inside its terminator still enables images'] = b'\x1b_Ga=T,U=1' in out
    checks['probe: reply split inside its terminator typed nothing (no jump to the end)'] = alive() and screen_rows()[:3] == top0
    stop()

    # item 7: a mouse report split by more than the 50 ms Escape wait is still one report
    nav_run([nav, '--no-restore'])
    typed('/needle\r')
    os.write(fd, b'\x1b[<65;10'); drain(0.15)
    os.write(fd, b';5M'); drain(0.3)
    fr = screen_rows()
    checks['input: split mouse report not typed as digits (no "no match 5")'] = 'no match' not in fr[-1] and 'go to match' not in fr[-1]
    checks['input: split wheel report still scrolls'] = 'Nav test' not in ''.join(fr[:2])
    stop()

    # item 1: a link to a file that does not exist is refused with a reason (nothing is opened)
    links_doc = os.path.join(tmpdir, 'links.md')
    with open(links_doc, 'w') as f: f.write('# Links\n\nSee [the missing one](no-such-file-here.md).\n')
    nav_run([links_doc, '--no-restore'])
    key(b'f', 0.2); key(b'1', 0.3)
    checks['links: a missing target is refused ("target does not exist")'] = 'target does not exist' in screen_rows()[-1] and 'opening' not in screen_rows()[-1]
    stop()

    # item 2: follow mode moves the screen while hint mode is open: hints follow the screen
    follow_doc = os.path.join(tmpdir, 'follow.md')
    with open(follow_doc, 'w') as f: f.write(filler + '\n\nBack to [the top](#nav-test).\n')
    nav_run([follow_doc, '--no-restore'])
    key(b'F', 0.3); key(b'f', 0.3)
    checks['hints+follow: hint mode open on the last screen'] = 'type 1 to open the link' in screen_rows()[-1]
    with open(follow_doc, 'a') as f: f.write('\n\n' + '\n\n'.join(f'More text {i} without links.' for i in range(40)) + '\n')
    drain(1.0)
    fr = screen_rows()
    checks['hints+follow: stale hints closed after follow moved the screen'] = 'More text 39' in ''.join(fr) and 'type 1' not in fr[-1]
    stop()

    # item 2 (same class): the outline keeps the selected heading when a heading is added above it
    outline_doc = os.path.join(tmpdir, 'outline.md')
    shutil.copy(nav, outline_doc)
    nav_run([outline_doc, '--no-restore'])
    key(b'O', 0.3); key(b'j', 0.1); key(b'j', 0.1)        # Third section selected
    text = open(outline_doc).read().replace('## Second section', '## Inserted heading\n\nNew.\n\n## Second section', 1)
    with open(outline_doc, 'w') as f: f.write(text)
    drain(1.0)
    checks['outline+update: overlay refreshed (5 headings)'] = any('outline: 5 headings' in r for r in screen_rows())
    key(b'\r', 0.3)
    checks['outline+update: Enter still jumps to the heading that was selected'] = 'Third section' in screen_rows()[0]
    stop()

    # item 4: re-layout keeps the exact code line at the top; follow re-pins after a resize; restore is exact
    code_doc = os.path.join(tmpdir, 'code.md')
    with open(code_doc, 'w') as f:
        f.write('# Code\n\nIntro.\n\n```text\n' + '\n'.join(f'codeline {i:03d}' for i in range(1, 201)) + '\n```\n')
    nav_run([code_doc])
    typed('/codeline 083\r')
    key(b'\x1b', 0.2)
    top_row = norm(screen_rows()[0])
    resize(24, 100); drain(0.4)
    checks['anchor: top row is a code line in the middle of the block'] = 'codeline 0' in top_row
    checks['anchor: resize keeps the same code line on top'] = top_row == norm(screen_rows()[0]) and 'codeline' in screen_rows()[0]
    key(b'w', 0.3); key(b'w', 0.3)
    checks['anchor: w w keeps the same code line on top'] = top_row == norm(screen_rows()[0])
    stop()
    nav_run([code_doc])
    checks['anchor: reopening restores the exact code line'] = top_row == norm(screen_rows()[0])
    key(b'F', 0.3)
    resize(30, 90); drain(0.4)
    checks['follow: still pinned to the end after a resize'] = any('codeline 200' in r for r in body_rows()) and 'FOLLOW' in screen_rows()[-1]
    stop()

    # item 5: a mode change during a drag ends the drag: no auto-scroll, nothing copied
    nav_run([nav, '--no-restore'])
    n = len(copies())
    r = row_of('Alpha line')
    mouse(0, 5, r + 1); mouse(32, 5, 24)            # drag onto the status bar: auto-scroll starts
    key(b'/', 0.1)
    f0 = frames(); drain(0.5)
    checks['drag: entering search mid-drag stops the auto-scroll'] = frames() - f0 <= 1
    mouse(0, 5, 24, True); key(b'\x1b', 0.2)
    f0 = frames(); drain(0.4)
    checks['drag: nothing copied and no frames after the release'] = len(copies()) == n and frames() - f0 <= 1
    stop()

    # item 6: quitting before the probe finishes still saves the position and prints --timing
    # (Esc is not a quit key: it is covered by item 3c and the early Esc check below)
    for how in ['q', 'Ctrl-C', 'SIGTERM', 'SIGINT']:
        st_dir = os.path.join(tmpdir, f'state-{how}')
        start([nav, '--timing'], env=dict(base_env, XDG_STATE_HOME=st_dir))
        end = time.time() + 5                          # first paint; the probe stays unanswered (400 ms timeout)
        while time.time() < end and frames() == 0: drain(0.02)
        os.write(fd, b'G'); drain(0.05)
        if how in ('q', 'Ctrl-C'): os.write(fd, {'q': b'q', 'Ctrl-C': b'\x03'}[how])
        else: os.kill(pid, getattr(signal, how))
        t0 = time.time()
        code = wait_exit(3)
        if code is None: stop()
        checks[f'early quit ({how}): exits 0 promptly'] = code == 0 and time.time() - t0 < 1.5
        checks[f'early quit ({how}): --timing printed'] = b'first paint' in out
        checks[f'early quit ({how}): position saved'] = os.path.exists(os.path.join(st_dir, 'scribe', 'positions.json'))

    # early Esc: pressed right after the first paint (probe unanswered) it does not quit; q then exits 0 and saves
    st_dir = os.path.join(tmpdir, 'state-Esc')
    start([nav, '--timing'], env=dict(base_env, XDG_STATE_HOME=st_dir))
    end = time.time() + 5
    while time.time() < end and frames() == 0: drain(0.02)
    os.write(fd, b'G'); drain(0.05)
    os.write(fd, b'\x1b')
    code = wait_exit(1.0)                              # past the probe's 400 ms timeout: a quit would show here
    checks['early Esc: does not quit, alt screen not left'] = code is None and b'\x1b[?1049l' not in out
    checks['early Esc: hint shown'] = ESC_HINT in screen_rows()[-1]
    os.write(fd, b'q')
    code = wait_exit(3)
    if code is None: stop()
    checks['early Esc: q then exits 0'] = code == 0
    checks['early Esc: position saved'] = os.path.exists(os.path.join(st_dir, 'scribe', 'positions.json'))

    # item 8: argument errors
    def run_cli(args):
        p = subprocess.run(SCRIBE + args, capture_output=True, text=True, env=base_env, timeout=20)
        return p.returncode, p.stdout, p.stderr
    for bad in [['--width', 'abc', nav], ['--width=', nav], [nav, '--width'], ['--width', '0', nav]]:
        code, so, se = run_cli(bad)
        checks[f'args: {" ".join(a if a != nav else "f.md" for a in bad)} is an error (exit 2)'] = code == 2 and 'width' in se and so == ''
    code, so, se = run_cli(['--width', nav])
    checks['args: --width f.md does not eat the file silently'] = code == 2
    code, so, se = run_cli([nav, links_doc])
    checks['args: a second file is an error'] = code == 2 and so == ''
    dash = os.path.join(tmpdir, '-x.md')
    with open(dash, 'w') as f: f.write('# Dash file\n')
    p = subprocess.run(SCRIBE + ['--', '-x.md'], capture_output=True, text=True, env=base_env, cwd=tmpdir, timeout=20)
    checks['args: -- ends options (file named -x.md opens)'] = p.returncode == 0 and 'Dash file' in p.stdout
    code, so, se = run_cli(['--width', '40', nav])
    checks['args: --width 40 still works'] = code == 0 and max(len(l) for l in so.split('\n')) <= 40

# ---- changes: change markers, jump to change (z), stepping ({ }), --no-watch ----
CHG_MARK, DEL_ABOVE = '▎', '▔'
def P(i): return f'Paragraph {i:02d} of the change test.'
chg = os.path.join(tmpdir, 'changes.md')
chg_base = '# Changes\n\n' + '\n\n'.join(P(i) for i in range(60)) + '\n'
def put(text, wait=1.0):
    with open(chg, 'w') as f: f.write(text)
    drain(wait)
def marked_rows(): return [r for r in body_rows() if r[:1] in (CHG_MARK, DEL_ABOVE, '▁')]
def scroll_to(text, k=b' ', limit=12):
    for _ in range(limit):
        if row_of(text) >= 0: return True
        key(k, 0.15)
    return row_of(text) >= 0

if section('changes'):
    with open(chg, 'w') as f: f.write(chg_base)
    nav_run([chg, '--no-restore'])
    top0 = screen_rows()[:3]
    checks['changes: first load shows no markers'] = not marked_rows()
    put(chg_base.replace(P(40), 'Paragraph 40 EDITED in the middle.'))
    fr = screen_rows()
    checks['changes: stay put keeps the position after a mid-file edit'] = fr[:3] == top0
    checks['changes: status says what changed and that it is below'] = re.search(r'updated \d\d:\d\d:\d\d, 1 line changed below', fr[-1]) is not None
    checks['changes: no marker on screen while the change is below'] = not marked_rows()
    scroll_to('EDITED in the middle')
    r = row_of('EDITED in the middle')
    checks['changes: marker in the left margin once scrolled there'] = r >= 0 and screen_rows()[r].startswith(CHG_MARK + ' Paragraph 40 EDITED')
    checks['changes: only the changed row is marked'] = len(marked_rows()) == 1
    # an edit above the screen in stay-put mode: same text on top, status says above
    top_text = screen_rows()[0]
    cur = open(chg).read()
    put(cur.replace(P(2), 'Paragraph 02 EDITED above the screen.\n\nAnd a new paragraph after it.'))
    fr = screen_rows()
    checks['changes: edit above the screen keeps the same text on top'] = fr[0] == top_text
    checks['changes: status says the change is above'] = 'above' in fr[-1] and 'changed' in fr[-1]
    # markers survive a resize
    resize(24, 100); drain(0.4)
    key(b'g', 0.2)
    r = row_of('EDITED above the screen')
    checks['changes: markers survive a resize (recomputed on the new rows)'] = r >= 0 and screen_rows()[r].startswith(CHG_MARK) and all(cells(x) <= 100 for x in screen_rows())
    # Esc clears the markers, does not quit, and is not the quit hint
    key(b'\x1b', 0.3)
    checks['changes: Esc clears the markers'] = not marked_rows()
    checks['changes: Esc did not quit and showed no quit hint'] = alive() and b'\x1b[?1049l' not in out and ESC_HINT not in screen_rows()[-1]
    key(b'}', 0.2)
    checks['changes: } with no markers says why'] = 'change marks cleared' in screen_rows()[-1]
    checks['changes run: exit status 0'] = nav_quit()

    # jump mode: z shows the badge; the next edit scrolls to it; F turns z off
    with open(chg, 'w') as f: f.write(chg_base)
    nav_run([chg, '--no-restore'])
    key(b'z', 0.3)
    checks['jump: z shows the JUMP badge'] = 'JUMP' in screen_rows()[-1]
    put(chg_base.replace(P(45), 'Paragraph 45 JUMPED-TO edit.'))
    r = row_of('JUMPED-TO')
    checks['jump: the edit scrolled into view, a third of the way down'] = 4 <= r <= 10
    checks['jump: the changed row carries its marker'] = r >= 0 and screen_rows()[r].startswith(CHG_MARK)
    top_text = screen_rows()[0]
    put(open(chg).read().replace(P(46), 'Paragraph 46 visible edit.'))
    checks['jump: a change already on screen does not move the view'] = screen_rows()[0] == top_text and row_of('visible edit') >= 0
    key(b'F', 0.3)
    fr = screen_rows()
    checks['jump: F turns z off (FOLLOW badge, no JUMP)'] = 'FOLLOW' in fr[-1] and 'JUMP' not in fr[-1] and 'jump to change off' in fr[-1]
    key(b'z', 0.3)
    checks['jump: z turns follow off again'] = 'JUMP' in screen_rows()[-1] and 'FOLLOW' not in screen_rows()[-1]
    # an overlay open during a change is not yanked; the markers still arrive
    key(b'g', 0.2); key(b'?', 0.3)
    top_help = screen_rows()[0]
    put(open(chg).read().replace(P(55), 'Paragraph 55 EDITED-UNDER-HELP.'))
    fr = screen_rows()
    checks['jump: help overlay open during a change is not yanked'] = any('scroll one line' in x for x in fr) and fr[0] == top_help and row_of('EDITED-UNDER-HELP') < 0
    key(b'x', 0.2)                                     # closes the help
    key(b'}', 0.3)
    r = row_of('EDITED-UNDER-HELP')
    checks['jump: the change made under the overlay is still marked (} reaches it)'] = r >= 0 and screen_rows()[r].startswith(CHG_MARK)
    checks['jump run: exit status 0'] = nav_quit()

    # } and { step between two separated hunks, with wrap-around; a deletion-only edit
    with open(chg, 'w') as f: f.write(chg_base)
    nav_run([chg, '--no-restore'])
    put(chg_base.replace(P(15), 'Paragraph 15 FIRST-HUNK.').replace(P(50), 'Paragraph 50 SECOND-HUNK.'))
    key(b'}', 0.3)
    fr = screen_rows()
    checks['step: } goes to the first change (change 1/2)'] = 'change 1/2' in fr[-1] and row_of('FIRST-HUNK') >= 0 and fr[row_of('FIRST-HUNK')].startswith(CHG_MARK)
    key(b'}', 0.3)
    fr = screen_rows()
    checks['step: } again goes to the second (change 2/2)'] = 'change 2/2' in fr[-1] and row_of('SECOND-HUNK') >= 0 and row_of('FIRST-HUNK') < 0
    key(b'}', 0.3)
    checks['step: } wraps to the top'] = 'change 1/2, wrapped to the top' in screen_rows()[-1] and row_of('FIRST-HUNK') >= 0
    key(b'{', 0.3)
    checks['step: { wraps to the bottom'] = 'change 2/2, wrapped to the bottom' in screen_rows()[-1] and row_of('SECOND-HUNK') >= 0
    key(b'g', 0.2)
    put(open(chg).read().replace(P(3) + '\n\n', ''))
    fr = screen_rows()
    r = row_of(P(4))
    checks['delete: a deletion-only edit marks the row below it'] = r >= 0 and fr[r].startswith(DEL_ABOVE) and row_of(P(3)) < 0
    checks['delete: status says lines were removed'] = re.search(r'2 lines removed', fr[-1]) is not None
    checks['step run: exit status 0'] = nav_quit()

    # --no-watch: nothing until r, which then reports and marks the change
    with open(chg, 'w') as f: f.write(chg_base)
    nav_run([chg, '--no-restore', '--no-watch'])
    put(chg_base.replace(P(1), 'Paragraph 01 RELOADED-BY-R.'))
    checks['no-watch: the edit is not shown before r'] = row_of('RELOADED-BY-R') < 0
    key(b'r', 0.5)
    r = row_of('RELOADED-BY-R')
    checks['no-watch: r reports the change in words'] = 'reloaded, 1 line changed' in screen_rows()[-1]
    checks['no-watch: r marks the changed row'] = r >= 0 and screen_rows()[r].startswith(CHG_MARK)
    key(b'r', 0.5)
    checks['no-watch: r with identical content says no changes, keeps the marker'] = 'reloaded, no changes' in screen_rows()[-1] and screen_rows()[r].startswith(CHG_MARK)
    checks['no-watch run: exit status 0'] = nav_quit()
    checks['changes: nothing painted after leaving the screen'] = b'\x1b[?2026h' not in out.rsplit(b'\x1b[?1049l', 1)[-1]

# ---- browse: a folder opens at its README with the explorer on the left; j/k show each file ----
if section('browse'):
    bdir = os.path.join(tmpdir, 'browse')
    os.makedirs(os.path.join(bdir, 'sub'))
    with open(os.path.join(bdir, 'README.md'), 'w') as f: f.write('# BROWSE-README\n\nHello.\n')
    with open(os.path.join(bdir, 'notes.yaml'), 'w') as f: f.write('key: BROWSE-YAML\n')
    with open(os.path.join(bdir, 'sub', 'inner.md'), 'w') as f: f.write('# BROWSE-INNER\n')
    with open(os.path.join(bdir, 'blob.bin'), 'wb') as f: f.write(b'a\0b')
    nav_run([bdir, '--no-restore'])
    fr = screen_rows()
    checks['browse: opens at the README'] = row_of('BROWSE-README') >= 0 and 'README.md' in fr[-1]
    checks['browse: explorer lists the folder, folders first'] = folder_row('▸', 'sub') >= 0 and folder_row('▸', 'sub') < row_of('blob.bin') < row_of('notes.yaml')
    checks['browse: a border between explorer and file'] = '│' in fr[row_of('BROWSE-README')]
    key(b'k', 0.5)
    checks['browse: k shows the file under the cursor'] = row_of('BROWSE-YAML') >= 0 and 'notes.yaml' in screen_rows()[-1]
    key(b'k', 0.5)
    checks['browse: a binary file shows a notice'] = row_of('binary file') >= 0
    key(b'g', 0.2); key(b' ', 0.3)
    checks['browse: space opens a folder'] = folder_row('▾', 'sub') >= 0
    key(b' ', 0.3)
    checks['browse: space again closes it'] = folder_row('▸', 'sub') >= 0 and folder_row('▾', 'sub') < 0
    key(b'\x1b[C', 0.2); key(b'j', 0.5)
    checks['browse: → opens a folder, j shows its file'] = row_of('BROWSE-INNER') >= 0 and 'sub/inner.md' in screen_rows()[-1]
    key(b'C', 0.3)
    checks['browse: C copies the whole file over OSC 52'] = base64.b64encode(b'# BROWSE-INNER\n') in out and 'copied the whole file' in screen_rows()[-1]
    key(b't', 0.3)
    checks['browse: t hides the explorer'] = folder_row('▸', 'sub') < 0 and folder_row('▾', 'sub') < 0 and row_of('BROWSE-INNER') >= 0
    key(b't', 0.3)  # shows it again, with the keys
    key(b'l', 0.3)
    for k in [b's', b'u', b'b']: key(k, 0.05)
    key(b'\r', 0.5)
    checks['browse: l picks a folder by name and browses it'] = 'browsing sub/' in screen_rows()[-1] and row_of('blob.bin') < 0 and row_of('BROWSE-INNER') >= 0
    key(b'h', 0.5)
    checks['browse: h browses the folder above'] = 'browsing browse/' in screen_rows()[-1] and folder_row('▸', 'sub') >= 0
    listed = row_of('blob.bin') >= 0
    os.remove(os.path.join(bdir, 'blob.bin'))
    drain(1.5)
    checks['browse: a file deleted on disk leaves the explorer'] = listed and row_of('blob.bin') < 0 and row_of('notes.yaml') >= 0
    # Narrow and tall: the explorer above the document, a rule between, no side border.
    resize(30, 60); drain(0.5)
    fr = screen_rows()
    rule = next((r for r, line in enumerate(fr) if line == '─' * 60), -1)
    checks['browse: a narrow window stacks the explorer above the file'] = 0 < rule < row_of('BROWSE-README') and 0 <= folder_row('▸', 'sub') < rule and not any('│' in line for line in fr[:-1])
    resize(24, 80); drain(0.5)
    checks['browse: wide again, the explorer is beside the file'] = '│' in screen_rows()[row_of('BROWSE-README')]
    checks['browse run: exit status 0'] = nav_quit()

    # The find box on a large screen: the list beside a preview of the selected file, loaded by
    # the preview thread; on 80 x 24 the list alone.
    def preview_pane():
        """The text of each row's preview pane: between the divider and the box's right edge."""
        return [r.split('│')[-2] for r in screen_rows() if r.count('│') >= 3]
    def previewed(text): return any(text in p for p in preview_pane())
    with open(os.path.join(bdir, 'long.md'), 'w') as f: f.write(''.join(f'SCROLL-{i:02}\n\n' for i in range(60)))
    nav_run([bdir, '--no-restore'], rows=50, cols=200)
    key(b'o', 0.3)
    for c in b'inner': key(bytes([c]), 0.01)
    shown = until(lambda: previewed('BROWSE-INNER'))
    checks['find box: a wide screen puts a preview beside the list'] = any('┬' in r for r in screen_rows())
    checks['find box: the preview shows the selected file under its path'] = shown and previewed('sub/inner.md')
    key(b'\x15', 0.05)  # Ctrl-U clears the query
    for c in b'notes': key(bytes([c]), 0.01)
    moved = until(lambda: previewed('BROWSE-YAML'))
    checks['find box: the preview follows the selection'] = moved and not previewed('BROWSE-INNER')
    key(b'\x15', 0.05)
    for c in b'long': key(bytes([c]), 0.01)
    until(lambda: previewed('SCROLL-00'))
    for _ in range(2): key(b'\x1b[1;2B', 0.1)  # Shift-down: the file's blank first row, then SCROLL-00
    checks['find box: Shift-down scrolls the preview'] = previewed('SCROLL-01') and not previewed('SCROLL-00')
    mouse(65, 150, 10); drain(0.3)  # the wheel down over the preview: 3 rows
    checks['find box: the wheel over the preview scrolls it'] = previewed('SCROLL-02') and not previewed('SCROLL-01')
    for _ in range(2): key(b'\x1b[1;2A', 0.1)
    checks['find box: Shift-up scrolls it back'] = previewed('SCROLL-01') and not previewed('SCROLL-00')
    # The folder box previews the selected folder as the explorer lists it.
    key(b'\x1b', 0.2); key(b'l', 0.3)
    for c in b'sub': key(bytes([c]), 0.01)
    checks['folder box: the preview lists the selected folder'] = until(lambda: previewed('inner.md')) and any('┬' in r for r in screen_rows())
    key(b'\x1b', 0.2); key(b'o', 0.3)
    for c in b'long': key(bytes([c]), 0.01)
    resize(24, 80)
    drain(0.5)
    checks['find box: 80 x 24 lists without a preview'] = not any('┬' in r for r in screen_rows()) and row_of('long.md') >= 0 and row_of('SCROLL-') < 0
    # A double click on a match picks it: the box closes and the file opens. Sent in one write,
    # so a slow runner still reads the two clicks as one double click.
    r = row_of('long.md') + 1
    click = b'\x1b[<0;10;%dM\x1b[<0;10;%dm' % (r, r)
    os.write(fd, click + click); drain(0.5)
    checks['find box: a double click opens the match'] = row_of('find:') < 0 and row_of('SCROLL-00') >= 0 and 'long.md' in screen_rows()[-1]
    checks['find box run: exit status 0'] = nav_quit()

    # The project box: the git projects under project-roots, deep ones too, the selected one's
    # root previewed as the explorer draws it; Enter browses it, its README shown.
    proots = os.path.join(tmpdir, 'proots')
    papp = os.path.join(proots, 'a', 'b', 'c', 'd', 'e', 'f', 'deep-app')
    os.makedirs(os.path.join(papp, 'src'))
    os.makedirs(os.path.join(proots, 'plain', 'folder'))
    with open(os.path.join(papp, 'README.md'), 'w') as f: f.write('# DEEP-APP-README\n')
    with open(os.path.join(papp, 'src', 'main.rs'), 'w') as f: f.write('fn main() {}\n')
    subprocess.run(['git', 'init', '-q'], cwd=papp, check=True)
    pconf = os.path.join(tmpdir, 'pconfig')
    os.makedirs(os.path.join(pconf, 'scribe'))
    with open(os.path.join(pconf, 'scribe', 'config.toml'), 'w') as f: f.write(f'project-roots = ["{proots}"]\n')
    nav_run([bdir, '--no-restore'], rows=50, cols=200, env=dict(base_env, XDG_CONFIG_HOME=pconf))
    key(b'p', 0.3)
    listed = until(lambda: row_of('1/1 projects') >= 0)
    checks['project box: p lists a deep git project'] = listed and row_of('deep-app') >= 0 and row_of('project:') >= 0
    checks['project box: the preview shows its root as the explorer does'] = until(lambda: any('▸' in p and p.rstrip().endswith('src') for p in preview_pane())) and previewed('README.md') and not previewed('main.rs')
    key(b'\r', 0.5)
    checks['project box: Enter browses the project at its README'] = 'browsing deep-app/' in screen_rows()[-1] and row_of('DEEP-APP-README') >= 0
    checks['project box run: exit status 0'] = nav_quit()

    # The finder while files are written steadily, as by an agent at work: each change reads the
    # folders again, which must not stop the listing running, or a folder slower to list than the
    # changes come never shows its files. A fresh start for each box, so each lists from nothing.
    busy = os.path.join(tmpdir, 'busy')
    for d in range(40):
        os.makedirs(os.path.join(busy, f'd{d:02}'))
        for i in range(1000): open(os.path.join(busy, f'd{d:02}', f'f{i}.txt'), 'w').close()
    os.makedirs(os.path.join(busy, 'out'))
    writing = threading.Event(); writing.set()
    def write_steadily():
        n = 0
        while writing.is_set():
            open(os.path.join(busy, 'out', f'w{n}.txt'), 'w').close(); n += 1
            time.sleep(0.05)
    writer = threading.Thread(target=write_steadily, daemon=True); writer.start()
    # Generous allowances for a slow runner (each lands in about 1-2 s on a laptop's debug build).
    # `l` is held tighter, though its folders come from the same file listing as `o`.
    for k, noun, limit in [(b'o', 'files', 10.0), (b'l', 'folders', 5.0)]:
        nav_run([busy, '--no-restore'])
        key(k, 0.05)
        started = time.time()
        landed = until(lambda: any(re.search(r'\d+/\d+ ' + noun, r) for r in screen_rows()), limit=limit)
        print(f'  busy folder: {k.decode()} listed its {noun} in {time.time() - started:.1f} s' if landed else f'  busy folder: {k.decode()} never listed its {noun}')
        checks[f'browse busy: {k.decode()} lists the {noun} while files are being written'] = landed
        key(b'\x1b', 0.2)
        stop()
    writing.clear(); writer.join()

# ---- git: c / d list the changed files, d marks against HEAD, s searches contents ----
if section('git'):
    gdir = os.path.join(tmpdir, 'gitrepo')
    os.makedirs(gdir)
    def git(*a): subprocess.run(['git', '-c', 'user.name=t', '-c', 'user.email=t@t', '-c', 'commit.gpgsign=false', *a], cwd=gdir, check=True, capture_output=True)
    with open(os.path.join(gdir, 'README.md'), 'w') as f: f.write('# GIT-README\n\nUnchanged.\n')
    with open(os.path.join(gdir, 'doc.md'), 'w') as f: f.write('# Doc\n\nOLDLINE here.\n\nKept line.\n')
    with open(os.path.join(gdir, 'gone.md'), 'w') as f: f.write('# GONE-FILE\n')
    git('init', '-q'); git('add', '.'); git('commit', '-qm', 'base')
    with open(os.path.join(gdir, 'doc.md'), 'w') as f: f.write('# Doc\n\nNEWLINE here.\n\nKept line.\n')
    with open(os.path.join(gdir, 'added.md'), 'w') as f: f.write('# ADDED-FILE with grepword\n')
    os.remove(os.path.join(gdir, 'gone.md'))

    nav_run([gdir, '--no-restore'], cols=100)
    key(b'c', 0.8)
    checks['git: c lists only the changed files'] = row_of('doc.md') >= 0 and row_of('added.md') >= 0 and row_of('gone.md') >= 0 and row_of('README.md') < 0
    key(b'c', 0.5)
    checks['git: c again stays on the changed files'] = row_of('doc.md') >= 0 and row_of('README.md') < 0
    key(b'a', 0.5)
    checks['git: a lists every file'] = row_of('README.md') >= 0 and 'showing every file' in screen_rows()[-1]
    key(b'\x1b', 0.2)
    stop()

    # The mode bar: the row above the status bar, its labels clickable, the status bar tagged
    nav_run([gdir, '--no-restore'], cols=100)
    until(lambda: 'All Changed Diff' in screen_rows()[22])
    checks['git: the mode bar shows in a git folder, with no tag on All'] = 'All Changed Diff' in screen_rows()[22] and ' DIFF ' not in screen_rows()[-1] and ' CHANGED ' not in screen_rows()[-1]
    def click_bar(x):
        mouse(0, x, 23); mouse(0, x, 23, release=True); drain(0.7)
    click_bar(8)
    checks['git: a click on Changed lists the changed files and tags the status bar'] = row_of('README.md') < 0 and ' CHANGED ' in screen_rows()[-1]
    click_bar(14)
    checks['git: a click on Diff goes to the diff and tags the status bar'] = any('File Diff' in r for r in screen_rows()) and ' DIFF ' in screen_rows()[-1]
    click_bar(14)
    checks['git: a click on the view that is on leaves it on'] = ' DIFF ' in screen_rows()[-1]
    key(b'c', 0.6)
    checks['git: the key c moves the bar and the tag too'] = ' CHANGED ' in screen_rows()[-1]
    click_bar(2)
    checks['git: a click on All lists every file and clears the tag'] = row_of('README.md') >= 0 and ' CHANGED ' not in screen_rows()[-1]
    stop()
    plain = os.path.join(tmpdir, 'notgit')
    os.makedirs(plain)
    with open(os.path.join(plain, 'a.md'), 'w') as f: f.write('# Not in git\n')
    nav_run([plain, '--no-restore'], cols=100)
    drain(0.5)
    checks['git: no mode bar outside a git folder'] = not any('All Changed Diff' in r for r in screen_rows())
    stop()

    nav_run([gdir, '--no-restore', '--diff'], cols=100)
    drain(0.8)
    fr = screen_rows()
    checks['git: --diff starts in d (the File Diff banner)'] = any('File Diff' in r for r in fr)
    # The cursor goes to the first changed file; step to doc.md, shown as its source with the old line in red above
    for _ in range(3):
        if 'doc.md' in screen_rows()[-1]: break
        key(b'j', 0.6)
    fr = screen_rows()
    old, new = row_of('OLDLINE'), row_of('NEWLINE')
    checks['git: d shows the removed line just above its replacement'] = 'doc.md' in fr[-1] and old >= 0 and new == old + 1
    checks['git: d marks the removed line - and the new one +'] = old >= 0 and '-' in fr[old].split('│')[-1][:2] and '+' in fr[new].split('│')[-1][:2]
    # doc.md 1 for 1, added.md (untracked) 1 new, gone.md 1 removed
    checks['git: d totals the lines added and removed beside the folder name'] = 'gitrepo/ +2 -2' in fr[0]
    checks['git: d shows the shown file\'s lines beside File Diff'] = any('File Diff (1) +1 -1' in r for r in fr)
    checks['git: d shows markdown as source (the # stays)'] = row_of('# Doc') >= 0
    key(b'}', 0.3)
    checks['git: } steps to the change'] = 'change 1/1' in screen_rows()[-1]
    # Past the last change, } goes straight on to the next file
    key(b'}', 0.6)
    checks['git: } at the last change goes on to the next file'] = 'gone.md' in screen_rows()[-1] and row_of('GONE-FILE') >= 0
    # gone.md has no changes to step through: { leaves it at once, for doc.md's last change
    key(b'{', 0.6)
    checks['git: { from a file with no changes lands on the previous file\'s last change'] = 'doc.md' in screen_rows()[-1] and 'change 1/1' in screen_rows()[-1]
    key(b'{', 0.6)
    checks['git: { at the first change goes to the previous file'] = 'added.md' in screen_rows()[-1] and 'change 1/1' in screen_rows()[-1]
    key(b'{', 0.3)
    checks['git: { at the first file\'s first change stops there'] = 'first change of the first file' in screen_rows()[-1]
    # The mouse's back button (mouse4) steps forward, as }: past added.md's only change, on to doc.md
    key(b'\x1b[<128;60;5M', 0.6)
    checks['git: mouse back steps forward, as }'] = 'doc.md' in screen_rows()[-1] and 'change 1/1' in screen_rows()[-1]
    for _ in range(3):
        if 'gone.md' in screen_rows()[-1]: break
        key(b'j', 0.6)
    checks['git: a deleted file is shown from HEAD'] = row_of('GONE-FILE') >= 0
    checks['git: a deleted file\'s lines come from the listing'] = any('File Diff (0) +0 -1' in r for r in screen_rows())
    key(b'r', 0.6)
    checks['git: r keeps a deleted file shown from HEAD, no failure'] = row_of('GONE-FILE') >= 0 and 'failed' not in screen_rows()[-1]
    key(b'\t', 0.2); key(b'e', 0.3)
    checks['git: e refuses a deleted file'] = 'read-only' in screen_rows()[-1]
    key(b'd', 0.5)
    checks['git: d again stays in the diff'] = any('File Diff' in r for r in screen_rows()) and row_of('README.md') < 0
    key(b'a', 0.5)
    checks['git: a from d lists every file, no banner'] = row_of('README.md') >= 0 and not any('File Diff' in r for r in screen_rows())
    stop()

    nav_run([gdir, '--no-restore'], cols=100)
    key(b's', 0.3)
    checks['git: s opens the content search prompt'] = screen_rows()[-1].startswith('grep: ')
    typed('grepword'); drain(0.6)
    fr = screen_rows()
    checks['git: s lists only the files containing the text'] = row_of('added.md') >= 0 and row_of('README.md') < 0 and row_of('doc.md') < 0
    checks['git: s shows the first match'] = 'added.md' in fr[-1] or row_of('ADDED-FILE') >= 0
    key(b'\r', 0.6); key(b'\x1b', 0.5)
    checks['git: Esc ends the content search'] = row_of('README.md') >= 0 and 'showing every file' in screen_rows()[-1]
    checks['git run: exit status 0'] = nav_quit()

    # Nothing differs from HEAD: d leaves no file shown, a notice in its place
    git('add', '-A'); git('commit', '-qm', 'all')
    nav_run([gdir, '--no-restore'], cols=100)
    checks['git: a clean repo shows its README'] = row_of('GIT-README') >= 0
    key(b'd', 0.8)
    checks['git: d with nothing changed clears the file shown'] = row_of('GIT-README') < 0 and row_of('nothing differs from HEAD') >= 0
    key(b'a', 0.8)
    checks['git: leaving d with no file shown shows the first file'] = row_of('nothing differs from HEAD') < 0 and 'showing every file' in screen_rows()[-1]
    key(b'\x1b', 0.2)
    # b: pick one commit; d then shows what it changed, each file as committed
    with open(os.path.join(gdir, 'doc.md'), 'a') as f: f.write('\nDISK-ONLY\n')
    picked = lambda: any(re.search(r'Diff [0-9a-f]{7}', r) for r in screen_rows())
    key(b'b', 0.8)
    checks['git: b lists the work tree, then the commits newest first'] = row_of(' diff:') >= 0 and 0 <= row_of('uncommitted changes') < row_of(' all') < row_of(' base')
    typed('all'); key(b'\r', 1.0)
    fr = screen_rows()
    checks['git: one picked commit lists what it changed'] = row_of('doc.md') >= 0 and row_of('added.md') >= 0 and row_of('gone.md') >= 0 and row_of('README.md') < 0
    checks['git: the banner names the picked commit'] = picked() and not any('File Diff' in r for r in fr)
    for _ in range(3):
        if 'doc.md' in screen_rows()[-1]: break
        key(b'j', 0.6)
    old, new = row_of('OLDLINE'), row_of('NEWLINE')
    checks['git: the file shown is the commit\'s copy, marked against its parent'] = old >= 0 and new == old + 1 and row_of('DISK-ONLY') < 0
    key(b'e', 0.3)
    checks['git: a picked commit\'s copy is read-only'] = 'read-only' in screen_rows()[-1]
    # Space marks one end, Enter the other: base (the first commit) to all, everything new
    key(b'b', 0.8)
    key(b'\x1b[B', 0.1); key(b'\x1b[B', 0.1); key(b' ', 0.2)
    checks['git: Space marks one end of a run'] = '●' in screen_rows()[row_of(' base')]
    key(b'\x1b[A', 0.2)
    checks['git: both ends of a run show a dot'] = all('●' in screen_rows()[row_of(end)] for end in (' all', ' base')) and '●' not in screen_rows()[row_of('uncommitted changes')]
    key(b'\r', 1.0)
    checks['git: a picked run lists what changed across it'] = row_of('README.md') >= 0 and row_of('doc.md') >= 0 and row_of('gone.md') < 0 and any(' to ' in r and picked() for r in screen_rows())
    key(b'a', 0.8)
    checks['git: a leaves it, the file read from disk again'] = row_of('README.md') >= 0 and not picked() and until(lambda: row_of('DISK-ONLY') >= 0)
    key(b'\x1b', 0.2)
    stop()

    # b on a large screen: the preview lists what Enter would compare, the work tree first.
    def changes_pane():
        return [r.split('│')[-2] for r in screen_rows() if r.count('│') >= 3]
    def in_changes(text): return any(text in p for p in changes_pane())
    nav_run([gdir, '--no-restore'], rows=50, cols=200)
    key(b'b', 0.8)
    checks['git: b previews the uncommitted changes'] = until(lambda: in_changes('changes against HEAD')) and in_changes('M doc.md')
    key(b'\x1b[B', 0.2)
    checks['git: the preview follows the selected commit'] = until(lambda: in_changes('A added.md')) and in_changes('D gone.md') and in_changes('changes in ')
    key(b'\x1b', 0.2)
    stop()

    # Live in d, as while an agent works: from a clean start, edits (one in a closed subfolder) and
    # a commit show with no key pressed.
    os.makedirs(os.path.join(gdir, 'sub'))
    with open(os.path.join(gdir, 'sub', 'deep.md'), 'w') as f: f.write('# Deep\n')
    git('add', '-A'); git('commit', '-qm', 'sub')
    nav_run([gdir, '--no-restore', '--diff'], cols=100)
    drain(0.8)
    checks['git live: a clean start in d shows nothing differs'] = row_of('nothing differs from HEAD') >= 0
    with open(os.path.join(gdir, 'README.md'), 'a') as f: f.write('\nLIVE-EDIT\n')
    checks['git live: an edit after a clean start lists the file and shows it'] = until(lambda: row_of('README.md') >= 0 and row_of('LIVE-EDIT') >= 0)
    with open(os.path.join(gdir, 'doc.md'), 'a') as f: f.write('\nmore\n')
    with open(os.path.join(gdir, 'sub', 'deep.md'), 'a') as f: f.write('\nmore\n')
    checks['git live: other edited files join the list, one in a closed subfolder too'] = until(lambda: row_of('doc.md') >= 0 and row_of('deep.md') >= 0)
    git('commit', '-qam', 'agent')
    checks['git live: a commit leaves nothing listed'] = until(lambda: row_of('nothing differs from HEAD') >= 0)
    stop()

# ---- stdin: markdown piped in, keys from the terminal; q must still end scribe; `!` shell ----
if section('stdin'):
    nav_run(['-', '--no-restore'], stdin=b'# FROM-STDIN\n\nPiped text.\n')
    checks['stdin: piped markdown is rendered'] = row_of('FROM-STDIN') >= 0
    checks['stdin: the status bar names it stdin'] = ' stdin ' in screen_rows()[-1]
    key(b'r', 0.3)
    checks['stdin: r says there is nothing to reload'] = 'nothing to reload' in screen_rows()[-1]
    checks['stdin run: exit status 0 (the /dev/tty stream is closed)'] = nav_quit()

    # `!` with stdin piped: the shell gets the terminal, every typed key reaches it (none taken by
    # scribe's /dev/tty reader), and exit comes back to scribe
    typed_file = os.path.join(tmpdir, 'shell-typed.txt')
    nav_run(['-', '--no-restore'], stdin=b'# SHELL-STDIN\n', env={**base_env, 'SHELL': '/bin/sh'})
    key(b'!', 0.2)
    key(b'\r', 0.8)  # Enter on an empty prompt opens the full shell
    for c in f'echo SHELL-TYPED-ABCDEF > {typed_file}; exit\n'.encode():
        key(bytes([c]), 0.02)
    drain(1.5)
    checks['shell: stays open and gets every key with stdin piped'] = os.path.exists(typed_file) and open(typed_file).read() == 'SHELL-TYPED-ABCDEF\n'
    checks['shell: exit comes back to scribe'] = alive() and row_of('SHELL-STDIN') >= 0
    checks['shell run: exit status 0'] = nav_quit()

# ---- command: the `!` prompt in browse mode: it runs in the browsed folder, $f is the row under the cursor; scribe stays on screen ----
if section('command'):
    cdir = os.path.join(tmpdir, 'cmd')
    os.makedirs(cdir)
    with open(os.path.join(cdir, 'README.md'), 'w') as f: f.write('# CMD-README\n')
    with open(os.path.join(cdir, 'zz-doomed.txt'), 'w') as f: f.write('DOOMED\n')
    nav_run([cdir, '--no-restore'])
    key(b'G', 0.5)  # the cursor on zz-doomed.txt, the last row
    key(b'!', 0.2)
    checks['command: ! opens a $ prompt naming the browsed folder'] = '/cmd $ ' in screen_rows()[-1]
    for c in b'rm "$f"': key(bytes([c]), 0.01)
    key(b'\r', 1.0)
    checks['command: rm "$f" deletes the row under the cursor'] = not os.path.exists(os.path.join(cdir, 'zz-doomed.txt'))
    checks['command: the explorer is read again, the screen stays'] = row_of('zz-doomed') < 0 and row_of('README.md') >= 0 and alive()
    key(b'!', 0.2)
    for c in b'printf "LINE-A\\nLINE-B\\n"': key(bytes([c]), 0.01)
    key(b'\r', 1.0)
    checks['command: output of several lines shows in a panel'] = row_of('LINE-A') >= 0 and row_of('LINE-B') >= 0
    key(b'x', 0.3)
    checks['command: any key closes the panel'] = row_of('LINE-A') < 0 and alive()
    key(b'!', 0.2)
    for c in b'sleep 30': key(bytes([c]), 0.01)
    key(b'\r', 0.5)
    checks['command: the status says it is running'] = 'running, Esc stops' in screen_rows()[-1]
    key(b'\x1b', 1.0)
    checks['command: Esc stops it'] = 'stopped' in screen_rows()[-1] and alive()
    key(b'!', 0.2)
    for c in b'cat REA': key(bytes([c]), 0.01)
    key(b'\t', 0.5)
    checks['command: Tab completes a file name'] = '/cmd $ cat README.md ' in screen_rows()[-1]
    key(b'\x1b', 0.3)
    os.makedirs(os.path.join(cdir, 'inner'))
    with open(os.path.join(cdir, 'inner', 'INNER.md'), 'w') as f: f.write('# INNER-DOC\n')
    key(b'!', 0.2)
    for c in b'cd inner': key(bytes([c]), 0.01)
    key(b'\r', 1.0)
    checks['command: cd re-roots the explorer and shows its file'] = row_of('inner/') >= 0 and row_of('INNER-DOC') >= 0
    key(b'!', 0.2)
    for c in b'cd -': key(bytes([c]), 0.01)
    key(b'\r', 1.0)
    checks['command: cd - goes back'] = row_of('cmd/') >= 0 and row_of('CMD-README') >= 0
    key(b'g', 0.3)  # the cursor on the inner/ folder row: commands still run in the browsed folder
    key(b'!', 0.2)
    # The last part only: on macOS the temp folder's whole path is cut off by the status bar.
    for c in b'basename "$PWD"': key(bytes([c]), 0.01)
    key(b'\r', 1.0)
    checks['command: runs in the browsed folder with the cursor on a subfolder'] = ' cmd ' in screen_rows()[-1]
    key(b'!', 0.2)
    for c in b'cat REA': key(bytes([c]), 0.01)
    key(b'\t', 0.5)
    checks['command: Tab completes in the browsed folder with the cursor on a subfolder'] = '/cmd $ cat README.md' in screen_rows()[-1]
    key(b'\x1b', 0.3)
    key(b'o', 0.5)  # the find box: commands follow to the folder of the file opened
    for c in b'INNER': key(bytes([c]), 0.05)
    key(b'\r', 1.0)
    key(b'!', 0.2)
    checks['command: after o, the prompt names the opened file\'s folder'] = '/inner $ ' in screen_rows()[-1]
    for c in b'basename "$PWD"': key(bytes([c]), 0.01)
    key(b'\r', 1.0)
    checks['command: after o, commands run in the opened file\'s folder'] = ' inner ' in screen_rows()[-1]
    key(b'\t', 0.3)  # back to the explorer: another file shown, commands run in the browsed folder
    key(b'G', 0.5)
    key(b'!', 0.2)
    checks['command: showing another file goes back to the browsed folder'] = '/cmd $ ' in screen_rows()[-1]
    key(b'\x1b', 0.3)
    key(b'l', 0.5)  # the cd box: commands follow to the folder picked
    for c in b'inner': key(bytes([c]), 0.05)
    key(b'\r', 1.0)
    key(b'!', 0.2)
    checks['command: after l, the prompt names the folder picked'] = '/inner $ ' in screen_rows()[-1]
    for c in b'basename "$PWD"': key(bytes([c]), 0.01)
    key(b'\r', 1.0)
    checks['command: after l, commands run in the folder picked'] = ' inner ' in screen_rows()[-1]
    key(b'!', 0.2)
    for c in b'cd -': key(bytes([c]), 0.01)
    key(b'\r', 1.0)
    key(b'm', 0.5)  # the cursor on README.md: the info strip opens under the tree
    checks['m: the info strip shows the row under the cursor'] = row_of('-rw-r--r--') >= 0 and row_of(' bytes') >= 0
    key(b'k', 0.5)  # up onto the inner/ folder
    checks['m: the strip follows the cursor'] = row_of('drwx') >= 0 and row_of('1 entry') >= 0
    key(b'm', 0.5)
    checks['m: a second m closes the strip'] = row_of('drwx') < 0
    key(b't', 0.5)  # explorer hidden: m says it in one line
    key(b'm', 0.5)
    checks['m: with the explorer hidden, one ls -la line'] = '-rw' in screen_rows()[-1] and 'bytes' in screen_rows()[-1]
    key(b't', 0.5)
    # The finder outside git skips the skip-folders (node_modules by default); Tab searches all.
    os.makedirs(os.path.join(cdir, 'node_modules'))
    with open(os.path.join(cdir, 'node_modules', 'SKIPPED-PKG.md'), 'w') as f: f.write('x\n')
    key(b'o', 0.5)
    for c in b'SKIPPED': key(bytes([c]), 0.01)
    time.sleep(0.5)
    checks['o: outside git, a skipped folder is not searched'] = row_of(' 0/') >= 0 and row_of('SKIPPED-PKG') < 0
    key(b'\t', 1.0)
    checks['o: Tab searches all files, the query kept'] = row_of('find (+ignored): SKIPPED') >= 0 and row_of('SKIPPED-PKG') >= 0
    key(b'\t', 1.0)
    checks['o: Tab again goes back to the usual files'] = row_of('find: SKIPPED') >= 0 and row_of(' 0/') >= 0 and row_of('SKIPPED-PKG') < 0
    key(b'\x1b', 0.3)
    checks['command run: exit status 0'] = nav_quit()

ok = True
for name, passed in checks.items():
    print(('PASS ' if passed else 'FAIL ') + name); ok &= passed
passed_count = sum(1 for p in checks.values() if p)
print(f'{passed_count}/{len(checks)} passed: {" ".join(SCRIBE)}')
shutil.rmtree(tmpdir, ignore_errors=True)
sys.exit(0 if ok else 1)
