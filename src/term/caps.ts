// Terminal capability probe: Kitty graphics, cell size in px, foreground and background colours.
// The viewer writes `query()`, hands every `reply` item from the key decoder to `reply()`, and
// reads `result`. The decoder recognises terminal replies (whole or split across chunks) and never
// types them, so the probe holds no input of its own: a key pressed during the probe goes straight
// to the decoder and is delivered as usual.

export interface Caps {
  graphics: boolean;
  cellW: number;
  cellH: number;
  fg: string | null;
  bg: string | null;
}

const DEFAULT_CAPS: Caps = { graphics: false, cellW: 8, cellH: 16, fg: null, bg: null };

// No `q` key here: q=1 or q=2 would tell the terminal to suppress the very OK reply we are waiting for.
const KITTY_QUERY = '\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\';
const CELL_QUERY = '\x1b[16t';
const FG_QUERY = '\x1b]10;?\x1b\\';
const BG_QUERY = '\x1b]11;?\x1b\\';
/** A DA1 request at the end: every terminal answers it, so its reply marks "all earlier answers are in". */
const DA1_QUERY = '\x1b[c';
/** Late replies without a DA1 after them are reported this long after the last one (ms). */
export const LATE_SETTLE_MS = 120;

function xColor(spec: string): string | null {
  const m = /rgb:([0-9a-f]+)\/([0-9a-f]+)\/([0-9a-f]+)/i.exec(spec);
  if (!m) {
    const h = /#([0-9a-f]{6})/i.exec(spec);
    return h ? `#${h[1]!.toLowerCase()}` : null;
  }
  const to8 = (s: string) => s.padEnd(4, s[0]).slice(0, 2);
  return `#${to8(m[1]!)}${to8(m[2]!)}${to8(m[3]!)}`.toLowerCase();
}

/** A cell size in px as reported, within what a real display has; the default for anything else. */
function clampPx(n: number, fallback: number, max: number): number {
  return Number.isFinite(n) && n >= 2 && n <= max ? n : fallback;
}

export class CapsProbe {
  readonly result: Caps = { ...DEFAULT_CAPS };
  private finished = false;
  private timer: NodeJS.Timeout | null = null;
  private resolveDone: (() => void) | null = null;
  readonly done: Promise<void>;
  /**
   * Called once when replies that arrive after the probe already finished change the result: on
   * the late DA1 (the terminal's "all answers are in"), or `LATE_SETTLE_MS` after the last change
   * for a terminal that never sends DA1. Never per reply: the graphics answer comes first, and
   * acting on it alone would size images for the default cell size and colours.
   */
  onLate: ((caps: Caps) => void) | null = null;
  private lateDirty = false;
  private lateTimer: NodeJS.Timeout | null = null;

  constructor(private readonly timeoutMs = 400) {
    this.done = new Promise(resolve => { this.resolveDone = resolve; });
  }

  /** The query to write. The timeout starts now, not at construction. */
  query(): string {
    if (!this.timer && !this.finished) {
      this.timer = setTimeout(() => this.onTimeout(), this.timeoutMs);
      this.timer.unref?.();
    }
    return KITTY_QUERY + CELL_QUERY + FG_QUERY + BG_QUERY + DA1_QUERY;
  }

  /**
   * The timer fired. If the event loop was blocked (a long synchronous layout), replies may be
   * sitting unread in the input queue: Node runs expired timers before it polls for input. So
   * give the loop one full turn, plus a short grace, before giving up.
   */
  private onTimeout(): void {
    setImmediate(() => {
      if (this.finished) return;
      this.timer = setTimeout(() => this.finish(), 30);
      this.timer.unref?.();
    });
  }

  /**
   * One complete terminal reply (an APC, OSC or CSI sequence from the key decoder). Updates the
   * result if it answers one of the queries; DA1 ends the probe. After the probe finished, a
   * reply that changes the result is reported through `onLate`. Returns whether it was ours.
   */
  reply(seq: string): boolean {
    const before = JSON.stringify(this.result);
    let m: RegExpExecArray | null;
    let ours = true;
    let da1 = false;
    if ((m = /^\x1b_Gi=31;([^\x1b\x07]*)(?:\x1b\\|\x07)$/.exec(seq))) this.result.graphics = m[1]!.startsWith('OK');
    else if ((m = /^\x1b\[6;(\d+);(\d+)t$/.exec(seq))) { this.result.cellH = clampPx(Number(m[1]), 16, 256); this.result.cellW = clampPx(Number(m[2]), 8, 128); }
    else if ((m = /^\x1b\](10|11);([^\x07\x1b]*)(?:\x07|\x1b\\)$/.exec(seq))) this.result[m[1] === '10' ? 'fg' : 'bg'] = xColor(m[2]!);
    else if (/^\x1b\[\?[\d;]*c$/.test(seq)) da1 = true;
    else ours = false;
    if (this.finished) {
      if (JSON.stringify(this.result) !== before) {
        this.lateDirty = true;
        if (this.lateTimer) clearTimeout(this.lateTimer);
        this.lateTimer = setTimeout(() => this.fireLate(), LATE_SETTLE_MS);
        this.lateTimer.unref?.();
      }
      if (da1) this.fireLate();
    } else if (da1) this.finish();
    return ours;
  }

  private fireLate(): void {
    if (this.lateTimer) { clearTimeout(this.lateTimer); this.lateTimer = null; }
    if (!this.lateDirty) return;
    this.lateDirty = false;
    this.onLate?.(this.result);
  }

  private finish(): void {
    if (this.finished) return;
    this.finished = true;
    if (this.timer) clearTimeout(this.timer);
    this.resolveDone?.();
  }
}
