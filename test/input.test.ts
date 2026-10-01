import { describe, expect, it } from 'vitest';
import { KeyDecoder, decodeKeys } from '../src/term/input.js';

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
    expect(d.feed('Mj')).toEqual([{ kind: 'wheel', dir: 'up', x: 10, y: 5 }, { kind: 'key', name: 'j' }]);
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
  it('decodes SGR mouse wheel', () => {
    expect(decodeKeys('\x1b[<64;10;5M\x1b[<65;10;5M\x1b[<0;1;1m')).toEqual([
      { kind: 'wheel', dir: 'up', x: 10, y: 5 }, { kind: 'wheel', dir: 'down', x: 10, y: 5 },
    ]);
  });
});
