// Review fix (2026-10-02): a re-layout keeps the same content at the top, not the block's first row.
import { describe, expect, it } from 'vitest';
import { parseMarkdown } from '../src/document.js';
import { layout, type Line } from '../src/layout/index.js';
import { stripAnsi } from '../src/style/text.js';
import { anchorAt, topFor } from '../src/nav/anchor.js';

const lay = (md: string, width = 40, wrap = true): Line[] => layout(parseMarkdown(md), { width, color: false, wrap });
const rowOf = (lines: Line[], text: string) => lines.findIndex(l => stripAnsi(l.text).includes(text));

const CODE = '# Code\n\nIntro.\n\n```text\n' + Array.from({ length: 200 }, (_, i) => `codeline ${String(i + 1).padStart(3, '0')}`).join('\n') + '\n```\n';
const PARA = '# P\n\n' + Array.from({ length: 60 }, (_, i) => `word${i}`).join(' ') + '\n\nAfter.\n';

describe('reading anchor', () => {
  it('keeps the exact code line at the top across a width change', () => {
    const a = lay(CODE, 40);
    const top = rowOf(a, 'codeline 083');
    const anchor = anchorAt(a, top)!;
    expect(anchor.line).toBe(5 + 83);                 // the fence is on line 5
    for (const w of [40, 60, 100]) {
      const b = lay(CODE, w);
      expect(stripAnsi(b[topFor(b, anchor)]!.text)).toContain('codeline 083');
    }
  });
  it('keeps the continuation row of a soft-wrapped code line', () => {
    const md = '```\n' + 'short\n' + 'x'.repeat(30) + 'TAIL' + '\n```\n';
    const a = lay(md, 30);
    const top = rowOf(a, 'TAIL');
    expect(a[top]!.code?.cont).toBe(true);
    expect(topFor(a, anchorAt(a, top)!)).toBe(top);
  });
  it('keeps the row offset inside a wrapped paragraph; proportional when its height changes', () => {
    const a = lay(PARA, 40);
    const first = rowOf(a, 'word0 ');
    const rows = a.filter(l => l.block === a[first]!.block).length;
    expect(rows).toBeGreaterThan(8);
    const anchor = anchorAt(a, first + 5)!;
    expect(anchor).toMatchObject({ line: 3, row: 5, rows });
    expect(topFor(a, anchor)).toBe(first + 5);       // same layout: exact
    const b = lay(PARA, 80);
    const bFirst = rowOf(b, 'word0 ');
    const bRows = b.filter(l => l.block === b[bFirst]!.block).length;
    expect(topFor(b, anchor)).toBe(bFirst + Math.min(bRows - 1, Math.round(5 * bRows / rows)));
  });
  it('keeps the row offset inside a table', () => {
    const md = '# T\n\n| a | b |\n|---|---|\n' + Array.from({ length: 30 }, (_, i) => `| r${i} | v${i} |`).join('\n') + '\n';
    const a = lay(md, 40);
    const top = rowOf(a, 'r17');
    expect(topFor(lay(md, 40), anchorAt(a, top)!)).toBe(top);
  });
  it('keeps the blank rows above a block when the top is on a separator', () => {
    const a = lay(PARA, 40);
    const blank = rowOf(a, 'word0 ') - 1;
    expect(a[blank]!.source).toBeNull();
    expect(topFor(a, anchorAt(a, blank)!)).toBe(blank);
  });
  it('falls back to the nearest following line when the anchored text is gone', () => {
    const a = lay(CODE, 40);
    const anchor = anchorAt(a, rowOf(a, 'codeline 150'))!;
    const shorter = lay(CODE.replace(/codeline 1[0-9]{2}\n/g, ''), 40); // lines 100-199 removed
    expect(stripAnsi(shorter[topFor(shorter, anchor)]!.text)).toMatch(/codeline 200|```|╰/);
  });
});

describe('exactLines', () => {
  it('agrees with sourceLineAt on every row of the fixtures', async () => {
    const { sourceLineAt } = await import('../src/nav/editor.js');
    const { exactLines } = await import('../src/nav/anchor.js');
    const { fixtureFiles, readFixture } = await import('./helpers.js');
    for (const f of fixtureFiles()) {
      for (const w of [40, 80]) {
        const lines = lay(readFixture(f), w);
        expect(exactLines(lines), `${f} @${w}`).toEqual(lines.map((_, i) => sourceLineAt(lines, i)));
      }
    }
  });
});
