import { describe, expect, it } from 'vitest';
import { KeyDecoder, decodeKeys, decodeMouse } from '../src/term/input.js';

const NO_MODS = { shift: false, alt: false, ctrl: false };

describe('decodeKeys', () => {
  it('decodes plain, ctrl and special keys', () => {
    expect(decodeKeys('jq ')).toEqual([{ kind: 'key', name: 'j' }, { kind: 'key', name: 'q' }, { kind: 'key', name: ' ' }]);
    expect(decodeKeys('\x03')).toEqual([{ kind: 'key', name: 'c', ctrl: true }]);
    expect(decodeKeys('\x1b[A\x1b[6~\x1bOF\x1b')).toEqual([
      { kind: 'key', name: 'up' }, { kind: 'key', name: 'pgdn' }, { kind: 'key', name: 'end' }, { kind: 'key', name: 'escape' },
    ]);
  });
  it('holds an escape sequence split across chunks instead of reporting Escape', () => {
    const d = new KeyDecoder();
    expect(d.feed('\x1b[<64;10;5')).toEqual([]);
    expect(d.pending).toBe(true);
    expect(d.feed('Mj')).toEqual([{ kind: 'wheel', dir: 'up', x: 10, y: 5, ...NO_MODS }, { kind: 'key', name: 'j' }]);
    expect(d.feed('\x1b[')).toEqual([]);
    expect(d.feed('A')).toEqual([{ kind: 'key', name: 'up' }]);
  });
  it('turns a lone ESC into Escape only on flush, and reports Alt-keys as alt', () => {
    const d = new KeyDecoder();
    expect(d.feed('\x1b')).toEqual([]);
    expect(d.flush()).toEqual([{ kind: 'key', name: 'escape' }]);
    expect(decodeKeys('\x1bj')).toEqual([{ kind: 'key', name: 'j', alt: true }]);
    expect(decodeKeys('\x1b\x1b')).toEqual([{ kind: 'key', name: 'escape' }, { kind: 'key', name: 'escape' }]);
  });
  it('decodes SGR mouse wheel, including horizontal wheels', () => {
    expect(decodeKeys('\x1b[<64;10;5M\x1b[<65;10;5M\x1b[<66;3;4M\x1b[<67;3;4M')).toEqual([
      { kind: 'wheel', dir: 'up', x: 10, y: 5, ...NO_MODS }, { kind: 'wheel', dir: 'down', x: 10, y: 5, ...NO_MODS },
      { kind: 'wheel', dir: 'left', x: 3, y: 4, ...NO_MODS }, { kind: 'wheel', dir: 'right', x: 3, y: 4, ...NO_MODS },
    ]);
  });
  it('decodes press, drag and release (button-event tracking)', () => {
    expect(decodeKeys('\x1b[<0;3;7M\x1b[<32;9;7M\x1b[<0;12;8m')).toEqual([
      { kind: 'mouse', action: 'press', button: 0, x: 3, y: 7, ...NO_MODS },
      { kind: 'mouse', action: 'drag', button: 0, x: 9, y: 7, ...NO_MODS },
      { kind: 'mouse', action: 'release', button: 0, x: 12, y: 8, ...NO_MODS },
    ]);
  });
  it('keeps modifier bits apart from the button', () => {
    // 4 shift, 8 alt, 16 ctrl: a shift-wheel is still a wheel, a ctrl-drag still a drag.
    expect(decodeMouse(64 | 4, 1, 1, false)).toEqual({ kind: 'wheel', dir: 'up', x: 1, y: 1, shift: true, alt: false, ctrl: false });
    expect(decodeMouse(32 | 16, 2, 2, false)).toEqual({ kind: 'mouse', action: 'drag', button: 0, x: 2, y: 2, shift: false, alt: false, ctrl: true });
    expect(decodeMouse(2 | 8, 2, 2, false)).toEqual({ kind: 'mouse', action: 'press', button: 2, x: 2, y: 2, shift: false, alt: true, ctrl: false });
  });
  it('ignores motion without a button, wheel releases and extra buttons', () => {
    expect(decodeMouse(35, 1, 1, false)).toBeNull();
    expect(decodeMouse(64, 1, 1, true)).toBeNull();
    expect(decodeMouse(128, 1, 1, false)).toBeNull();
    expect(decodeKeys('\x1b[<35;1;1Mj')).toEqual([{ kind: 'key', name: 'j' }]);
  });
});

