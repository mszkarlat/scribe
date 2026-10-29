// Key and mouse decoding from raw stdin bytes.
export interface Mods { shift: boolean; alt: boolean; ctrl: boolean }

export type Key =
  | { kind: 'key'; name: string; ctrl?: boolean; alt?: boolean }
  | ({ kind: 'wheel'; dir: 'up' | 'down' | 'left' | 'right'; x: number; y: number } & Mods)
  /** Button press, drag (motion with a button held, `?1002h`) or release. x and y are 1-based cells. */
  | ({ kind: 'mouse'; action: 'press' | 'drag' | 'release'; button: number; x: number; y: number } & Mods)
  /**
   * Something the terminal sent that is not a key: a complete APC, OSC, DCS, PM or SOS string, or
   * a CSI sequence that names no key (cursor and cell-size reports, device attributes). Never typed;
   * the capability probe reads its replies from these.
   */
  | { kind: 'reply'; seq: string }
  /** Text pasted with bracketed paste on: typed into a prompt, never run as commands. */
  | { kind: 'paste'; text: string };

const CSI_KEYS: Record<string, string> = {
  A: 'up', B: 'down', C: 'right', D: 'left', H: 'home', F: 'end',
  '1~': 'home', '4~': 'end', '7~': 'home', '8~': 'end', '5~': 'pgup', '6~': 'pgdn', '3~': 'delete',
};

/** How long a lone ESC waits for the rest of a sequence before it counts as the Escape key (ms). */
export const ESC_WAIT_MS = 50;
/**
 * How long any other unfinished sequence (a partial CSI, mouse report or terminal string) is held,
 * counted from its first byte (ms). Past that it is dropped whole: never typed.
 */
export const SEQ_WAIT_MS = 500;
/** A terminal string longer than this is not a reply we wait for: it is dropped. */
const MAX_HELD = 4096;
/** A paste longer than this is cut there (the rest is discarded, never read as keys): a pager has only the search prompt to paste into. */
const MAX_PASTE = 65536;
const PASTE_START = '\x1b[200~';
const PASTE_END = '\x1b[201~';
/** A paste still arriving is given this long after its last chunk; then what has arrived is the paste. */
const PASTE_WAIT_MS = 2000;

/** Length of the longest start of the paste end marker that `s` ends with (0 when none). */
function partialEnd(s: string): number {
  for (let n = PASTE_END.length - 1; n > 0; n--) if (s.endsWith(PASTE_END.slice(0, n))) return n;
  return 0;
}

/** ESC + one of these opens a string (APC, OSC, DCS, PM, SOS) ended by BEL or ESC \\. */
const STRING_INTRO = new Set(['_', ']', 'P', '^', 'X']);

/**
 * Stateful decoder. An escape sequence split across chunks is held until the rest arrives.
 * `expire(now)` resolves what is held once its wait is over: a buffer that is exactly a lone ESC
 * becomes Escape after `ESC_WAIT_MS`; anything else is dropped whole after `SEQ_WAIT_MS`.
 * Terminal replies (strings, unknown CSI) come out as `reply` items, never as keys, whole or split.
 */
export class KeyDecoder {
  private buf = '';
  /** When the sequence now held began (the clock of `feed`). */
  private since = 0;
  /** Inside a paste longer than MAX_PASTE: the rest is dropped up to its end marker, never read as keys. */
  private discarding = false;
  /** When the last chunk arrived: a paste in progress, and discard mode, are timed from here. */
  private lastFeed = 0;

  /** True when the buffer holds an incomplete escape sequence. */
  get pending(): boolean { return this.buf.length > 0; }

