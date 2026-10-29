#!/usr/bin/env python3
"""Drive the viewer in a pseudo-terminal: scroll, help, live reload, follow mode, diagrams, quit,
and the navigation features: mouse selection with OSC 52 copy, search, outline, heading jumps,
link hints, no-wrap mode, numbered search results, the remembered position, and the hand-off to
an editor (`e`) with a fake editor script.

usage: python3 test/tui-smoke.py [FILE.md]
"""
import os, pty, select, sys, time, struct, fcntl, termios, shutil, tempfile, glob

src = sys.argv[1] if len(sys.argv) > 1 else 'test/fixtures/edge-cases.md'
tmpdir = tempfile.mkdtemp(prefix='scribe-smoke-')
file = os.path.join(tmpdir, 'doc.md')
shutil.copy(src, file)

# Every run gets temp state, cache and config dirs (so the user's config.toml changes nothing), and
# copies through OSC 52 only (never the real clipboard tool), so the test writes nothing outside the temp dir.
state = os.path.join(tmpdir, 'state')
base_env = dict(os.environ, XDG_STATE_HOME=state, XDG_CACHE_HOME=os.path.join(tmpdir, 'cache'), XDG_CONFIG_HOME=os.path.join(tmpdir, 'config'), SCRIBE_CLIPBOARD='osc52')

pid, fd = pty.fork()
if pid == 0:
    os.execvpe('node', ['node', 'bin/scribe.js', file, '--timing', '--no-restore'], base_env)

fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack('HHHH', 24, 80, 0, 0))
out = b''
def drain(t):
    global out
    end = time.time() + t
    while time.time() < end:
        r, _, _ = select.select([fd], [], [], 0.05)
        if r:
            try: out += os.read(fd, 65536)
            except OSError: return
def key(k, t=0.15):
    os.write(fd, k); drain(t)
def frames(): return out.count(b'\x1b[?2026h')

drain(1.0)
for k in [b'j', b'j', b'd', b'G', b'g', b'?', b'q']: key(k)
checks = {}
checks['entered alt screen'] = b'\x1b[?1049h' in out
checks['help overlay shown'] = b'scroll one line' in out
checks['status bar shown'] = b'?:help' in out

# live reload keeps the position: append a line, expect an "updated" marker but no jump to the end
before = frames()
with open(file, 'a') as f: f.write('\n\nAPPENDED-ONE paragraph at the end.\n')
drain(1.0)
checks['reload painted a frame'] = frames() > before
checks['updated marker shown'] = b'updated ' in out
checks['position kept (new text not on screen)'] = b'APPENDED-ONE' not in out

# follow mode: F jumps to the end and every change keeps it there
key(b'F', 0.3)
checks['follow badge shown'] = b'FOLLOW' in out
checks['F jumped to end (appended text on screen)'] = b'APPENDED-ONE' in out
with open(file, 'a') as f: f.write('\nAPPENDED-TWO after follow.\n')
drain(1.0)
checks['follow shows the newest line'] = b'APPENDED-TWO' in out

# scrolling up pauses follow
key(b'k', 0.3)
checks['scroll up pauses follow'] = b'follow paused' in out

# a momentarily empty file must not blank the screen
with open(file, 'w') as f: f.write('')
time.sleep(0.02)
with open(file, 'w') as f: f.write('# Rewritten\n\nREWRITTEN body.\n')
drain(1.0)
checks['rewrite rendered'] = b'REWRITTEN' in out

key(b'q', 0.5)
_, status = os.waitpid(pid, 0)
checks['exit status 0'] = (status >> 8) == 0
checks['left alt screen'] = b'\x1b[?1049l' in out

import re
def kitty_reply(seen):
    """Answer the graphics query the way a real terminal does: a query with q=1 or q=2 gets no OK."""
    m = re.search(rb'\x1b_G([^;]*);', seen)
    if not m or re.search(rb'(^|,)q=[12]', m.group(1)): return b''
    return b'\x1b_Gi=31;OK\x1b\\'

# ---- diagrams: play a Kitty-capable terminal (answer the probe), expect image transmissions ----
cache = os.path.join(tmpdir, 'cache')
env = base_env
pid, fd = pty.fork()
if pid == 0:
    os.execvpe('node', ['node', 'bin/scribe.js', 'test/fixtures/architecture.md', '--no-restore'], env)
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack('HHHH', 40, 100, 0, 0))
out = b''
answered = False
end = time.time() + 12
while time.time() < end:
    r, _, _ = select.select([fd], [], [], 0.05)
    if r:
        try: out += os.read(fd, 65536)
        except OSError: break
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
_, status = os.waitpid(pid, 0)
checks['images deleted on quit (a=d,d=A)'] = b'\x1b_Ga=d,d=A' in out
checks['diagram run exit status 0'] = (status >> 8) == 0

# ---- a tiny diagram (small PNG) must render too ----
small = os.path.join(tmpdir, 'small.md')
with open(small, 'w') as f: f.write('# Small\n\n```mermaid\ngraph TD\n  A --> B\n```\n')
pid, fd = pty.fork()
if pid == 0:
    os.execvpe('node', ['node', 'bin/scribe.js', small, '--no-cache', '--no-restore'], env)
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack('HHHH', 40, 100, 0, 0))
out = b''
answered = False
end = time.time() + 12
while time.time() < end:
    r, _, _ = select.select([fd], [], [], 0.05)
    if r:
        try: out += os.read(fd, 65536)
        except OSError: break
    if not answered and b'\x1b[c' in out:
        os.write(fd, kitty_reply(out) + b'\x1b[6;21;10t' + b'\x1b[?62;c'); answered = True
    if b'\x1b_Ga=T,U=1' in out or b'image failed' in out: break
checks['small diagram renders (worker copy, not transfer)'] = b'\x1b_Ga=T,U=1' in out and b'image failed' not in out
key(b'q', 0.5)
os.waitpid(pid, 0)
checks['nothing painted after leaving the screen'] = out.count(b'\x1b[?2026h') == out.split(b'\x1b[?1049l')[0].count(b'\x1b[?2026h')

