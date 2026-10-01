// Key and mouse decoding from raw stdin bytes.
export type Key =
  | { kind: 'key'; name: string; ctrl?: boolean; alt?: boolean }
  | { kind: 'wheel'; dir: 'up' | 'down'; x: number; y: number };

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
          const b = Number(mouse[1]) & ~0x1c; // ignore shift/alt/ctrl modifier bits
          if (b === 64) keys.push({ kind: 'wheel', dir: 'up', x: Number(mouse[2]), y: Number(mouse[3]) });
          else if (b === 65) keys.push({ kind: 'wheel', dir: 'down', x: Number(mouse[2]), y: Number(mouse[3]) });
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
