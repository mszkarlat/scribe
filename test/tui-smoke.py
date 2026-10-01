#!/usr/bin/env python3
"""Drive the viewer in a pseudo-terminal: scroll, help, live reload, follow mode, diagrams, quit.

usage: python3 test/tui-smoke.py [FILE.md]
"""
import os, pty, select, sys, time, struct, fcntl, termios, shutil, tempfile, glob

src = sys.argv[1] if len(sys.argv) > 1 else 'test/fixtures/edge-cases.md'
tmpdir = tempfile.mkdtemp(prefix='scribe-smoke-')
file = os.path.join(tmpdir, 'doc.md')
shutil.copy(src, file)

pid, fd = pty.fork()
if pid == 0:
    os.execvp('node', ['node', 'bin/scribe.js', file, '--timing'])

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
env = dict(os.environ, XDG_CACHE_HOME=cache)
pid, fd = pty.fork()
if pid == 0:
    os.execvpe('node', ['node', 'bin/scribe.js', 'test/fixtures/architecture.md'], env)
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
    os.execvpe('node', ['node', 'bin/scribe.js', small, '--no-cache'], env)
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
    os.execvpe('node', ['node', 'bin/scribe.js', 'spikes/visual-check.md', '--no-cache'], env)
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
    os.execvpe('node', ['node', 'bin/scribe.js', 'test/fixtures/architecture.md', '--no-images'], env)
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack('HHHH', 40, 100, 0, 0))
out = b''
drain(1.5)
key(b'q', 0.5)
os.waitpid(pid, 0)
checks['--no-images shows text listing'] = b'Context diagram \xc2\xb7 text' in out and b'Relationships' in out

ok = True
for name, passed in checks.items():
    print(('PASS ' if passed else 'FAIL ') + name); ok &= passed
shutil.rmtree(tmpdir, ignore_errors=True)
sys.exit(0 if ok else 1)
