// Alternate screen, synchronised output, cursor handling and terminal restoration.
import { writeSync } from 'node:fs';
const ALT_ON = '\x1b[?1049h';
const ALT_OFF = '\x1b[?1049l';
const CURSOR_HIDE = '\x1b[?25l';
const CURSOR_SHOW = '\x1b[?25h';
// Button-event tracking (press, release, and motion while a button is held) with SGR coordinates.
const MOUSE_ON = '\x1b[?1002h\x1b[?1006h';
const MOUSE_OFF = '\x1b[?1006l\x1b[?1002l\x1b[?1000l';
// Bracketed paste: pasted text arrives as one unit, never as keystrokes (`q` would quit, `e` would edit).
const PASTE_ON = '\x1b[?2004h';
const PASTE_OFF = '\x1b[?2004l';
const SYNC_ON = '\x1b[?2026h';
const SYNC_OFF = '\x1b[?2026l';
const CLEAR_EOL = '\x1b[K';
const HOME = '\x1b[H';

export interface ScreenOptions {
  mouse: boolean;
}

const activeScreens = new Set<Screen>();

/** Restore every active screen: for printing an error after the pager failed, before exiting. */
export function leaveAllScreens(): void {
  for (const s of activeScreens) s.leave();
}

export class Screen {
  private active = false;
  private readonly restore = () => this.leave();

  constructor(private readonly out: NodeJS.WriteStream, private readonly opts: ScreenOptions) {}

  get rows(): number { return this.out.rows || 24; }
  get cols(): number { return this.out.columns || 80; }

  enter(): void {
    if (this.active) return;
    this.active = true;
    activeScreens.add(this);
    this.out.write(ALT_ON + CURSOR_HIDE + PASTE_ON + (this.opts.mouse ? MOUSE_ON : '') + '\x1b[2J');
    process.on('exit', this.restore);
  }

  /** Write raw output (queries, image transmissions) while active. */
  write(s: string): void { this.out.write(s); }

  leave(extra = ''): void {
    if (!this.active) return;
    this.active = false;
    activeScreens.delete(this);
    process.off('exit', this.restore);
    // Synchronous write so the terminal is restored even on abrupt exit.
    const seq = extra + (this.opts.mouse ? MOUSE_OFF : '') + PASTE_OFF + '\x1b[0m' + CURSOR_SHOW + ALT_OFF;
    try { writeSync((this.out as unknown as { fd: number }).fd, seq); } catch { this.out.write(seq); }
  }

  /** Draw a full frame: `body` rows from the top, `status` on the last row. */
  frame(body: readonly string[], status: string, prefix = ''): void {
    const rows = this.rows;
    let buf = SYNC_ON + prefix + HOME;
    for (let i = 0; i < rows - 1; i++) {
      buf += (body[i] ?? '') + CLEAR_EOL + '\r\n';
    }
    buf += status + CLEAR_EOL + SYNC_OFF;
    this.out.write(buf);
  }
}
