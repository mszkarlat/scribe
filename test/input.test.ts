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