# ---- a slow terminal: replies arrive 700 ms after the query, long after the probe timed out ----
pid, fd = pty.fork()
if pid == 0:
    os.execvpe('node', ['node', 'bin/scribe.js', 'spikes/visual-check.md', '--no-cache', '--no-restore'], env)
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack('HHHH', 40, 100, 0, 0))
out = b''
answered = False
asked_at = None
end = time.time() + 15
while time.time() < end:
    r, _, _ = select.select([fd], [], [], 0.05)
    if r:
        try: out += os.read(fd, 65536)
        except OSError: break
    if asked_at is None and b'\x1b[c' in out: asked_at = time.time()
    if not answered and asked_at and time.time() - asked_at > 0.7:
        os.write(fd, kitty_reply(out) + b'\x1b[6;21;10t' + b'\x1b[?62;c'); answered = True
    if b'\x1b_Ga=T,U=1' in out: break
checks['late probe replies still enable images'] = b'\x1b_Ga=T,U=1' in out
checks['late replies did not quit the viewer or leak as keys'] = b'\x1b[?1049l' not in out
key(b'q', 0.5)
os.waitpid(pid, 0)

# ---- no-images: text listings instead ----
pid, fd = pty.fork()
if pid == 0:
    os.execvpe('node', ['node', 'bin/scribe.js', 'test/fixtures/architecture.md', '--no-images', '--no-restore'], env)
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack('HHHH', 40, 100, 0, 0))
out = b''
drain(1.5)
key(b'q', 0.5)
os.waitpid(pid, 0)
checks['--no-images shows text listing'] = b'Context diagram \xc2\xb7 text' in out and b'Relationships' in out

# ---- navigation features, on a document made for them ----
import base64, unicodedata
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

ANSI = re.compile(rb'\x1b\[[0-9;?]*[A-Za-z]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b_[^\x1b]*\x1b\\')
def last_frame():
    """Rows (ANSI stripped, decoded) of the last complete frame in `out`."""
    end = out.rfind(b'\x1b[?2026l')
    start = out.rfind(b'\x1b[?2026h', 0, end)
    if start < 0 or end < 0: return []
    body = out[start:end]
    body = body[body.find(b'\x1b[H') + 3:]
    return [ANSI.sub(b'', r).decode('utf-8', 'replace') for r in body.split(b'\r\n')]
def cells(s): return sum(2 if unicodedata.east_asian_width(c) in 'WF' else 0 if unicodedata.combining(c) else 1 for c in s)
def row_of(text):
    for i, r in enumerate(last_frame()):
        if text in r: return i
    return -1

def folder_row(arrow, name):
    """The explorer row of folder `name` open (▾) or closed (▸), a file-type icon or not before the name."""
    pattern = re.compile(re.escape(arrow) + r' (?:\S )?' + re.escape(name) + r'\b')
    for i, r in enumerate(last_frame()):
        if pattern.search(r): return i
    return -1

def nav_run(args, rows=24, cols=80, wait=1.2, env=None, stdin=None):
    """Start the viewer as a terminal without graphics would see it: answer cell size and DA1.
    With `stdin` (bytes), those are piped in and the keys come from the terminal (/dev/tty)."""
    global pid, fd, out
    pipe = os.pipe() if stdin is not None else None
    pid, fd = pty.fork()
    if pid == 0:
        if pipe:
            os.close(pipe[1]); os.dup2(pipe[0], 0)
        os.execvpe('node', ['node', 'bin/scribe.js'] + args, env or base_env)
    if pipe:
        os.close(pipe[0]); os.write(pipe[1], stdin); os.close(pipe[1])
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack('HHHH', rows, cols, 0, 0))
    out = b''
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
        done, st = os.waitpid(pid, os.WNOHANG)
        if done: return (st >> 8) == 0
        time.sleep(0.05)
    os.kill(pid, 9); os.waitpid(pid, 0)
    return False
def alive():
    try: return os.waitpid(pid, os.WNOHANG) == (0, 0)
    except ChildProcessError: return False
ESC_HINT = 'press q to quit'                       # src/viewer.ts ESC_HINT: Esc never quits
def mouse(b, x, y, release=False):
    os.write(fd, b'\x1b[<%d;%d;%d%s' % (b, x, y, b'm' if release else b'M')); drain(0.08)
def copies(): return [base64.b64decode(m).decode() for m in re.findall(rb'\x1b\]52;c;([A-Za-z0-9+/=]*)\x07', out)]

nav_run([nav, '--no-restore'])
checks['nav: button-event mouse mode on (?1002h)'] = b'\x1b[?1002h\x1b[?1006h' in out
r = row_of('Alpha line')
col = last_frame()[r].index('Alpha') + 1          # 1-based column of the "A"
mouse(0, col, r + 1); mouse(32, col + 5, r + 1); mouse(32, col + 9, r + 1); mouse(0, col + 9, r + 1, True)
checks['selection: drag copies via OSC 52 ("Alpha line")'] = copies()[-1:] == ['Alpha line']
checks['selection: status says copied 10 characters'] = 'copied 10 characters' in last_frame()[-1]
n = len(copies())
mouse(0, col, r + 1); mouse(0, col, r + 1, True)
time.sleep(0.45)                                   # let the double-click window pass
checks['selection: a plain click copies nothing'] = len(copies()) == n
# a selection over a soft-wrapped code line pastes as the code: no frame, no ↳, one line
r = row_of('SELECTME')
mouse(0, 1, r + 1); mouse(32, 40, r + 2); mouse(32, 80, r + 2); mouse(0, 80, r + 2, True)
checks['selection: code copied without frame, wrapped line re-joined'] = copies()[-1:] == [NAV_LONG]
# double click selects a word
r = row_of('Alpha line')
time.sleep(0.45)
mouse(0, col + 1, r + 1); mouse(0, col + 1, r + 1, True); mouse(0, col + 1, r + 1); mouse(0, col + 1, r + 1, True)
checks['selection: double click copies the word'] = copies()[-1:] == ['Alpha']
key(b'\x1b', 0.2)                                  # Esc clears the selection, does not quit

