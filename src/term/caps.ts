// Terminal capability probe: Kitty graphics, cell size in px, foreground and background colours.
// The viewer writes `query()`, feeds every stdin chunk through `consume()`, and reads `result`.

export interface Caps {
  graphics: boolean;
  cellW: number;
  cellH: number;
  fg: string | null;
  bg: string | null;
}

export const DEFAULT_CAPS: Caps = { graphics: false, cellW: 8, cellH: 16, fg: null, bg: null };

// No `q` key here: q=1 or q=2 would tell the terminal to suppress the very OK reply we are waiting for.
const KITTY_QUERY = '\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\';
const CELL_QUERY = '\x1b[16t';
const FG_QUERY = '\x1b]10;?\x1b\\';
const BG_QUERY = '\x1b]11;?\x1b\\';
/** A DA1 request at the end: every terminal answers it, so its reply marks "all earlier answers are in". */
const DA1_QUERY = '\x1b[c';
/** Any complete reply to one of the queries above. */
const REPLY = /\x1b_Gi=31;[^\x1b]*\x1b\\|\x1b\[6;\d+;\d+t|\x1b\](?:10|11);[^\x07\x1b]*(?:\x07|\x1b\\)|\x1b\[\?[\d;]*c/g;

function xColor(spec: string): string | null {
  const m = /rgb:([0-9a-f]+)\/([0-9a-f]+)\/([0-9a-f]+)/i.exec(spec);
  if (!m) {
    const h = /#([0-9a-f]{6})/i.exec(spec);
    return h ? `#${h[1]!.toLowerCase()}` : null;
  }
  const to8 = (s: string) => s.padEnd(4, s[0]).slice(0, 2);
  return `#${to8(m[1]!)}${to8(m[2]!)}${to8(m[3]!)}`.toLowerCase();
}

export class CapsProbe {
  readonly result: Caps = { ...DEFAULT_CAPS };
  private buf = '';
  private finished = false;
  private timer: NodeJS.Timeout | null = null;
  private resolveDone: (() => void) | null = null;
  readonly done: Promise<void>;
  /** Called when a reply arrives after the probe already finished and changes the result. */
  onLate: ((caps: Caps) => void) | null = null;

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

  /** Parse any complete replies in `s`, updating the result. Returns the text without them. */
  private parse(s: string): { rest: string; da1: boolean } {
    s = s.replace(/\x1b_Gi=31;([^\x1b]*)\x1b\\/, (_, r: string) => { this.result.graphics = r.startsWith('OK'); return ''; });
    s = s.replace(/\x1b\[6;(\d+);(\d+)t/, (_, h: string, w: string) => { this.result.cellH = Number(h) || 16; this.result.cellW = Number(w) || 8; return ''; });
    s = s.replace(/\x1b\]10;([^\x07\x1b]*)(?:\x07|\x1b\\)/, (_, c: string) => { this.result.fg = xColor(c); return ''; });
    s = s.replace(/\x1b\]11;([^\x07\x1b]*)(?:\x07|\x1b\\)/, (_, c: string) => { this.result.bg = xColor(c); return ''; });
    let da1 = false;
    s = s.replace(/\x1b\[\?[\d;]*c/, () => { da1 = true; return ''; });
    return { rest: s, da1 };
  }

  /** Strip replies out of an input chunk; returns what is left for key decoding. */
  consume(chunk: string): string {
    if (this.finished) {
      // A slow link answers eventually. Still parse and strip, but hold nothing back, so a real
      // Escape key is never delayed; tell the owner if the answer changes anything.
      const before = JSON.stringify(this.result);
      const { rest } = this.parse(chunk);
      if (JSON.stringify(this.result) !== before) this.onLate?.(this.result);
      return rest.replace(REPLY, '');
    }
    this.buf += chunk;
    const parsed = this.parse(this.buf);
    let s = parsed.rest;
    // Keep an unfinished escape sequence in the buffer; release everything else as keys.
    const tail = /\x1b(?:_G[^\x1b]*|\[[\d;?]*|\][^\x07\x1b]*)?$/.exec(s);
    if (tail && !parsed.da1) { this.buf = tail[0]; s = s.slice(0, tail.index); } else this.buf = '';
    if (parsed.da1) this.finish();
    return s;
  }

  private finish(): void {
    if (this.finished) return;
    this.finished = true;
    if (this.timer) clearTimeout(this.timer);
    this.resolveDone?.();
  }
}