  feed(chunk: string, now = Date.now()): Key[] {
    const had = this.buf.length > 0;
    this.lastFeed = now;
    this.buf += chunk;
    const keys: Key[] = [];
    let i = 0;
    const s = this.buf;
    if (this.discarding) {
      i = this.skipPaste(s, 0);
      if (i < 0) { this.since = now; return keys; }
    }
    while (i < s.length) {
      const ch = s[i]!;
      if (ch !== '\x1b') {
        keys.push(plainKey(ch));
        i++;
        continue;
      }
      const next = s[i + 1];
      if (next === undefined) break; // lone ESC: wait for more (or expire)
      if (next === '\x1b') { keys.push({ kind: 'key', name: 'escape' }); i++; continue; }
      if (STRING_INTRO.has(next)) {
        // A terminal string: up to BEL or ST (ESC \\). ESC followed by anything else cancels the
        // string (it is dropped) and starts a new sequence there.
        let j = i + 2;
        let end = -1;
        let cancelled = false;
        while (j < s.length) {
          const c = s[j]!;
          if (c === '\x07') { end = j + 1; break; }
          if (c === '\x1b') {
            if (j + 1 >= s.length) break; // ESC at the end: maybe the start of ST
            if (s[j + 1] === '\\') { end = j + 2; break; }
            cancelled = true; break;
          }
          j++;
        }
        if (cancelled) { i = j; continue; }
        if (end < 0) {
          if (s.length - i > MAX_HELD) { i = s.length; break; } // runaway: drop it
          break; // incomplete: wait
        }
        keys.push({ kind: 'reply', seq: s.slice(i, end) });
        i = end;
        continue;
      }
      if (next === '[' || next === 'O') {
        let j = i + 2;
        while (j < s.length && !(s.charCodeAt(j) >= 0x40 && s.charCodeAt(j) <= 0x7e)) j++;
        if (j >= s.length) { if (s.length - i > MAX_HELD) i = s.length; break; } // incomplete: wait, unless it is runaway
        const body = s.slice(i + 2, j + 1);
        const whole = s.slice(i, j + 1);
        if (body === '200~') {
          // A paste: everything up to the end marker, held until it has all arrived.
          const end = s.indexOf(PASTE_END, j + 1);
          if (end < 0) {
            if (s.length - (j + 1) - partialEnd(s) <= MAX_PASTE) break;
            // Too long: deliver what fits and drop the rest. Dropping it as keys would type it
            // (a copied document can hold `q`, `e` or `f`).
            keys.push({ kind: 'paste', text: s.slice(j + 1, j + 1 + MAX_PASTE) });
            this.skipPaste(s, j + 1 + MAX_PASTE);
            this.since = now;
            return keys;
          }
          keys.push({ kind: 'paste', text: s.slice(j + 1, end) });
          i = end + PASTE_END.length;
          continue;
        }
        i = j + 1;
        const mouse = /^<(\d+);(\d+);(\d+)([Mm])$/.exec(body);
        if (mouse) {
          const m = decodeMouse(Number(mouse[1]), Number(mouse[2]), Number(mouse[3]), mouse[4] === 'm');
          if (m) keys.push(m);
          continue;
        }
        const name = CSI_KEYS[body] ?? CSI_KEYS[body.replace(/^1;\d+/, '')] ?? CSI_KEYS[body.replace(/;\d+~$/, '~')];
        keys.push(name ? { kind: 'key', name } : { kind: 'reply', seq: whole });
        continue;
      }
      // ESC + another character: an Alt-modified key. Reported with `alt` so it is never mistaken for Escape.
      const k = plainKey(next);
      keys.push({ ...k, alt: true });
      i += 2;
    }
    this.buf = s.slice(i);
    // The wait is measured from the first byte of the sequence now held: a continuing sequence
    // keeps its start time, a new one (or one after decoded input) starts the clock again.
    if (this.buf && (!had || i > 0)) this.since = now;
    return keys;
  }

  /**
   * Skip the rest of an oversized paste. Returns the index after its end marker, or -1 when the
   * marker has not arrived: then only a possible start of it is held, and the rest is dropped.
   */
  private skipPaste(s: string, from: number): number {
    const end = s.indexOf(PASTE_END, from);
    if (end >= 0) { this.discarding = false; return end + PASTE_END.length; }
    this.discarding = true;
    this.buf = s.slice(s.length - partialEnd(s));
    return -1;
  }

