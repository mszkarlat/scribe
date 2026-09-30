#!/usr/bin/env python3
"""Drive the viewer in a pseudo-terminal: scroll, open help, quit. Prints what the terminal saw.

usage: python3 test/tui-smoke.py FILE.md
"""
import os, pty, select, sys, time, struct, fcntl, termios

file = sys.argv[1] if len(sys.argv) > 1 else 'test/fixtures/edge-cases.md'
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
drain(1.0)
for key in [b'j', b'j', b'd', b'G', b'g', b'?', b'q', b'q']:
    os.write(fd, key); drain(0.15)
drain(0.5)
_, status = os.waitpid(pid, 0)
frames = out.count(b'\x1b[?2026h')
print(f'exit status {status >> 8}, frames painted {frames}, bytes {len(out)}')
print('entered alt screen:', b'\x1b[?1049h' in out, ' left alt screen:', out.rstrip().endswith(b'\x1b[?1049l') or b'\x1b[?1049l' in out)
print('help overlay shown:', b'toggle this help' in out)
print('status bar shown:', b'?:help' in out)
tail = out.split(b'\x1b[?1049l')[-1].decode('utf8', 'replace').strip()
if tail: print('--- after leaving the screen:\n' + tail)