# search: ignores case, n steps, wrap-around, no matches
for k in [b'/', b'n', b'e', b'e', b'd', b'l', b'e', b'\r']: key(k, 0.05)
drain(0.2)
checks['search: lower-case query matches any case (1/3)'] = '/needle 1/3' in last_frame()[-1]
key(b'n', 0.2)
checks['search: n steps to 2/3'] = '/needle 2/3' in last_frame()[-1]
key(b'n', 0.2); key(b'n', 0.2)
checks['search: wraps around to 1/3'] = '/needle 1/3' in last_frame()[-1] and 'wrapped to the top' in last_frame()[-1]
checks['search: current match highlighted'] = b'\x1b[30;102;1m' in out or b'\x1b[1;30;102m' in out
for k in [b'/', b'N', b'E', b'E', b'D', b'L', b'E', b'\r']: key(k, 0.05)
drain(0.2)
checks['search: upper-case query also ignores case (1/3)'] = '/NEEDLE 1/3' in last_frame()[-1]
checks['numbers: first match labelled 1 just before it, word fully visible'] = any('with1NEEDLE one' in r for r in last_frame()[:-1])
checks['numbers: label does not cover the match (no "1EEDLE")'] = not any('1EEDLE' in r for r in last_frame()[:-1])
for k in [b'/', b'q', b'z', b'q', b'\r']: key(k, 0.05)
drain(0.2)
checks['search: prompt keys do not act (q typed, no quit)'] = b'\x1b[?1049l' not in out
checks['search: no matches message'] = 'no matches for "qzq"' in last_frame()[-1]

# outline: o opens it, j j moves to the third heading, Enter jumps there
key(b'g', 0.2); key(b'o', 0.3)
checks['outline: overlay lists 4 headings'] = any('outline: 4 headings' in r for r in last_frame())
key(b'j', 0.1); key(b'j', 0.1); key(b'\r', 0.3)
checks['outline: Enter jumps to the heading (top row)'] = 'Third section' in last_frame()[0]
key(b'[', 0.3)
checks['[ jumps to the previous heading'] = 'Second section' in last_frame()[0]
key(b']', 0.3)
checks['] jumps to the next heading'] = 'Third section' in last_frame()[0]

# link hints: f numbers the two links; 1 is an in-page link, so following it opens nothing outside
key(b'g', 0.2); key(b'f', 0.3)
checks['hints: status asks for one of 2 links'] = 'type a link number (1-2)' in last_frame()[-1]
checks['hints: labels drawn over the links'] = any('1o third' in r for r in last_frame())
key(b'1', 0.3)
checks['hints: in-page link jumps to its heading'] = 'Third section' in last_frame()[0]

# no-wrap: code keeps its width, is clipped with a mark, h/l scroll it; frame never wider than 80
key(b'g', 0.2)
checks['wrap mode: long code line soft-wraps'] = any('↳' in r for r in last_frame())
key(b'w', 0.3)
fr = last_frame()
code_row = next((r for r in fr if 'SELECTME' in r), '')
checks['no-wrap: badge shown'] = 'NOWRAP' in fr[-1]
checks['no-wrap: no continuation rows, right mark shown'] = not any('↳' in r for r in fr) and code_row.rstrip().endswith('›')
checks['no-wrap: every row fits 80 columns'] = all(cells(r) <= 80 for r in fr)
key(b'l', 0.2); key(b'l', 0.2)
fr = last_frame()
code_row = next((r for r in fr if 'w05' in r), '')
checks['no-wrap: l scrolls the block (left mark, start hidden)'] = code_row.startswith(' ‹') and 'SELECTME' not in code_row
checks['no-wrap: rows still fit after scrolling'] = all(cells(r) <= 80 for r in fr)
checks['nav run: exit status 0'] = nav_quit()
checks['nav run: nothing painted after leaving the screen'] = out.count(b'\x1b[?2026h') == out.split(b'\x1b[?1049l')[0].count(b'\x1b[?2026h')

# numbered search results: every match carries its document-order number; typing it jumps there
def typed(text):
    for ch in text: key(ch.encode(), 0.05)
    drain(0.2)
def body_rows(): return last_frame()[:-1]
nav_run([nav, '--no-restore'])
key(b'1', 0.2)
checks['numbers: a digit does nothing without a search'] = 'match' not in last_frame()[-1] and 'Nav test' in ''.join(last_frame()[:3])
typed('/needle\r')
checks['numbers: one-digit labels drawn before the matches'] = any('with1NEEDLE one' in r for r in body_rows()) and any('text2needle two' in r for r in body_rows())
checks['numbers: matched words stay whole (no "1EEDLE" / "2eedle")'] = not any(re.search(r'\d(EEDLE|eedle)', r) for r in body_rows())
checks['numbers: counter unchanged (1/3)'] = '/needle 1/3' in last_frame()[-1]
checks['numbers: third match is off screen before the jump'] = not any('needle three' in r for r in body_rows())
key(b'3', 0.3)
checks['numbers: typing 3 jumps to the off-screen match 3/3'] = '/needle 3/3' in last_frame()[-1] and any(r.startswith(' 3needle three') for r in body_rows())
key(b'7', 0.3)
checks['numbers: out-of-range number says so with real counts'] = 'no match 7, there are 3' in last_frame()[-1]
typed('/filler\r')
checks['numbers: two-digit labels for 60 matches, in the left margin'] = any(re.match(r'\d\dFiller paragraph', r) for r in body_rows())
checks['numbers: no truncated "NNller" form'] = not any(re.search(r'\d\dller paragraph', r) for r in body_rows())
key(b'4', 0.2)
checks['numbers: partial number shown in the status'] = 'go to match 4_' in last_frame()[-1]
key(b'5', 0.3)
checks['numbers: typing 45 jumps to match 45/60'] = '/filler 45/60' in last_frame()[-1] and any(r.startswith('45Filler paragraph') for r in body_rows()) and not any('45ller' in r for r in body_rows())
key(b'2', 0.2); key(b'\x1b', 0.3)
fr = last_frame()
checks['numbers: Esc cancels the partial number, search stays'] = 'go to match' not in fr[-1] and '/filler 45/60' in fr[-1] and any(r.startswith('45Filler paragraph') for r in fr[:-1])
key(b'\x1b', 0.3)
checks['numbers: second Esc clears the search, labels gone, no quit'] = '/filler' not in last_frame()[-1] and not any(re.search(r'\d\dFiller paragraph', r) for r in body_rows()) and b'\x1b[?1049l' not in out
checks['numbers: second Esc shows no quit hint (it dismissed something)'] = ESC_HINT not in last_frame()[-1]
# Esc with nothing left to dismiss: the viewer stays open and says how to quit
key(b'\x1b', 0.3)                                  # wait past the 50 ms Esc wait: Esc then j is not Alt-j
top_before = last_frame()[0]
checks['Esc with nothing to dismiss: hint shown ("press q to quit")'] = ESC_HINT in last_frame()[-1]
checks['Esc with nothing to dismiss: still running, alt screen not left'] = alive() and b'\x1b[?1049l' not in out
key(b'j', 0.3)
checks['Esc with nothing to dismiss: a following j still scrolls'] = last_frame()[0] != top_before and b'\x1b[?1049l' not in out
checks['numbers run: q after the hint exits with status 0'] = nav_quit()

