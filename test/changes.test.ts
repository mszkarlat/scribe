// Phase 6: jump to change. The line diff, the mapping from hunks to rendered rows for every block
// kind, the status wording, and stepping between changes.
import { describe, expect, it } from 'vitest';
import { parseMarkdown } from '../src/document.js';
import { layout, type Line } from '../src/layout/index.js';
import { stripAnsi } from '../src/style/text.js';
import { diffArrays, diffLines, mapOldLine, splitLines, type Hunk } from '../src/nav/diff.js';
import { changeMarks, changeStatus, countText, noMarksMessage, stepMessage, stepTarget, summarize, whereOf, type MarkKind } from '../src/nav/changes.js';
import { renderRow } from '../src/nav/row.js';
import { theme } from '../src/style/theme.js';
import { anchorAt, topFor } from '../src/nav/anchor.js';

const lines = (n: number, f = (i: number) => `line ${i + 1}`) => Array.from({ length: n }, (_, i) => f(i));
const text = (arr: string[]) => arr.join('\n') + '\n';
/** Apply hunks to `a`, to check they really turn `a` into `b`. */
function apply(a: string[], b: string[], hunks: Hunk[]): string[] {
  const out: string[] = [];
  let i = 0;
  for (const h of hunks) {
    while (i < h.oldStart - 1) out.push(a[i++]!);
    i += h.oldCount;
    out.push(...b.slice(h.newStart - 1, h.newStart - 1 + h.newCount));
  }
  while (i < a.length) out.push(a[i++]!);
  return out;
}

