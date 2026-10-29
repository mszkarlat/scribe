"""A scribe process timed from the outside: in a pseudo-terminal, or piped to /dev/null.

Nothing here knows which implementation runs. A frame ends with the synchronised-output
close (CSI ?2026l), which both the TypeScript and the Rust viewer emit around every paint.
"""
from __future__ import annotations

import bisect
import fcntl
import os
import pty
import re
import select
import signal
import struct
import sys
import tempfile
import termios
import threading
import time
from dataclasses import dataclass

FRAME_END = b"\x1b[?2026l"
DA1_QUERY = b"\x1b[c"
# A terminal without graphics: only the primary device attributes answer the probe.
REPLY_TEXT_ONLY = b"\x1b[?62;c"
# A Kitty-capable terminal (as test/tui-smoke.py plays one): graphics OK, cell size, colours, DA1.
REPLY_CELL_AND_COLOURS = (
    b"\x1b[6;21;10t"
    b"\x1b]10;rgb:cdcd/d6d6/f4f4\x1b\\"
    b"\x1b]11;rgb:1e1e/1e1e/2e2e\x1b\\"
    b"\x1b[?62;c"
)
IMAGE_TRANSMIT = b"\x1b_Ga=T,U=1"


class SessionError(Exception):
    """scribe exited, failed, or never produced what was waited for."""


class SessionTimeout(SessionError):
    """The wait ran past its deadline."""


@dataclass(frozen=True)
class Finished:
    seconds: float
    peak_rss_bytes: int


def peak_rss_bytes(ru_maxrss: int) -> int:
    """ru_maxrss is bytes on macOS and kilobytes on Linux."""
    if sys.platform == "darwin":
        return ru_maxrss
    return ru_maxrss * 1024


def run_piped(argv: list[str], env: dict[str, str], timeout: float) -> Finished:
    """Run to completion with stdout to /dev/null; wall time from spawn to exit, and peak RSS."""
    with tempfile.TemporaryFile() as stderr:
        started = time.monotonic()
        pid = os.posix_spawnp(
            argv[0],
            argv,
            env,
            file_actions=[
                (os.POSIX_SPAWN_OPEN, 0, os.devnull, os.O_RDONLY, 0),
                (os.POSIX_SPAWN_OPEN, 1, os.devnull, os.O_WRONLY, 0),
                (os.POSIX_SPAWN_DUP2, stderr.fileno(), 2),
            ],
        )
        killer = threading.Timer(timeout, os.kill, (pid, signal.SIGKILL))
        killer.start()
        _, status, rusage = os.wait4(pid, 0)
        seconds = time.monotonic() - started
        timed_out = not killer.is_alive()
        killer.cancel()
        if timed_out:
            raise SessionTimeout(f"piped run passed {timeout:.0f} s")
        if os.waitstatus_to_exitcode(status) != 0:
            stderr.seek(0)
            message = stderr.read().decode(errors="replace").strip()
            raise SessionError(f"exit {os.waitstatus_to_exitcode(status)}: {message[:300]}")
        return Finished(seconds, peak_rss_bytes(rusage.ru_maxrss))


def kitty_reply(seen: bytes) -> bytes:
    """Answer the graphics query as a real terminal does: a query with q=1 or q=2 gets no OK."""
    match = re.search(rb"\x1b_G([^;]*);", seen)
    if not match:
        return b""
    if re.search(rb"(^|,)q=[12]", match.group(1)):
        return b""
    return b"\x1b_Gi=31;OK\x1b\\"