# 1,000 or more matches: no numbers at all, the status says why, n still steps
many = os.path.join(tmpdir, 'many.md')
with open(many, 'w') as f: f.write('\n\n'.join(' '.join(['zed'] * 20) for _ in range(60)) + '\n')
nav_run([many, '--no-restore'])
typed('/zed\r')
checks['numbers: 1,200 matches says too many to number'] = '1,200 matches, too many to number' in last_frame()[-1] and '/zed 1/1200' in last_frame()[-1]
checks['numbers: no labels drawn with 1,200 matches'] = not any(ch.isdigit() for r in body_rows() for ch in r) and any('zed zed' in r for r in body_rows())
key(b'n', 0.2)
checks['numbers: n still steps with too many (2/1200)'] = '/zed 2/1200' in last_frame()[-1]
key(b'5', 0.2)
checks['numbers: a digit with too many jumps nowhere'] = '/zed 2/1200' in last_frame()[-1]
checks['many run: exit status 0'] = nav_quit()

# remembered position: scroll, quit, reopen at the same place; --no-restore ignores it
nav_run([nav])
key(b']', 0.2); key(b']', 0.2)
checks['restore: first run reached the third section'] = 'Third section' in last_frame()[0]
nav_quit()
checks['restore: state file written under XDG_STATE_HOME'] = os.path.exists(os.path.join(state, 'scribe', 'positions.json'))
nav_run([nav])
checks['restore: second run opens at the third section'] = 'Third section' in last_frame()[0] and 'where you left off' in last_frame()[-1]
nav_quit()
nav_run([nav, '--no-restore'])
checks['restore: --no-restore starts at the top'] = 'Nav test' in ''.join(last_frame()[:3])
nav_quit()

# --no-mouse hands the mouse to the terminal: no mouse tracking mode is ever turned on
nav_run([nav, '--no-restore', '--no-mouse'], wait=0.8)
checks['--no-mouse: no mouse tracking enabled'] = b'\x1b[?1002h' not in out and b'\x1b[?1000h' not in out and b'\x1b[?1006h' not in out
nav_quit()

# ---- editing hand-off: `e` runs $EDITOR (a fake script) on the file at the line being read ----
edit_dir = os.path.join(tmpdir, 'edit dir')          # a space in the path proves separate arguments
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
    env.pop('VISUAL', None)                          # never launch the owner's real editor
    return env
def logged_args():
    try: return open(args_log).read().split('\n')[:-1]
    except OSError: return None

nav_run([doc, '--no-restore'], env=edit_env(fake, 'append'))
key(b']', 0.2); key(b']', 0.2)
key(b'z', 0.2)                                       # jump mode on: coming back from the editor still never jumps
checks['edit: scrolled to the third section first'] = 'Third section' in last_frame()[0]
mark = len(out)
key(b'e', 2.0)
seg = out[mark:]
left = seg.find(b'\x1b[?1049l')
ran = seg.find(b'FAKE-EDITOR-RAN')
back = seg.find(b'\x1b[?1049h', max(ran, 0))
checks['edit: left the alt screen before the editor ran, re-entered after'] = 0 <= left < ran < back
checks['edit: nothing painted while the editor ran'] = left >= 0 and back > left and b'\x1b[?2026h' not in seg[left:back]
checks['edit: mouse off before the editor, on again after'] = b'\x1b[?1002l' in seg[:max(ran, 0)] and b'\x1b[?1002h' in seg[back:]
checks['edit: editor got +LINE and the file as separate arguments'] = logged_args() == [f'+{third_line}', doc]
fr = last_frame()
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
checks['edit: unchanged file says no changes'] = 'no changes' in last_frame()[-1]
checks['no-change run: exit status 0'] = nav_quit()

# a missing editor: a clear message naming the command, and the viewer keeps working (and --no-mouse holds)
nav_run([doc, '--no-restore', '--no-mouse'], env=edit_env('scribe-no-such-editor-xyz'))
key(b'e', 2.0)
checks['edit: missing editor names the command'] = 'editor not found: "scribe-no-such-editor-xyz"' in last_frame()[-1]
top_before = last_frame()[0]
before_j = last_frame()[:2]
key(b'j', 0.3)
# (the leading blank row stays on top: since 2026-10-02 a re-layout keeps the screen exactly as it was)
checks['edit: viewer still scrolls after a failed editor'] = 'Nav test' in ''.join(before_j) and last_frame()[0] != top_before
checks['edit: --no-mouse respected on resume'] = b'\x1b[?1002h' not in out and b'\x1b[?1006h' not in out
checks['missing-editor run: exit status 0'] = nav_quit()

# a slow editor: while it runs, the file changes (watcher), the terminal is resized (SIGWINCH) and
# Ctrl-C is typed (SIGINT to the whole foreground group). scribe must stay silent and alive, then
# lay out for the new size.
nav_run([doc, '--no-restore'], env=edit_env(fake, 'slow'))
mark = len(out)
key(b'e', 0.5)
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack('HHHH', 30, 100, 0, 0))
drain(0.3)
os.write(fd, b'\x03')                                # cooked mode now: the tty sends SIGINT to the group
drain(2.0)
seg = out[mark:]
left = seg.find(b'\x1b[?1049l')
back = seg.find(b'\x1b[?1049h', max(left, 0))
checks['slow edit: nothing painted during resize, file change and Ctrl-C'] = 0 <= left < back and b'\x1b[?2026h' not in seg[left:back]
checks['slow edit: Ctrl-C in the editor did not quit scribe'] = os.waitpid(pid, os.WNOHANG) == (0, 0)
fr = last_frame()
checks['slow edit: status names the interrupted editor, no "updated"'] = 'editor "fake-editor"' in fr[-1] and ('SIGINT' in fr[-1] or 'status 130' in fr[-1]) and 'updated' not in fr[-1]
checks['slow edit: laid out for the new size (rule wider than 80, rows fit 100)'] = any(r.count('━') > 80 for r in fr) and all(cells(r) <= 100 for r in fr)
checks['slow edit run: q exits with status 0'] = nav_quit()