describe('line diff', () => {
  it('reports nothing for identical content (and ignores CR LF vs LF)', () => {
    expect(diffLines('a\nb\n', 'a\nb\n').hunks).toEqual([]);
    expect(diffLines('a\r\nb\r\n', 'a\nb\n').hunks).toEqual([]);
    expect(splitLines('')).toEqual([]);
    expect(splitLines('a\nb\n')).toEqual(['a', 'b']);
  });

  it('gives separate hunks for separate edits', () => {
    const a = lines(1000);
    const b = a.slice();
    b[9] = 'edited 10';
    b[899] = 'edited 900';
    const { hunks, exact } = diffArrays(a, b);
    expect(exact).toBe(true);
    expect(hunks).toEqual([
      { oldStart: 10, oldCount: 1, newStart: 10, newCount: 1 },
      { oldStart: 900, oldCount: 1, newStart: 900, newCount: 1 },
    ]);
  });

  it('reports insertions with new line numbers', () => {
    const a = lines(20);
    const b = [...a.slice(0, 5), 'new A', 'new B', ...a.slice(5)];
    expect(diffArrays(a, b).hunks).toEqual([{ oldStart: 6, oldCount: 0, newStart: 6, newCount: 2 }]);
  });

  it('reports deletions as a point in the new file, at the start, middle and end', () => {
    const a = lines(10);
    expect(diffArrays(a, a.slice(2)).hunks).toEqual([{ oldStart: 1, oldCount: 2, newStart: 1, newCount: 0 }]);
    expect(diffArrays(a, [...a.slice(0, 4), ...a.slice(7)]).hunks).toEqual([{ oldStart: 5, oldCount: 3, newStart: 5, newCount: 0 }]);
    expect(diffArrays(a, a.slice(0, 8)).hunks).toEqual([{ oldStart: 9, oldCount: 2, newStart: 9, newCount: 0 }]);
  });

  it('handles a whole-file replacement, an emptied file and a refilled one', () => {
    const a = lines(50);
    const b = lines(30, i => `other ${i}`);
    expect(diffArrays(a, b).hunks).toEqual([{ oldStart: 1, oldCount: 50, newStart: 1, newCount: 30 }]);
    expect(diffLines(text(a), '').hunks).toEqual([{ oldStart: 1, oldCount: 50, newStart: 1, newCount: 0 }]);
    expect(diffLines('', text(b)).hunks).toEqual([{ oldStart: 1, oldCount: 0, newStart: 1, newCount: 30 }]);
  });

  it('trims a common prefix and suffix around a change of repeated lines', () => {
    const a = ['x', 'y', 'y', 'y', 'z'];
    const b = ['x', 'y', 'y', 'z'];
    const { hunks } = diffArrays(a, b);
    expect(hunks).toHaveLength(1);
    expect(hunks[0]!.oldCount - hunks[0]!.newCount).toBe(1);
    expect(apply(a, b, hunks)).toEqual(b);
  });

  it('produces hunks that turn the old lines into the new ones (random edits)', () => {
    let seed = 7;
    const rnd = () => ((seed = (seed * 1103515245 + 12345) % 2 ** 31) / 2 ** 31);
    for (let round = 0; round < 50; round++) {
      const a = lines(60 + Math.floor(rnd() * 60), i => `l${Math.floor(rnd() * 15)}-${i % 7}`);
      const b = a.slice();
      for (let e = 0; e < 8; e++) {
        const at = Math.floor(rnd() * b.length);
        const op = rnd();
        if (op < 0.33) b.splice(at, 1);
        else if (op < 0.66) b.splice(at, 0, `ins ${e}`);
        else b[at] = `mod ${e}`;
      }
      const { hunks } = diffArrays(a, b);
      expect(apply(a, b, hunks)).toEqual(b);
      // Hunks are separated by at least one unchanged line and ordered.
      for (let k = 1; k < hunks.length; k++) expect(hunks[k]!.oldStart).toBeGreaterThan(hunks[k - 1]!.oldStart + hunks[k - 1]!.oldCount - 1);
    }
  });

  it('is fast on 10,000 lines with scattered edits', () => {
    const a = lines(10_000, i => `${i % 50 === 0 ? '' : 'Some prose on line'} ${i}`);
    const b = a.slice();
    for (let i = 137; i < b.length; i += 397) b[i] = `edited ${i}`;
    b.splice(5000, 3);
    b.splice(7000, 0, 'inserted one', 'inserted two');
    const times: number[] = [];
    let hunks: Hunk[] = [];
    for (let r = 0; r < 5; r++) {
      const t0 = performance.now();
      hunks = diffArrays(a, b).hunks;
      times.push(performance.now() - t0);
    }
    times.sort((p, q) => p - q);
    expect(hunks.length).toBeGreaterThanOrEqual(25);
    expect(apply(a, b, hunks)).toEqual(b);
    expect(times[2]!).toBeLessThan(50);
  });

  it('falls back to one region, quickly, when the inputs differ almost everywhere', () => {
    // Interleaved: every other line differs, so the edit distance is about the whole file.
    const a = lines(10_000, i => (i % 2 ? `same ${i}` : `old ${i}`));
    const b = lines(10_000, i => (i % 2 ? `same ${i}` : `new ${i}`));
    b[0] = a[0]!;
    b[9999] = a[9999]!;
    const t0 = performance.now();
    const d = diffArrays(a, b);
    const ms = performance.now() - t0;
    expect(d.exact).toBe(false);
    expect(d.hunks).toEqual([{ oldStart: 3, oldCount: 9997, newStart: 3, newCount: 9997 }]); // line 2 is common too
    expect(ms).toBeLessThan(500);
  });

  it('maps old lines to new ones across hunks (for the reading anchor)', () => {
    const hunks: Hunk[] = [
      { oldStart: 3, oldCount: 0, newStart: 3, newCount: 5 },  // 5 inserted before old line 3
      { oldStart: 10, oldCount: 2, newStart: 15, newCount: 0 }, // old 10-11 deleted
    ];
    expect(mapOldLine(hunks, 2)).toBe(2);
    expect(mapOldLine(hunks, 3)).toBe(8);
    expect(mapOldLine(hunks, 10)).toBe(15);
    expect(mapOldLine(hunks, 12)).toBe(15);
    expect(mapOldLine(hunks, 20)).toBe(23);
  });
});

const lay = (md: string, width = 60, opts: Parameters<typeof layout>[1] extends infer O ? Partial<O> : never = {}): Line[] =>
  layout(parseMarkdown(md), { width, color: false, ...opts });
const rowsOf = (ls: Line[], s: string) => ls.flatMap((l, i) => (stripAnsi(l.text).includes(s) ? [i] : []));
/** Marked rows as [row text, kind] for readable expectations. */
function marked(oldMd: string, newMd: string, opts = {}): [string, MarkKind][] {
  const ls = lay(newMd, 60, opts);
  const m = changeMarks(ls, diffLines(oldMd, newMd).hunks);
  return [...m.rows].sort((p, q) => p[0] - q[0]).map(([i, k]) => [stripAnsi(ls[i]!.text).trim(), k]);
}

