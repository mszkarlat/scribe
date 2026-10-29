// `d` on a file shown as code: removed lines put back as red rows above where they were.
import { describe, expect, it } from 'vitest';
import { parseCode } from '../src/document.js';
import { layout, type Line } from '../src/layout/index.js';
import { exactLines } from '../src/nav/anchor.js';
import { diffLines, splitLines } from '../src/nav/diff.js';
import { withRemoved } from '../src/nav/removed.js';
import { findMatches } from '../src/nav/search.js';
import { selectionText } from '../src/nav/select.js';
import { stripAnsi } from './helpers.js';

const WIDTH = 40;

function view(oldSource: string, newSource: string, wrap = true) {
  const lines = layout(parseCode(newSource, 'text'), { width: WIDTH, wrap });
  const hunks = diffLines(oldSource, newSource).hunks;
  return withRemoved(lines, hunks, splitLines(oldSource), { width: WIDTH, wrap, margin: 2 });
}

/** Each row as its plain text, prefixed with its mark: `-`, `+` or a space. */
function rows(v: ReturnType<typeof view>): string[] {
  return v.lines.slice(1).map((l: Line, k) => {
    const mark = v.marks.rows.get(k + 1);
    const sign = mark === 'removed' ? '-' : mark === 'added' ? '+' : ' ';
    return `${sign}${stripAnsi(l.text).trim()}`;
  });
}

describe('removed rows in d', () => {
  it('puts a replaced line above its replacement', () => {
    const v = view('a\nb\nc\n', 'a\nB\nc\n');
    expect(rows(v)).toEqual([' a', '-b', '+B', ' c']);
    expect(v.marks.targets).toEqual([{ first: 2, last: 3 }]);
  });

  it('puts deleted lines above the line after the gap, and at the end for a deletion at the end', () => {
    expect(rows(view('a\nb\nc\nd\n', 'a\nd\n'))).toEqual([' a', '-b', '-c', ' d']);
    expect(rows(view('a\nb\nc\n', 'a\n'))).toEqual([' a', '-b', '-c']);
  });

  it('shows a removed blank line as a row of its own', () => {
    const v = view('a\n\nb\n', 'a\nb\n');
    expect(rows(v)).toEqual([' a', '-', ' b']);
  });

  it('opens e on a removed row at the line it sat above, or the last line after a deletion at the end', () => {
    expect([...view('a\nb\nc\n', 'a\nB\nc\n').editAt]).toEqual([[2, 2]]);
    expect([...view('a\nb\nc\n', 'a\n').editAt]).toEqual([[2, 1], [3, 1]]);
  });

  it('wraps a long removed line like code, its continuation rows marked too', () => {
    const long = 'x'.repeat(60);
    const v = view(`a\n${long}\n`, 'a\n');
    expect(v.lines.length).toBe(4); // top blank, a, two rows of the removed line
    expect(v.lines[3]!.code?.cont).toBe(true);
    expect(v.marks.rows.get(2)).toBe('removed');
    expect(v.marks.rows.get(3)).toBe('removed');
  });

  it('keeps every current row on its own source line', () => {
    const v = view('a\nb\nc\nd\n', 'a\nB\nd\ne\n');
    const exact = exactLines(v.lines);
    const shown = v.lines.map((l, i) => [stripAnsi(l.text).trim(), exact[i]]);
    expect(shown).toEqual([['', null], ['a', 1], ['b', null], ['c', null], ['B', 2], ['d', 3], ['e', 4]]);
  });

  it('lets search find and copy take the text of removed rows', () => {
    const v = view('a\nold text\nc\n', 'a\nnew text\nc\n');
    expect(findMatches(v.lines, 'old').map(m => m.line)).toEqual([2]);
    const copied = selectionText(v.lines, { anchor: { line: 1, col: 0 }, head: { line: 4, col: WIDTH } });
    expect(copied).toBe('a\nold text\nnew text\nc');
  });

  it('scrolls removed rows sideways with the code in no-wrap mode', () => {
    const v = view('a\nb\n', 'a\n', false);
    const removed = v.lines[2]!;
    expect(removed.scrollFrom).toBe(2);
    expect(removed.block).toBe(v.lines[1]!.block);
  });
});