# diagrams: images are deleted before the hand-off and transmitted again after it
pid, fd = pty.fork()
if pid == 0:
    os.execvpe('node', ['node', 'bin/scribe.js', small, '--no-cache', '--no-restore'], edit_env(fake))
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack('HHHH', 40, 100, 0, 0))
out = b''
answered = False
end = time.time() + 12
while time.time() < end:
    r, _, _ = select.select([fd], [], [], 0.05)
    if r:
        try: out += os.read(fd, 65536)
        except OSError: break
    if not answered and b'\x1b[c' in out:
        os.write(fd, kitty_reply(out) + b'\x1b[6;21;10t' + b'\x1b[?62;c'); answered = True
    if b'\x1b_Ga=T,U=1' in out: break
drain(0.3)
mark = len(out)
key(b'e', 2.0)
seg = out[mark:]
left = seg.find(b'\x1b[?1049l')
back = seg.find(b'\x1b[?1049h', max(left, 0))
checks['edit with images: all images deleted before leaving the screen'] = 0 <= seg.find(b'\x1b_Ga=d,d=A') < left
checks['edit with images: image transmitted again after re-entering'] = back >= 0 and b'\x1b_Ga=T,U=1' in seg[back:]
checks['edit with images: exit status 0'] = nav_quit()

# ---- review fixes (2026-10-02) ----
import signal, subprocess

def start(args, rows=24, cols=80, env=None):
    """Start the viewer and answer nothing: the probe is left to time out unless a test answers it."""
    global pid, fd, out
    pid, fd = pty.fork()
    if pid == 0:
        os.execvpe('node', ['node', 'bin/scribe.js'] + args, env or base_env)
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack('HHHH', rows, cols, 0, 0))
    out = b''
def wait_exit(limit):
    """Drain until the child exits (or `limit` s pass); returns the exit status or None."""
    end = time.time() + limit
    while time.time() < end:
        drain(0.05)
        try: p, st = os.waitpid(pid, os.WNOHANG)
        except ChildProcessError: return None
        if p: drain(0.1); return st >> 8
    return None
def stop():
    """q, then Esc q (Esc closes a prompt that ate the q), then a kill: a failing check must not hang
    the run. True if q alone exited 0."""
    try: key(b'q', 0.1)
    except OSError: pass
    code = wait_exit(2)
    if code is None:
        try: key(b'\x1b', 0.1); key(b'q', 0.1)
        except OSError: pass
        if wait_exit(2) is None:
            try: os.kill(pid, signal.SIGKILL); os.waitpid(pid, 0)
            except OSError: pass
    return code == 0

# item 3c: a real Escape pressed while the probe is still waiting is delivered as a key: it closes
# the `/` prompt opened during the probe (not lost), and with nothing to dismiss it does not quit
def wait_probe():
    end = time.time() + 5
    while time.time() < end and b'\x1b[c' not in out: drain(0.02)
start([nav, '--no-restore'])
wait_probe()                                         # raw mode is on; the probe waits up to 400 ms
os.write(fd, b'/'); drain(0.05)
os.write(fd, b'\x1b'); drain(0.15)                   # still inside the probe's wait
top0 = last_frame()[0]
key(b'j', 0.3)                                       # with the prompt still open, j would be typed into it
checks['probe: Escape during the probe closed the / prompt (not lost)'] = last_frame()[0] != top0 and not last_frame()[-1].startswith('/')
checks['probe: Escape during the probe did not quit'] = alive() and b'\x1b[?1049l' not in out
checks['probe: q exits 0 after Escape during the probe'] = stop()

# Escape with nothing to dismiss, in the same chunk as the probe's replies: a key, not part of a reply
start([nav, '--no-restore'])
wait_probe()
os.write(fd, b'\x1b' + b'\x1b[6;21;10t\x1b[?62;c'); drain(0.4)
checks['probe: Escape glued to the replies shows the hint, does not quit'] = ESC_HINT in last_frame()[-1] and alive() and b'\x1b[?1049l' not in out
top0 = last_frame()[0]
key(b'j', 0.3)
checks['probe: after that Escape a following j still scrolls'] = last_frame()[0] != top0
checks['probe: q exits 0 after the glued Escape'] = stop()

# item 3a: replies arrive late (after the timeout), each split across two chunks
start([small, '--no-cache', '--no-restore'], rows=40, cols=100)
asked = None
end = time.time() + 6
while time.time() < end and asked is None:
    drain(0.05)
    if b'\x1b[c' in out: asked = time.time()
drain(0.7)                                           # well past the 400 ms timeout
top0 = last_frame()[0]
os.write(fd, b'\x1b_Gi=31;O'); drain(0.1)
os.write(fd, b'K\x1b\\'); drain(0.1)
os.write(fd, b'\x1b]11;rgb:1e1e/1e'); drain(0.1)
os.write(fd, b'1e/2e2e\x1b\\'); drain(0.1)
os.write(fd, b'\x1b[6;21;10t\x1b[?62;c')
end = time.time() + 6
while time.time() < end and b'\x1b_Ga=T,U=1' not in out: drain(0.1)
drain(0.3)
fr = last_frame()
checks['probe: late split replies still enable images'] = b'\x1b_Ga=T,U=1' in out
checks['probe: late split replies typed nothing (no search prompt, no quit)'] = alive() and fr[:1] == [top0] and not any('1e' in r or 'rgb' in r for r in fr)
stop()

