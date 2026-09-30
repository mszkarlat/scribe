import { describe, expect, it } from 'vitest';
import { decodeKeys } from '../src/term/input.js';

describe('decodeKeys', () => {
  it('decodes plain, ctrl and special keys', () => {
    expect(decodeKeys('jq ')).toEqual([{ kind: 'key', name: 'j' }, { kind: 'key', name: 'q' }, { kind: 'key', name: ' ' }]);
    expect(decodeKeys('\x03')).toEqual([{ kind: 'key', name: 'c', ctrl: true }]);
    expect(decodeKeys('\x1b[A\x1b[6~\x1bOF\x1b')).toEqual([
      { kind: 'key', name: 'up' }, { kind: 'key', name: 'pgdn' }, { kind: 'key', name: 'end' }, { kind: 'key', name: 'escape' },
    ]);
  });
  it('decodes SGR mouse wheel', () => {
    expect(decodeKeys('\x1b[<64;10;5M\x1b[<65;10;5M\x1b[<0;1;1m')).toEqual([
      { kind: 'wheel', dir: 'up', x: 10, y: 5 }, { kind: 'wheel', dir: 'down', x: 10, y: 5 },
    ]);
  });
});