describe('hunks to rows', () => {
  it('code: only the changed line is marked, with its soft-wrap rows', () => {
    const old = '# T\n\n```text\none\ntwo\nthree\n```\n';
    expect(marked(old, old.replace('two', 'TWO'))).toEqual([[expect.stringContaining('TWO'), 'change']]);
    const long = old.replace('two', 'TWO ' + 'x'.repeat(80));
    const r = marked(old, long);
    expect(r.length).toBeGreaterThan(1);
    expect(r.every(([, k]) => k === 'change')).toBe(true);
    expect(r.some(([t]) => t.includes('↳'))).toBe(true);
    expect(r.some(([t]) => t.includes('one') || t.includes('three'))).toBe(false);
  });

  it('code: a deleted line marks the row below it', () => {
    const old = '```text\none\ntwo\nthree\n```\n';
    expect(marked(old, old.replace('two\n', ''))).toEqual([[expect.stringContaining('three'), 'above']]);
  });

  it('paragraph and list item: the whole block is marked', () => {
    const para = 'First para.\n\n' + 'Line A of a long paragraph\nline B\nline C.\n\nLast.\n';
    const r = marked(para, para.replace('line B', 'line B edited'));
    expect(r.length).toBe(1);
    expect(r[0]![0]).toContain('line B edited');
    const list = '- one\n- two\n- three\n';
    expect(marked(list, list.replace('two', 'TWO'))).toEqual([[expect.stringContaining('TWO'), 'change']]);
  });

  it('a line removed from inside a paragraph marks the paragraph as changed', () => {
    const para = 'Para line one\nline two\nline three\n\nAfter.\n';
    expect(marked(para, para.replace('line two\n', ''))).toEqual([[expect.stringContaining('line one'), 'change']]);
  });

  it('table: every row of the table', () => {
    const t = 'Intro.\n\n| a | b |\n|---|---|\n| 1 | 2 |\n| 3 | 4 |\n\nAfter.\n';
    const ls = lay(t.replace('| 3 |', '| X |'));
    const tableRows = ls.flatMap((l, i) => (l.kind === 'table' ? [i] : []));
    const m = changeMarks(ls, diffLines(t, t.replace('| 3 |', '| X |')).hunks);
    expect([...m.rows.keys()].sort((p, q) => p - q)).toEqual(tableRows);
  });

  it('blockquote and front matter: the block', () => {
    const q = 'Intro.\n\n> quoted one\n> quoted two\n\nAfter.\n';
    expect(marked(q, q.replace('quoted two', 'quoted 2'))).toEqual([[expect.stringContaining('quoted one'), 'change']]);
    const fm = '---\ntitle: a\ntags: b\n---\n\n# H\n';
    const r = marked(fm, fm.replace('tags: b', 'tags: c'));
    expect(r.length).toBeGreaterThan(2);
    expect(r.every(([, k]) => k === 'change')).toBe(true);
    expect(r.some(([t]) => t.includes('tags: c'))).toBe(true);
    expect(r.some(([t]) => t.includes('H'))).toBe(false);
  });

  it('mermaid fence: its image rows (placeholder rows keep their cells, marker in column 0)', () => {
    const md = '# D\n\n```mermaid\ngraph TD\n  A --> B\n```\n\nAfter.\n';
    const diagram = () => ({ state: 'ready' as const, placement: { imageId: 7, cols: 10, rows: 3 } });
    const next = md.replace('A --> B', 'A --> C');
    const ls = lay(next, 60, { diagram, color: true });
    const m = changeMarks(ls, diffLines(md, next).hunks);
    const rows = [...m.rows.keys()];
    expect(rows.length).toBe(3);
    expect(rows.every(i => ls[i]!.kind === 'diagram')).toBe(true);
    const out = renderRow(ls[rows[0]!]!, { gutter: { glyph: '▎', style: theme.changeMark } });
    expect(out.startsWith('\x1b[32m▎\x1b[0m ')).toBe(true);
    expect(out.slice(out.indexOf('\x1b[0m') + 4)).toBe(ls[rows[0]!]!.text.slice(1));
  });

  it('a change that renders nothing (blank lines) marks the next row', () => {
    const md = 'One.\n\nTwo.\n';
    expect(marked(md, 'One.\n\n\n\nTwo.\n')).toEqual([['Two.', 'above']]);
  });

  it('a deletion at the very start and at the very end', () => {
    const md = 'Gone.\n\nOne.\n\nTwo.\n\nGone too.\n';
    expect(marked(md, 'One.\n\nTwo.\n\nGone too.\n')).toEqual([['One.', 'above']]);
    expect(marked(md, 'Gone.\n\nOne.\n\nTwo.\n')).toEqual([['Two.', 'below']]);
  });

  it('no-wrap mode marks the same source rows', () => {
    const old = '```text\nshort\n' + 'y'.repeat(120) + '\n```\n';
    const next = old.replace('short', 'SHORT');
    expect(marked(old, next, { wrap: false })).toEqual([[expect.stringContaining('SHORT'), 'change']]);
  });

  it('targets are one per place, sorted, and two hunks in one block merge', () => {
    const md = 'Para one\nline two\nline three\n\n' + lines(30, i => `Filler ${i}.`).join('\n\n') + '\n\nEnd.\n';
    const next = md.replace('Para one', 'Para 1').replace('line three', 'line 3').replace('End.', 'The end.');
    const ls = lay(next);
    const m = changeMarks(ls, diffLines(md, next).hunks);
    expect(m.targets).toHaveLength(2);
    expect(m.targets[0]!.first).toBe(rowsOf(ls, 'Para 1')[0]);
    expect(m.targets[1]!.first).toBe(rowsOf(ls, 'The end.')[0]);
  });

  it('an empty document has nothing to mark', () => {
    expect(changeMarks(lay(''), diffLines('a\n', '').hunks)).toEqual({ rows: new Map(), targets: [] });
  });
});