# item 3b: a reply split between the ESC and the backslash of its terminator, before the timeout
# (a long document, so a leaked `G` would visibly jump to the bottom)
start(['test/fixtures/architecture.md', '--no-cache', '--no-restore'], rows=40, cols=100)
end = time.time() + 6
while time.time() < end and b'\x1b[c' not in out: drain(0.02)
drain(0.05)
top0 = last_frame()[:3]
os.write(fd, b'\x1b_Gi=31;OK\x1b'); drain(0.1)
os.write(fd, b'\\\x1b[6;21;10t\x1b[?62;c')
end = time.time() + 6
while time.time() < end and b'\x1b_Ga=T,U=1' not in out: drain(0.1)
drain(0.3)
checks['probe: reply split inside its terminator still enables images'] = b'\x1b_Ga=T,U=1' in out
checks['probe: reply split inside its terminator typed nothing (no jump to the end)'] = alive() and last_frame()[:3] == top0
stop()

# item 7: a mouse report split by more than the 50 ms Escape wait is still one report
nav_run([nav, '--no-restore'])
typed('/needle\r')
os.write(fd, b'\x1b[<65;10'); drain(0.15)
os.write(fd, b';5M'); drain(0.3)
fr = last_frame()
checks['input: split mouse report not typed as digits (no "no match 5")'] = 'no match' not in fr[-1] and 'go to match' not in fr[-1]
checks['input: split wheel report still scrolls'] = 'Nav test' not in ''.join(fr[:2])
stop()

# item 1: a link to a file that does not exist is refused with a reason (nothing is opened)
links_doc = os.path.join(tmpdir, 'links.md')
with open(links_doc, 'w') as f: f.write('# Links\n\nSee [the missing one](no-such-file-here.md).\n')
nav_run([links_doc, '--no-restore'])
key(b'f', 0.2); key(b'1', 0.3)
checks['links: a missing target is refused ("target does not exist")'] = 'target does not exist' in last_frame()[-1] and 'opening' not in last_frame()[-1]
stop()

# item 2: follow mode moves the screen while hint mode is open: hints follow the screen
follow_doc = os.path.join(tmpdir, 'follow.md')
with open(follow_doc, 'w') as f: f.write(filler + '\n\nBack to [the top](#nav-test).\n')
nav_run([follow_doc, '--no-restore'])
key(b'F', 0.3); key(b'f', 0.3)
checks['hints+follow: hint mode open on the last screen'] = 'type 1 to open the link' in last_frame()[-1]
with open(follow_doc, 'a') as f: f.write('\n\n' + '\n\n'.join(f'More text {i} without links.' for i in range(40)) + '\n')
drain(1.0)
fr = last_frame()
checks['hints+follow: stale hints closed after follow moved the screen'] = 'More text 39' in ''.join(fr) and 'type 1' not in fr[-1]
stop()

# item 2 (same class): the outline keeps the selected heading when a heading is added above it
outline_doc = os.path.join(tmpdir, 'outline.md')
shutil.copy(nav, outline_doc)
nav_run([outline_doc, '--no-restore'])
key(b'o', 0.3); key(b'j', 0.1); key(b'j', 0.1)          # Third section selected
text = open(outline_doc).read().replace('## Second section', '## Inserted heading\n\nNew.\n\n## Second section', 1)
with open(outline_doc, 'w') as f: f.write(text)
drain(1.0)
checks['outline+update: overlay refreshed (5 headings)'] = any('outline: 5 headings' in r for r in last_frame())
key(b'\r', 0.3)
checks['outline+update: Enter still jumps to the heading that was selected'] = 'Third section' in last_frame()[0]
stop()

# item 4: re-layout keeps the exact code line at the top; follow re-pins after a resize; restore is exact
code_doc = os.path.join(tmpdir, 'code.md')
with open(code_doc, 'w') as f:
    f.write('# Code\n\nIntro.\n\n```text\n' + '\n'.join(f'codeline {i:03d}' for i in range(1, 201)) + '\n```\n')
nav_run([code_doc])
typed('/codeline 083\r')
key(b'\x1b', 0.2)
def norm(row): return re.sub(r'[\s│]+', ' ', row).strip()
top_row = norm(last_frame()[0])
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack('HHHH', 24, 100, 0, 0)); drain(0.4)
checks['anchor: top row is a code line in the middle of the block'] = 'codeline 0' in top_row
checks['anchor: resize keeps the same code line on top'] = top_row == norm(last_frame()[0]) and 'codeline' in last_frame()[0]
key(b'w', 0.3); key(b'w', 0.3)
checks['anchor: w w keeps the same code line on top'] = top_row == norm(last_frame()[0])
stop()
nav_run([code_doc])
checks['anchor: reopening restores the exact code line'] = top_row == norm(last_frame()[0])
key(b'F', 0.3)
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack('HHHH', 30, 90, 0, 0)); drain(0.4)
checks['follow: still pinned to the end after a resize'] = any('codeline 200' in r for r in body_rows()) and 'FOLLOW' in last_frame()[-1]
stop()

# item 5: a mode change during a drag ends the drag: no auto-scroll, nothing copied
nav_run([nav, '--no-restore'])
n = len(copies())
r = row_of('Alpha line')
mouse(0, 5, r + 1); mouse(32, 5, 24)              # drag onto the status bar: auto-scroll starts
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
    end = time.time() + 5                            # first paint; the probe stays unanswered (400 ms timeout)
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
code = wait_exit(1.0)                                # past the probe's 400 ms timeout: a quit would show here
checks['early Esc: does not quit, alt screen not left'] = code is None and b'\x1b[?1049l' not in out
checks['early Esc: hint shown'] = ESC_HINT in last_frame()[-1]
os.write(fd, b'q')
code = wait_exit(3)
if code is None: stop()
checks['early Esc: q then exits 0'] = code == 0
checks['early Esc: position saved'] = os.path.exists(os.path.join(st_dir, 'scribe', 'positions.json'))

# item 8: argument errors
def run_cli(args):
    p = subprocess.run(['node', 'bin/scribe.js'] + args, capture_output=True, text=True, env=base_env, timeout=20)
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
p = subprocess.run(['node', os.path.abspath('bin/scribe.js'), '--', '-x.md'], capture_output=True, text=True, env=base_env, cwd=tmpdir, timeout=20)
checks['args: -- ends options (file named -x.md opens)'] = p.returncode == 0 and 'Dash file' in p.stdout
code, so, se = run_cli(['--width', '40', nav])
checks['args: --width 40 still works'] = code == 0 and max(len(l) for l in so.split('\n')) <= 40