  /**
   * Milliseconds from `now` until `expire` would act on what is held; null when nothing is. A
   * paste in progress waits PASTE_WAIT_MS from its last chunk, not SEQ_WAIT_MS from its first byte:
   * a long paste arrives in many chunks, and a 500 ms re-layout in between must not end it. Discard
   * mode with nothing held ends after SEQ_WAIT_MS of silence, so keys are never swallowed for good.
   */
  nextExpiry(now = Date.now()): number | null {
    if (this.discarding && !this.buf) return Math.max(0, this.lastFeed + SEQ_WAIT_MS - now);
    if (!this.buf) return null;
    if (this.buf.startsWith(PASTE_START)) return Math.max(0, this.lastFeed + PASTE_WAIT_MS - now);
    return Math.max(0, this.since + (this.buf === '\x1b' ? ESC_WAIT_MS : SEQ_WAIT_MS) - now);
  }

  /**
   * Resolve what is held if its wait is over: a lone ESC becomes Escape; a paste that stalled is
   * delivered as it stands and the rest of it, whenever it arrives, is still discarded; anything
   * else is dropped.
   */
  expire(now = Date.now()): Key[] {
    const left = this.nextExpiry(now);
    if (left === null || left > 0) return [];
    if (this.buf.startsWith(PASTE_START)) {
      const text = this.buf.slice(PASTE_START.length, PASTE_START.length + MAX_PASTE);
      this.buf = '';
      this.discarding = true;
      this.lastFeed = now;
      return [{ kind: 'paste', text }];
    }
    return this.flush();
  }

  /** Resolve what is buffered now: a lone ESC becomes Escape; anything else is dropped, discard mode included. */
  flush(): Key[] {
    const was = this.buf;
    this.buf = '';
    this.discarding = false;
    return was === '\x1b' ? [{ kind: 'key', name: 'escape' }] : [];
  }
}

const WHEEL_DIRS = ['up', 'down', 'left', 'right'] as const;

/**
 * One SGR mouse report (`CSI < b ; x ; y M|m`). Bits of `b`: 0-1 button (3 = none), 4 shift,
 * 8 alt, 16 ctrl, 32 motion, 64 wheel, 128 extra buttons. `m` marks a release.
 */
export function decodeMouse(b: number, x: number, y: number, release: boolean): Key | null {
  const mods: Mods = { shift: !!(b & 4), alt: !!(b & 8), ctrl: !!(b & 16) };
  const button = b & 3;
  if (b & 128) return null; // buttons 8-11 (back/forward): not used
  if (b & 64) {
    if (release) return null;
    return { kind: 'wheel', dir: WHEEL_DIRS[button]!, x, y, ...mods };
  }
  if (b & 32) {
    if (button === 3) return null; // motion with no button (only sent under ?1003h)
    return { kind: 'mouse', action: 'drag', button, x, y, ...mods };
  }
  if (release) return { kind: 'mouse', action: 'release', button, x, y, ...mods };
  if (button === 3) return null;
  return { kind: 'mouse', action: 'press', button, x, y, ...mods };
}

function plainKey(ch: string): Key & { kind: 'key' } {
  const code = ch.charCodeAt(0);
  if (ch === '\r' || ch === '\n') return { kind: 'key', name: 'enter' };
  if (ch === '\x7f' || ch === '\b') return { kind: 'key', name: 'backspace' };
  if (ch === '\t') return { kind: 'key', name: 'tab' };
  if (code < 0x20) return { kind: 'key', name: String.fromCharCode(code + 0x60), ctrl: true };
  return { kind: 'key', name: ch };
}

/** Decode one self-contained chunk (tests and simple callers). */
export function decodeKeys(chunk: string): Key[] {
  const d = new KeyDecoder();
  return [...d.feed(chunk), ...d.flush()];
}
