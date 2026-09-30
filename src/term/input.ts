// Key and mouse decoding from raw stdin bytes.
export type Key =
  | { kind: 'key'; name: string; ctrl?: boolean }
  | { kind: 'wheel'; dir: 'up' | 'down'; x: number; y: number };

const CSI_KEYS: Record<string, string> = {
  A: 'up', B: 'down', C: 'right', D: 'left', H: 'home', F: 'end',
  '1~': 'home', '4~': 'end', '7~': 'home', '8~': 'end', '5~': 'pgup', '6~': 'pgdn', '3~': 'delete',
};

/** Decode one chunk of input into zero or more keys. */
export function decodeKeys(chunk: string): Key[] {
  const keys: Key[] = [];
  let i = 0;
  while (i < chunk.length) {
    const ch = chunk[i]!;
    if (ch === '\x1b') {
      const next = chunk[i + 1];
      if (next === '[' || next === 'O') {
        // CSI / SS3 sequence: find the final byte (0x40-0x7e)
        let j = i + 2;
        while (j < chunk.length && !(chunk.charCodeAt(j) >= 0x40 && chunk.charCodeAt(j) <= 0x7e)) j++;
        if (j >= chunk.length) { keys.push({ kind: 'key', name: 'escape' }); i = chunk.length; break; }
        const body = chunk.slice(i + 2, j + 1);
        i = j + 1;
        const mouse = /^<(\d+);(\d+);(\d+)([Mm])$/.exec(body);
        if (mouse) {
          const b = Number(mouse[1]);
          if (b === 64) keys.push({ kind: 'wheel', dir: 'up', x: Number(mouse[2]), y: Number(mouse[3]) });
          else if (b === 65) keys.push({ kind: 'wheel', dir: 'down', x: Number(mouse[2]), y: Number(mouse[3]) });
          continue;
        }
        const name = CSI_KEYS[body] ?? CSI_KEYS[body.replace(/^1;\d+/, '')];
        if (name) keys.push({ kind: 'key', name });
        continue;
      }
      keys.push({ kind: 'key', name: 'escape' });
      i++;
      continue;
    }
    const code = chunk.charCodeAt(i);
    i++;
    if (ch === '\r' || ch === '\n') keys.push({ kind: 'key', name: 'enter' });
    else if (ch === '\x7f' || ch === '\b') keys.push({ kind: 'key', name: 'backspace' });
    else if (ch === '\t') keys.push({ kind: 'key', name: 'tab' });
    else if (code < 0x20) keys.push({ kind: 'key', name: String.fromCharCode(code + 0x60), ctrl: true });
    else keys.push({ kind: 'key', name: ch });
  }
  return keys;
}