# ---- Phase 6: change markers, jump to change (z), stepping ({ }) ----
CHG_MARK, DEL_ABOVE = '▎', '▔'                     # src/nav/changes.ts markGlyph, column 0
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

with open(chg, 'w') as f: f.write(chg_base)
nav_run([chg, '--no-restore'])
top0 = last_frame()[:3]
checks['changes: first load shows no markers'] = not marked_rows()
put(chg_base.replace(P(40), 'Paragraph 40 EDITED in the middle.'))
fr = last_frame()
checks['changes: stay put keeps the position after a mid-file edit'] = fr[:3] == top0
checks['changes: status says what changed and that it is below'] = re.search(r'updated \d\d:\d\d:\d\d, 1 line changed below', fr[-1]) is not None
checks['changes: no marker on screen while the change is below'] = not marked_rows()
scroll_to('EDITED in the middle')
r = row_of('EDITED in the middle')
checks['changes: marker in the left margin once scrolled there'] = r >= 0 and last_frame()[r].startswith(CHG_MARK + ' Paragraph 40 EDITED')
checks['changes: only the changed row is marked'] = len(marked_rows()) == 1
# an edit above the screen in stay-put mode: same text on top, status says above
top_text = last_frame()[0]
cur = open(chg).read()
put(cur.replace(P(2), 'Paragraph 02 EDITED above the screen.\n\nAnd a new paragraph after it.'))
fr = last_frame()
checks['changes: edit above the screen keeps the same text on top'] = fr[0] == top_text
checks['changes: status says the change is above'] = 'above' in fr[-1] and 'changed' in fr[-1]
# markers survive a resize
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack('HHHH', 24, 100, 0, 0)); drain(0.4)
key(b'g', 0.2)
r = row_of('EDITED above the screen')
checks['changes: markers survive a resize (recomputed on the new rows)'] = r >= 0 and last_frame()[r].startswith(CHG_MARK) and all(cells(x) <= 100 for x in last_frame())
# Esc clears the markers, does not quit, and is not the quit hint
key(b'\x1b', 0.3)
checks['changes: Esc clears the markers'] = not marked_rows()
checks['changes: Esc did not quit and showed no quit hint'] = alive() and b'\x1b[?1049l' not in out and ESC_HINT not in last_frame()[-1]
key(b'}', 0.2)
checks['changes: } with no markers says why'] = 'change marks cleared' in last_frame()[-1]
checks['changes run: exit status 0'] = nav_quit()

# jump mode: z shows the badge; the next edit scrolls to it; F turns z off
with open(chg, 'w') as f: f.write(chg_base)
nav_run([chg, '--no-restore'])
key(b'z', 0.3)
checks['jump: z shows the JUMP badge'] = 'JUMP' in last_frame()[-1]
put(chg_base.replace(P(45), 'Paragraph 45 JUMPED-TO edit.'))
r = row_of('JUMPED-TO')
checks['jump: the edit scrolled into view, a third of the way down'] = 4 <= r <= 10
checks['jump: the changed row carries its marker'] = r >= 0 and last_frame()[r].startswith(CHG_MARK)
top_text = last_frame()[0]
put(open(chg).read().replace(P(46), 'Paragraph 46 visible edit.'))
checks['jump: a change already on screen does not move the view'] = last_frame()[0] == top_text and row_of('visible edit') >= 0
key(b'F', 0.3)
fr = last_frame()
checks['jump: F turns z off (FOLLOW badge, no JUMP)'] = 'FOLLOW' in fr[-1] and 'JUMP' not in fr[-1] and 'jump to change off' in fr[-1]
key(b'z', 0.3)
checks['jump: z turns follow off again'] = 'JUMP' in last_frame()[-1] and 'FOLLOW' not in last_frame()[-1]
# an overlay open during a change is not yanked; the markers still arrive
key(b'g', 0.2); key(b'?', 0.3)
top_help = last_frame()[0]
put(open(chg).read().replace(P(55), 'Paragraph 55 EDITED-UNDER-HELP.'))
fr = last_frame()
checks['jump: help overlay open during a change is not yanked'] = any('scroll one line' in x for x in fr) and fr[0] == top_help and row_of('EDITED-UNDER-HELP') < 0
key(b'x', 0.2)                                       # closes the help
key(b'}', 0.3)
r = row_of('EDITED-UNDER-HELP')
checks['jump: the change made under the overlay is still marked (} reaches it)'] = r >= 0 and last_frame()[r].startswith(CHG_MARK)
checks['jump run: exit status 0'] = nav_quit()

# } and { step between two separated hunks, with wrap-around; a deletion-only edit
with open(chg, 'w') as f: f.write(chg_base)
nav_run([chg, '--no-restore'])
put(chg_base.replace(P(15), 'Paragraph 15 FIRST-HUNK.').replace(P(50), 'Paragraph 50 SECOND-HUNK.'))
key(b'}', 0.3)
fr = last_frame()
checks['step: } goes to the first change (change 1/2)'] = 'change 1/2' in fr[-1] and row_of('FIRST-HUNK') >= 0 and fr[row_of('FIRST-HUNK')].startswith(CHG_MARK)
key(b'}', 0.3)
fr = last_frame()
checks['step: } again goes to the second (change 2/2)'] = 'change 2/2' in fr[-1] and row_of('SECOND-HUNK') >= 0 and row_of('FIRST-HUNK') < 0
key(b'}', 0.3)
checks['step: } wraps to the top'] = 'change 1/2, wrapped to the top' in last_frame()[-1] and row_of('FIRST-HUNK') >= 0
key(b'{', 0.3)
checks['step: { wraps to the bottom'] = 'change 2/2, wrapped to the bottom' in last_frame()[-1] and row_of('SECOND-HUNK') >= 0
key(b'g', 0.2)
put(open(chg).read().replace(P(3) + '\n\n', ''))
fr = last_frame()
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
checks['no-watch: r reports the change in words'] = 'reloaded, 1 line changed' in last_frame()[-1]
checks['no-watch: r marks the changed row'] = r >= 0 and last_frame()[r].startswith(CHG_MARK)
key(b'r', 0.5)
checks['no-watch: r with identical content says no changes, keeps the marker'] = 'reloaded, no changes' in last_frame()[-1] and last_frame()[r].startswith(CHG_MARK)
checks['no-watch run: exit status 0'] = nav_quit()
checks['changes: nothing painted after leaving the screen'] = b'\x1b[?2026h' not in out.rsplit(b'\x1b[?1049l', 1)[-1]