// ---- review fixes (2026-10-02): terminal replies are never keys; held sequences are bounded ----
import { CapsProbe, LATE_SETTLE_MS } from '../src/term/caps.js';
import { ESC_WAIT_MS, SEQ_WAIT_MS } from '../src/term/input.js';

/** Feed chunks (each at its own time), return the keys and the replies that came out. */
function run(chunks: [string, number][], probe?: CapsProbe): { keys: unknown[]; replies: string[] } {
  const d = new KeyDecoder();
  const keys: unknown[] = [];
  const replies: string[] = [];
  const take = (ks: ReturnType<KeyDecoder['feed']>) => {
    for (const k of ks) {
      if (k.kind === 'reply') { replies.push(k.seq); probe?.reply(k.seq); } else keys.push(k);
    }
  };
  for (const [c, t] of chunks) { take(d.expire(t)); take(d.feed(c, t)); }
  return { keys, replies };
}

const PROBE_REPLIES = ['\x1b_Gi=31;OK\x1b\\', '\x1b[6;21;10t', '\x1b]10;rgb:cdcd/d6d6/f4f4\x07', '\x1b]11;rgb:1e1e/1e1e/2e2e\x1b\\', '\x1b[?62;c'];

describe('terminal replies in the key stream', () => {
  it('swallows APC, OSC, DCS strings and unknown CSI replies whole, never as keys', () => {
    const all = PROBE_REPLIES.join('') + '\x1bP1$r0m\x1b\\';
    expect(run([[all, 0]]).keys).toEqual([]);
    expect(run([[all, 0]]).replies).toEqual([...PROBE_REPLIES, '\x1bP1$r0m\x1b\\']);
    expect(run([['j' + PROBE_REPLIES[0] + 'k', 0]]).keys).toEqual([{ kind: 'key', name: 'j' }, { kind: 'key', name: 'k' }]);
  });
  it('holds a reply split at any byte, and types none of it', () => {
    const all = PROBE_REPLIES.join('');
    for (let cut = 1; cut < all.length; cut++) {
      const probe = new CapsProbe();
      // 30 ms apart: past nothing (the lone-ESC wait applies only to a buffer that is exactly ESC)
      const r = run([[all.slice(0, cut), 0], [all.slice(cut), 30]], probe);
      expect(r.keys, `cut at ${cut}`).toEqual([]);
      expect(probe.result, `cut at ${cut}`).toEqual({ graphics: true, cellW: 10, cellH: 21, fg: '#cdd6f4', bg: '#1e1e2e' });
    }
  });
  it('keeps a reply split between the ESC and the backslash of its terminator (past the Escape wait)', () => {
    const r = run([['\x1b_Gi=31;OK\x1b', 0], ['\\\x1b[?62;c', ESC_WAIT_MS + 50]]);
    expect(r.keys).toEqual([]);
    expect(r.replies).toEqual(['\x1b_Gi=31;OK\x1b\\', '\x1b[?62;c']);
  });
  it('turns only a lone ESC into Escape after the short wait; a partial sequence is kept, then dropped whole', () => {
    const d = new KeyDecoder();
    d.feed('\x1b', 0);
    expect(d.expire(ESC_WAIT_MS - 1)).toEqual([]);
    expect(d.expire(ESC_WAIT_MS)).toEqual([{ kind: 'key', name: 'escape' }]);
    // A mouse report split for longer than the Escape wait still decodes as one report.
    expect(d.feed('\x1b[<65;10', 100)).toEqual([]);
    expect(d.expire(100 + ESC_WAIT_MS + 50)).toEqual([]);
    expect(d.feed(';5M', 100 + ESC_WAIT_MS + 60)).toEqual([{ kind: 'wheel', dir: 'down', x: 10, y: 5, ...NO_MODS }]);
    // Past the long bound it is dropped whole; nothing of it is typed.
    expect(d.feed('\x1b[<0;3', 1000)).toEqual([]);
    expect(d.nextExpiry(1000)).toBe(SEQ_WAIT_MS);
    expect(d.expire(1000 + SEQ_WAIT_MS)).toEqual([]);
    expect(d.pending).toBe(false);
  });
  it('measures the long bound from the start of the held sequence, so typing after Alt-] is not swallowed for ever', () => {
    const d = new KeyDecoder();
    expect(d.feed('\x1b]', 0)).toEqual([]);          // Alt-] or the start of an OSC string
    d.feed('a', 100); d.feed('b', 200);              // held: could still be the string's body
    expect(d.nextExpiry(200)).toBe(SEQ_WAIT_MS - 200);
    expect(d.expire(SEQ_WAIT_MS)).toEqual([]);       // dropped whole
    expect(d.feed('j', SEQ_WAIT_MS + 10)).toEqual([{ kind: 'key', name: 'j' }]);
  });
  it('a string interrupted by another escape sequence is dropped and the sequence still decodes', () => {
    expect(run([['\x1b]11;rgb:1\x1b[A', 0]]).keys).toEqual([{ kind: 'key', name: 'up' }]);
  });
});

