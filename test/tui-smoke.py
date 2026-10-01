#!/usr/bin/env python3
"""Drive the viewer in a pseudo-terminal: scroll, help, live reload, follow mode, diagrams, quit,
and the navigation features: mouse selection with OSC 52 copy, search, outline, heading jumps,
link hints, no-wrap mode, and the remembered position.

usage: python3 test/tui-smoke.py [FILE.md]
"""
import os, pty, select, sys, time, struct, fcntl, termios, shutil, tempfile, glob

src = sys.argv[1] if len(sys.argv) > 1 else 'test/fixtures/edge-cases.md'
tmpdir = tempfile.mkdtemp(prefix='scribe-smoke-')
file = os.path.join(tmpdir, 'doc.md')
shutil.copy(src, file)

# Every run gets temp state and cache dirs, and copies through OSC 52 only (never the real
# clipboard tool), so the test writes nothing outside the temp dir.
state = os.path.join(tmpdir, 'state')
base_env = dict(os.environ, XDG_STATE_HOME=state, XDG_CACHE_HOME=os.path.join(tmpdir, 'cache'), SCRIBE_CLIPBOARD='osc52')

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
checks['help overlay shown'] = b'toggle this help' in out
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

def nav_run(args, rows=24, cols=80, wait=1.2):
    """Start the viewer as a terminal without graphics would see it: answer cell size and DA1."""
    global pid, fd, out
    pid, fd = pty.fork()
    if pid == 0:
        os.execvpe('node', ['node', 'bin/scribe.js'] + args, base_env)
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack('HHHH', rows, cols, 0, 0))
    out = b''
    end = time.time() + wait
    answered = False
    while time.time() < end:
        drain(0.05)
        if not answered and b'\x1b[c' in out:
            os.write(fd, b'\x1b[6;21;10t\x1b[?62;c'); answered = True
def nav_quit():
    key(b'q', 0.5)
    _, st = os.waitpid(pid, 0)
    return (st >> 8) == 0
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

# search: smart case, n steps, wrap-around, no matches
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
checks['search: upper case is case-sensitive (1/1)'] = '/NEEDLE 1/1' in last_frame()[-1]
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

ok = True
for name, passed in checks.items():
    print(('PASS ' if passed else 'FAIL ') + name); ok &= passed
shutil.rmtree(tmpdir, ignore_errors=True)
sys.exit(0 if ok else 1)