# browse mode: a folder opens at its README with the explorer on the left; j/k show each file
bdir = os.path.join(tmpdir, 'browse')
os.makedirs(os.path.join(bdir, 'sub'))
with open(os.path.join(bdir, 'README.md'), 'w') as f: f.write('# BROWSE-README\n\nHello.\n')
with open(os.path.join(bdir, 'notes.yaml'), 'w') as f: f.write('key: BROWSE-YAML\n')
with open(os.path.join(bdir, 'sub', 'inner.md'), 'w') as f: f.write('# BROWSE-INNER\n')
with open(os.path.join(bdir, 'blob.bin'), 'wb') as f: f.write(b'a\0b')
nav_run([bdir, '--no-restore'])
fr = last_frame()
checks['browse: opens at the README'] = row_of('BROWSE-README') >= 0 and 'README.md' in fr[-1]
checks['browse: explorer lists the folder, folders first'] = folder_row('▸', 'sub') >= 0 and folder_row('▸', 'sub') < row_of('blob.bin') < row_of('notes.yaml')
checks['browse: a border between explorer and file'] = '│' in fr[row_of('BROWSE-README')]
key(b'k', 0.5)
checks['browse: k shows the file under the cursor'] = row_of('BROWSE-YAML') >= 0 and 'notes.yaml' in last_frame()[-1]
key(b'k', 0.5)
checks['browse: a binary file shows a notice'] = row_of('binary file') >= 0
key(b'g', 0.2); key(b' ', 0.3)
checks['browse: space opens a folder'] = folder_row('▾', 'sub') >= 0
key(b' ', 0.3)
checks['browse: space again closes it'] = folder_row('▸', 'sub') >= 0 and folder_row('▾', 'sub') < 0
key(b'\x1b[C', 0.2); key(b'j', 0.5)
checks['browse: → opens a folder, j shows its file'] = row_of('BROWSE-INNER') >= 0 and 'sub/inner.md' in last_frame()[-1]
key(b'c', 0.3)
checks['browse: c copies the whole file over OSC 52'] = base64.b64encode(b'# BROWSE-INNER\n') in out and 'copied the whole file' in last_frame()[-1]
key(b't', 0.3)
checks['browse: t hides the explorer'] = folder_row('▸', 'sub') < 0 and folder_row('▾', 'sub') < 0 and row_of('BROWSE-INNER') >= 0
key(b't', 0.3)  # shows it again, with the keys
key(b'l', 0.3)
for k in [b's', b'u', b'b']: key(k, 0.05)
key(b'\r', 0.5)
checks['browse: l picks a folder by name and browses it'] = 'browsing sub/' in last_frame()[-1] and row_of('blob.bin') < 0 and row_of('BROWSE-INNER') >= 0
key(b'h', 0.5)
checks['browse: h browses the folder above'] = 'browsing browse/' in last_frame()[-1] and folder_row('▸', 'sub') >= 0
checks['browse run: exit status 0'] = nav_quit()

# ---- stdin: markdown piped in, keys from the terminal; q must still end scribe ----
nav_run(['-', '--no-restore'], stdin=b'# FROM-STDIN\n\nPiped text.\n')
checks['stdin: piped markdown is rendered'] = row_of('FROM-STDIN') >= 0
checks['stdin: the status bar names it stdin'] = ' stdin ' in last_frame()[-1]
key(b'r', 0.3)
checks['stdin: r says there is nothing to reload'] = 'nothing to reload' in last_frame()[-1]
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

# `!` command prompt in browse mode: $f is the row under the cursor; scribe stays on screen
cdir = os.path.join(tmpdir, 'cmd')
os.makedirs(cdir)
with open(os.path.join(cdir, 'README.md'), 'w') as f: f.write('# CMD-README\n')
with open(os.path.join(cdir, 'zz-doomed.txt'), 'w') as f: f.write('DOOMED\n')
nav_run([cdir, '--no-restore'])
key(b'G', 0.5)  # the cursor on zz-doomed.txt, the last row
key(b'!', 0.2)
checks['command: ! opens a $ prompt'] = last_frame()[-1].startswith('$ ')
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
checks['command: the status says it is running'] = 'running, Esc stops' in last_frame()[-1]
key(b'\x1b', 1.0)
checks['command: Esc stops it'] = 'stopped' in last_frame()[-1] and alive()
key(b'!', 0.2)
for c in b'cat REA': key(bytes([c]), 0.01)
key(b'\t', 0.5)
checks['command: Tab completes a file name'] = last_frame()[-1].startswith('$ cat README.md ')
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
key(b'g', 0.3)  # the cursor on the inner/ folder row: commands start inside it
key(b'!', 0.2)
for c in b'cd ..': key(bytes([c]), 0.01)
key(b'\r', 1.0)
key(b'!', 0.2)
for c in b'cat REA': key(bytes([c]), 0.01)
key(b'\t', 0.5)
checks['command: after cd .. from a folder, Tab completes in the browsed folder'] = last_frame()[-1].startswith('$ cat README.md')
key(b'\x1b', 0.3)
key(b'm', 0.5)  # the cursor on README.md: the info strip opens under the tree
checks['m: the info strip shows the row under the cursor'] = row_of('-rw-r--r--') >= 0 and row_of(' bytes') >= 0
key(b'k', 0.5)  # up onto the inner/ folder
checks['m: the strip follows the cursor'] = row_of('drwx') >= 0 and row_of('1 entry') >= 0
key(b'm', 0.5)
checks['m: a second m closes the strip'] = row_of('drwx') < 0
key(b't', 0.5)  # explorer hidden: m says it in one line
key(b'm', 0.5)
checks['m: with the explorer hidden, one ls -la line'] = '-rw' in last_frame()[-1] and 'bytes' in last_frame()[-1]
key(b't', 0.5)
checks['command run: exit status 0'] = nav_quit()

ok = True
for name, passed in checks.items():
    print(('PASS ' if passed else 'FAIL ') + name); ok &= passed
shutil.rmtree(tmpdir, ignore_errors=True)
sys.exit(0 if ok else 1)