describe('the reading anchor across an edit above the screen', () => {
  it('keeps the same paragraph at the top when lines are inserted above it', () => {
    const md = lines(40, i => `Para ${i}.`).join('\n\n') + '\n';
    const next = 'New first.\n\nAnother new.\n\n' + md;
    const a = lay(md);
    const top = rowsOf(a, 'Para 20.')[0]!;
    const anchor = anchorAt(a, top)!;
    const hunks = diffLines(md, next).hunks;
    const b = lay(next);
    expect(stripAnsi(b[topFor(b, { ...anchor, line: mapOldLine(hunks, anchor.line) })]!.text)).toContain('Para 20.');
    // Without the mapping the old line number points at other text.
    expect(stripAnsi(b[topFor(b, anchor)]!.text)).not.toContain('Para 20.');
  });
});

describe('status wording', () => {
  const s = (changed: number, removed: number) => ({ changed, removed });
  it('counts in words, singular and plural', () => {
    expect(countText(s(1, 0))).toBe('1 line changed');
    expect(countText(s(3, 0))).toBe('3 lines changed');
    expect(countText(s(0, 1))).toBe('1 line removed');
    expect(countText(s(0, 2))).toBe('2 lines removed');
    expect(countText(s(1, 2))).toBe('1 line changed, 2 removed');
    expect(countText(s(12_345, 0))).toBe('12,345 lines changed');
    expect(summarize([{ oldStart: 1, oldCount: 3, newStart: 1, newCount: 1 }, { oldStart: 9, oldCount: 0, newStart: 7, newCount: 2 }])).toEqual(s(3, 2));
  });

  it('says where the change is when it is not on screen', () => {
    const t = [{ first: 50, last: 52 }];
    expect(whereOf(t, 0, 23)).toBe('below');
    expect(whereOf(t, 60, 23)).toBe('above');
    expect(whereOf(t, 40, 23)).toBe('');
    expect(whereOf([{ first: 1, last: 1 }, { first: 90, last: 90 }], 40, 23)).toBe('above and below');
    expect(whereOf([], 0, 23)).toBe('');
  });

  it('fits the width, dropping the time first, then the wording, then the counts', () => {
    const n = { lead: 'updated 12:03:07', short: 'updated', summary: s(3, 2), where: 'below' as const };
    expect(changeStatus(n, 80)).toBe('updated 12:03:07, 3 lines changed, 2 removed below');
    expect(changeStatus(n, 45)).toBe('updated, 3 lines changed, 2 removed below');
    expect(changeStatus(n, 36)).toBe('updated, 3 changed, 2 removed below');
    expect(changeStatus(n, 25)).toBe('updated, changes below');
    expect(changeStatus(n, 10)).toBe('updated');
    expect(changeStatus(n, 4)).toBe('upda');
    expect(changeStatus({ ...n, summary: s(1, 0), where: '' }, 80)).toBe('updated 12:03:07, 1 line changed');
    expect(changeStatus({ ...n, summary: s(0, 2), where: 'above' }, 80)).toBe('updated 12:03:07, 2 lines removed above');
    expect(changeStatus({ ...n, summary: null, where: '' }, 80)).toBe('updated 12:03:07, no changes');
  });

  it('fits an 80-column bar with a file name and a badge', () => {
    // " notes.md " + " JUMP " + " 100%  ?:help  q:quit " leaves 80 - 38 - 2 = 40 cells.
    const n = { lead: 'updated 12:03:07', short: 'updated', summary: s(3, 0), where: 'below' as const };
    expect(changeStatus(n, 40)).toBe('updated 12:03:07, 3 lines changed below');
  });

  it('never drops an editor outcome for the counts', () => {
    const lead = 'editor "fake-editor" was killed (SIGINT); edited';
    const n = { lead, short: lead, summary: s(1, 0), where: '' as const };
    expect(changeStatus(n, 80)).toBe(`${lead}, 1 line changed`);
    expect(changeStatus(n, 50)).toBe(lead);
  });
});

