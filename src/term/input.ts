// Key and mouse decoding from raw stdin bytes.
export interface Mods { shift: boolean; alt: boolean; ctrl: boolean }

export type Key =
  | { kind: 'key'; name: string; ctrl?: boolean; alt?: boolean }
  | ({ kind: 'wheel'; dir: 'up' | 'down' | 'left' | 'right'; x: number; y: number } & Mods)
  /** Button press, drag (motion with a button held, `?1002h`) or release. x and y are 1-based cells. */
  | ({ kind: 'mouse'; action: 'press' | 'drag' | 'release'; button: number; x: number; y: number } & Mods);

const CSI_KEYS: Record<string, string> = {
  A: 'up', B: 'down', C: 'right', D: 'left', H: 'home', F: 'end',
  '1~': 'home', '4~': 'end', '7~': 'home', '8~': 'end', '5~': 'pgup', '6~': 'pgdn', '3~': 'delete',
};

/**
 * Stateful decoder: an escape sequence split across chunks is held until the rest arrives
 * (or `flush()` after a short timeout turns a lone ESC into the Escape key).
 */
export class KeyDecoder {
  private buf = '';

  /** True when the buffer holds an incomplete escape sequence. */
  get pending(): boolean { return this.buf.length > 0; }

  feed(chunk: string): Key[] {
    this.buf += chunk;
    const keys: Key[] = [];
    let i = 0;
    const s = this.buf;
    while (i < s.length) {
      const ch = s[i]!;
      if (ch !== '\x1b') {
        keys.push(plainKey(ch));
        i++;
        continue;
      }
      const next = s[i + 1];
      if (next === undefined) break; // lone ESC: wait for more (or a flush)
      if (next === '\x1b') { keys.push({ kind: 'key', name: 'escape' }); i++; continue; }
      if (next === '[' || next === 'O') {
        let j = i + 2;
        while (j < s.length && !(s.charCodeAt(j) >= 0x40 && s.charCodeAt(j) <= 0x7e)) j++;
        if (j >= s.length) break; // incomplete sequence: wait
        const body = s.slice(i + 2, j + 1);
        i = j + 1;
        const mouse = /^<(\d+);(\d+);(\d+)([Mm])$/.exec(body);
        if (mouse) {
          const m = decodeMouse(Number(mouse[1]), Number(mouse[2]), Number(mouse[3]), mouse[4] === 'm');
          if (m) keys.push(m);
          continue;
        }
        const name = CSI_KEYS[body] ?? CSI_KEYS[body.replace(/^1;\d+/, '')] ?? CSI_KEYS[body.replace(/;\d+~$/, '~')];
        if (name) keys.push({ kind: 'key', name });
        continue;
      }
      // ESC + another character: an Alt-modified key. Reported with `alt` so it is never mistaken for Escape.
      const k = plainKey(next);
      keys.push({ ...k, alt: true });
      i += 2;
    }
    this.buf = s.slice(i);
    return keys;
  }

  /** Resolve what is still buffered: a lone ESC becomes Escape; anything else is dropped. */
  flush(): Key[] {
    const was = this.buf;
    this.buf = '';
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
