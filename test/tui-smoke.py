#!/usr/bin/env python3
"""Drive the viewer in a pseudo-terminal: scroll, help, live reload, follow mode, quit.

usage: python3 test/tui-smoke.py [FILE.md]
"""
import os, pty, select, sys, time, struct, fcntl, termios, shutil, tempfile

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

ok = True
for name, passed in checks.items():
    print(('PASS ' if passed else 'FAIL ') + name); ok &= passed
print(f'frames painted {frames()}, bytes {len(out)}')
tail = out.split(b'\x1b[?1049l')[-1].decode('utf8', 'replace').strip()
if tail: print('--- after leaving the screen:\n' + tail)
shutil.rmtree(tmpdir, ignore_errors=True)
sys.exit(0 if ok else 1)