class PtySession:
    """One interactive scribe in a pseudo-terminal. Times are time.monotonic() seconds."""

    def __init__(self, argv: list[str], env: dict[str, str], rows: int = 40, cols: int = 120, graphics: bool = False):
        self.graphics = graphics
        self.out = bytearray()
        # (end offset in out, arrival time) per read, so any byte's arrival time can be looked up.
        self._chunk_ends: list[int] = []
        self._chunk_times: list[float] = []
        self.closed = False
        self.exited = False
        self.probe_answered_at: float | None = None
        self.started = time.monotonic()
        pid, fd = pty.fork()
        if pid == 0:
            # The child: size the terminal before scribe can ask for it.
            fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
            try:
                os.execvpe(argv[0], argv, env)
            except OSError as error:
                os.write(2, f"bench: cannot run {argv[0]}: {error}\n".encode())
            os._exit(127)
        self.pid = pid
        self.fd = fd

    def __enter__(self) -> PtySession:
        return self

    def __exit__(self, *_: object) -> None:
        if not self.exited:
            self._kill()

    def _pump(self, timeout: float) -> bool:
        """Read what is waiting (up to `timeout`); True when bytes arrived."""
        if self.closed:
            return False
        ready, _, _ = select.select([self.fd], [], [], timeout)
        if not ready:
            return False
        try:
            chunk = os.read(self.fd, 65536)
        except OSError:
            # EIO: every process holding the terminal has exited. This is the end of the stream.
            self.closed = True
            return False
        if not chunk:
            self.closed = True
            return False
        self.out += chunk
        self._chunk_ends.append(len(self.out))
        self._chunk_times.append(time.monotonic())
        self._answer_probe()
        return True

    def _answer_probe(self) -> None:
        if self.probe_answered_at is not None:
            return
        if DA1_QUERY not in self.out:
            return
        if self.graphics:
            reply = kitty_reply(bytes(self.out)) + REPLY_CELL_AND_COLOURS
        else:
            reply = REPLY_TEXT_ONLY
        os.write(self.fd, reply)
        self.probe_answered_at = time.monotonic()

    def _arrival(self, offset: int) -> float:
        index = bisect.bisect_right(self._chunk_ends, offset)
        return self._chunk_times[index]

    def _drain(self) -> None:
        while self._pump(0):
            pass

    def mark(self) -> int:
        """The offset after everything received so far: waits that start here see only new output."""
        self._drain()
        return len(self.out)

    def send(self, data: bytes) -> tuple[int, float]:
        """Write keys; returns the output offset and time they were sent at."""
        offset = self.mark()
        sent_at = time.monotonic()
        os.write(self.fd, data)
        return offset, sent_at

    def wait_for(self, pattern: bytes, since: int, timeout: float) -> float:
        """Arrival time of the first `pattern` at or after offset `since`."""
        deadline = time.monotonic() + timeout
        while True:
            index = self.out.find(pattern, since)
            if index >= 0:
                return self._arrival(index + len(pattern) - 1)
            if self.closed:
                raise SessionError(f"scribe exited before {pattern!r} appeared")
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise SessionTimeout(f"no {pattern!r} within {timeout:.0f} s")
            self._pump(min(remaining, 0.05))

    def frame_after(self, since: int, timeout: float) -> float:
        """Arrival time of the end of the first frame painted after offset `since`."""
        return self.wait_for(FRAME_END, since, timeout)

    def settle(self, since: int, started_at: float, timeout: float, quiet: float = 0.3) -> float:
        """Arrival time of the last byte after `since`, once nothing has arrived for `quiet` seconds.

        For work that ends in a frame whose content is not known in advance: a search result,
        a highlight pass, an explorer listing. Quiet is counted from the first byte after
        `since`, so slow work before any output is waited for.
        """
        deadline = time.monotonic() + timeout
        while True:
            now = time.monotonic()
            got_output = len(self.out) > since
            if got_output and now - self._chunk_times[-1] >= quiet:
                return self._chunk_times[-1]
            if self.closed:
                raise SessionError("scribe exited while settling")
            if now >= deadline:
                raise SessionTimeout(f"output did not settle within {timeout:.0f} s (started {now - started_at:.1f} s ago)")
            self._pump(min(quiet, deadline - now))

    def pause(self, seconds: float) -> None:
        """Keep reading (and answering the probe) for `seconds`."""
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            self._pump(end - time.monotonic())

    def quit(self, timeout: float = 30.0) -> int:
        """Press q and return the peak RSS of the process. Callers close any prompt they opened first."""
        os.write(self.fd, b"q")
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            pid, status, rusage = os.wait4(self.pid, os.WNOHANG)
            if pid != 0:
                self.exited = True
                os.close(self.fd)
                code = os.waitstatus_to_exitcode(status)
                if code != 0:
                    raise SessionError(f"scribe exited with status {code}")
                return peak_rss_bytes(rusage.ru_maxrss)
            self.pause(0.05)
        self._kill()
        raise SessionTimeout("scribe did not quit on q")

    def _kill(self) -> None:
        os.kill(self.pid, signal.SIGKILL)
        os.wait4(self.pid, 0)
        self.exited = True
        os.close(self.fd)