describe('capability probe', () => {
  it('parses replies handed over by the decoder and finishes on DA1', async () => {
    const p = new CapsProbe(10_000);
    p.query();
    for (const r of PROBE_REPLIES) expect(p.reply(r)).toBe(true);
    await p.done;
    expect(p.result).toEqual({ graphics: true, cellW: 10, cellH: 21, fg: '#cdd6f4', bg: '#1e1e2e' });
    expect(p.reply('\x1b[1;2R')).toBe(false);
  });
  it('after the timeout, late replies (whole) are reported once, on the late DA1, with every value set', async () => {
    const p = new CapsProbe(5);
    p.query();
    await p.done;
    const calls: unknown[] = [];
    p.onLate = c => calls.push({ ...c });               // copied: the result is updated in place
    expect(run([[PROBE_REPLIES.join(''), 0]], p).keys).toEqual([]);
    expect(calls).toEqual([{ graphics: true, cellW: 10, cellH: 21, fg: '#cdd6f4', bg: '#1e1e2e' }]);
  });
  it('after the timeout, late replies split across chunks are typed as nothing and reported once', async () => {
    const p = new CapsProbe(5);
    p.query();
    await p.done;
    const calls: unknown[] = [];
    p.onLate = c => calls.push({ ...c });
    const r = run([['\x1b_Gi=31;O', 0], ['K\x1b\\', 40], ['\x1b[6;21;10t\x1b]11;rgb:1e1e/1e', 60], ['1e/2e2e\x1b\\', 90]], p);
    expect(r.keys).toEqual([]);
    expect(calls).toEqual([]);                          // no DA1 yet: waits for the rest
    await new Promise(res => setTimeout(res, LATE_SETTLE_MS + 50));
    expect(calls).toEqual([{ graphics: true, cellW: 10, cellH: 21, fg: null, bg: '#1e1e2e' }]);
  });
  it('resolves done exactly once, on the timeout when nothing answers', async () => {
    const p = new CapsProbe(5);
    let n = 0;
    void p.done.then(() => n++);
    p.query();
    await p.done;
    p.reply('\x1b[?62;c');
    await new Promise(r => setTimeout(r, 20));
    expect(n).toBe(1);
  });
});

// Review fix (2026-10-16): without bracketed paste, pasted text ran as commands (`q` quit, `e` edited).
describe('bracketed paste', () => {
  it('delivers a paste as one item, never as keys', () => {
    expect(decodeKeys('\x1b[200~eq\nmore\x1b[201~')).toEqual([{ kind: 'paste', text: 'eq\nmore' }]);
    expect(decodeKeys('j\x1b[200~q\x1b[201~k').map(k => k.kind)).toEqual(['key', 'paste', 'key']);
  });
  it('holds a paste split across reads until the end marker arrives', () => {
    const d = new KeyDecoder();
    expect(d.feed('\x1b[200~hel')).toEqual([]);
    expect(d.feed('lo\x1b[201~')).toEqual([{ kind: 'paste', text: 'hello' }]);
  });
});
