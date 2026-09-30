import { describe, expect, it } from 'vitest';
import stringWidth from 'string-width';
import type { Root, RootContent } from 'mdast';
import { parseMarkdown } from '../src/document.js';
import { stripAnsi } from '../src/style/text.js';
import type { Line } from '../src/layout/index.js';
import { commonmark, fixtureFiles, gfm, readFixture, render } from './helpers.js';

const WIDTHS = [40, 80, 120];

/** Every text-bearing mdast node's words, as they must appear in the output. */
function textNodes(tree: Root): string[] {
  const out: string[] = [];
  const visit = (n: RootContent | Root) => {
    const any = n as { type: string; value?: string; children?: RootContent[] };
    if (['text', 'inlineCode', 'code', 'html', 'yaml', 'toml'].includes(any.type) && typeof any.value === 'string') {
      // GFM alert markers are rendered as a title ("[!NOTE]" → "NOTE").
      out.push(any.value.replace(/^\[!(NOTE|TIP|IMPORTANT|WARNING|CAUTION)\]/, '$1'));
    }
    if (any.children) for (const c of any.children) visit(c);
  };
  visit(tree);
  return out;
}

// Frame and marker characters that layout inserts between pieces of one text.
const norm = (s: string) => s.replace(/[\s│↳▌]/g, '');

/**
 * The rendered text as one searchable pool. Table cells may wrap across several rows, so the
 * lines of each table block are split on the column border and re-joined column-wise first.
 */
function outputPool(lines: Line[]): string {
  const parts: string[] = [];
  const tables = new Map<number, string[][]>();
  for (const l of lines) {
    const visible = stripAnsi(l.text);
    if (l.kind !== 'table') { parts.push(visible); continue; }
    const cols = visible.split('│');
    let t = tables.get(l.block);
    if (!t) { t = []; tables.set(l.block, t); }
    cols.forEach((c, i) => { (t![i] ??= []).push(c); });
  }
  for (const t of tables.values()) for (const col of t) parts.push(col.join(''));
  return norm(parts.join('\n'));
}

function expectNoDroppedText(source: string, width: number, lines: Line[]) {
  const output = outputPool(lines);
  for (const value of textNodes(parseMarkdown(source))) {
    for (const word of value.split(/\s+/)) {
      const w = norm(word);
      if (!w) continue;
      expect(output, `missing "${word}" at width ${width}`).toContain(w);
    }
  }
}

function expectWidth(width: number, lines: { text: string; width: number }[]) {
  for (const l of lines) {
    const visible = stripAnsi(l.text);
    expect(stringWidth(visible), `too wide: ${visible}`).toBeLessThanOrEqual(width);
    expect(l.width).toBe(stringWidth(visible));
  }
}

function expectStyleClosed(lines: { text: string }[]) {
  for (const l of lines) {
    if (!l.text.includes('\x1b[')) continue;
    const sgrs = l.text.match(/\x1b\[[0-9;]*m/g) ?? [];
    expect(sgrs[sgrs.length - 1], `style not closed: ${JSON.stringify(l.text)}`).toBe('\x1b[0m');
  }
}

describe('fixtures', () => {
  for (const name of fixtureFiles()) {
    for (const width of WIDTHS) {
      it(`${name} @${width}: no dropped text, no line past width, styles closed`, async () => {
        const source = readFixture(name);
        const lines = await render(source, width, true);
        expectNoDroppedText(source, width, lines);
        expectWidth(width, lines);
        expectStyleClosed(lines);
      });
    }
  }
});

describe('CommonMark spec examples', () => {
  const examples = commonmark();
  for (const width of [40, 80]) {
    it(`all ${examples.length} examples render without dropped text at width ${width}`, async () => {
      for (const ex of examples) {
        const lines = await render(ex.markdown, width, true);
        expectNoDroppedText(ex.markdown, width, lines);
        expectWidth(width, lines);
        expectStyleClosed(lines);
      }
    });
  }
});

describe('GFM spec examples', () => {
  const examples = gfm();
  for (const width of [40, 80]) {
    it(`all ${examples.length} extension examples render without dropped text at width ${width}`, async () => {
      for (const ex of examples) {
        const lines = await render(ex.markdown, width, true);
        expectNoDroppedText(ex.markdown, width, lines);
        expectWidth(width, lines);
        expectStyleClosed(lines);
      }
    });
  }
});