describe('stepping between changes', () => {
  const t = [{ first: 10, last: 12 }, { first: 100, last: 100 }, { first: 300, last: 305 }];
  it('from no current change: the first on screen or below, the last on screen or above', () => {
    expect(stepTarget(t, -1, 0, 23, 1)).toEqual({ index: 0, wrapped: false });
    expect(stepTarget(t, -1, 50, 23, 1)).toEqual({ index: 1, wrapped: false });
    expect(stepTarget(t, -1, 400, 23, 1)).toEqual({ index: 0, wrapped: true });
    expect(stepTarget(t, -1, 50, 23, -1)).toEqual({ index: 0, wrapped: false });
    expect(stepTarget(t, -1, 0, 5, -1)).toEqual({ index: 2, wrapped: true });
  });
  it('from the current change on screen: the next / previous, wrapping around', () => {
    expect(stepTarget(t, 0, 0, 23, 1)).toEqual({ index: 1, wrapped: false });
    expect(stepTarget(t, 2, 290, 23, 1)).toEqual({ index: 0, wrapped: true });
    expect(stepTarget(t, 0, 0, 23, -1)).toEqual({ index: 2, wrapped: true });
  });
  it('a current change scrolled away counts from the screen instead', () => {
    expect(stepTarget(t, 0, 200, 23, 1)).toEqual({ index: 2, wrapped: false });
  });
  it('nothing to step to', () => {
    expect(stepTarget([], -1, 0, 23, 1)).toBeNull();
  });
  it('words', () => {
    expect(stepMessage(1, 3, false, 1)).toBe('change 2/3');
    expect(stepMessage(0, 3, true, 1)).toBe('change 1/3, wrapped to the top');
    expect(stepMessage(2, 3, true, -1)).toBe('change 3/3, wrapped to the bottom');
    expect(stepMessage(0, 1, true, 1)).toBe('change 1/1');
    expect(noMarksMessage('unchanged')).toBe('no changes since the file was opened');
    expect(noMarksMessage('cleared')).toContain('cleared');
  });
});

describe('gutter vs other margin users', () => {
  it('a search number in the margin covers the marker; a one-digit number leaves it', () => {
    const ls = lay('Filler paragraph.\n');
    const row = ls.findIndex(l => stripAnsi(l.text).includes('Filler'));
    const g = { glyph: '▎', style: theme.changeMark };
    const two = stripAnsi(renderRow(ls[row]!, { gutter: g, labels: [{ start: 0, label: '12' }] }));
    expect(two.startsWith('12Filler')).toBe(true);
    const one = stripAnsi(renderRow(ls[row]!, { gutter: g, labels: [{ start: 1, label: '3' }] }));
    expect(one.startsWith('▎3Filler')).toBe(true);
  });
  it('an empty sourced row still gets its marker', () => {
    const ls = lay('- \n- b\n');
    const empty = ls.findIndex(l => l.source && l.text === '');
    if (empty >= 0) expect(stripAnsi(renderRow(ls[empty]!, { gutter: { glyph: '▎', style: theme.changeMark } }))).toBe('▎');
  });
});
