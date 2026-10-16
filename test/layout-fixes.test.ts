import { describe, expect, it } from 'vitest';
import stringWidth from 'string-width';
import { parseMarkdown } from '../src/document.js';
import { layout } from '../src/layout/index.js';
import { stripAnsi } from '../src/style/text.js';
import { Highlighter } from '../src/highlight.js';
import { renderTable } from '../src/layout/table.js';
import type { Table, TableCell, TableRow } from 'mdast';

const text = (md: string, width = 40) => layout(parseMarkdown(md), { width, color: false }).map(l => l.text);

describe('review fixes', () => {
  it('syntax highlighting produces coloured segments', async () => {
    const hl = new Highlighter();
    await hl.ensure(['typescript']);
    const line = hl.highlight('const a = "s"; // c', 'ts')![0]!;
    expect(line.find(s => s.text === 'const')?.style.fg).toBe(5);
    expect(line.find(s => s.text === '"s"')?.style.fg).toBe(2);
    expect(line.find(s => s.text === '// c')?.style.dim).toBe(true);
  });
  it('labelled code frames have the same width on every line', () => {
    const widths = layout(parseMarkdown('```ts\nx\n```'), { width: 40, color: false }).filter(l => l.kind === 'code').map(l => l.width);
    expect(new Set(widths).size).toBe(1);
  });
  it('survives absurd nesting and never exceeds the width', () => {
    for (const md of ['> '.repeat(30) + '---', '> '.repeat(30) + '# hi', '> '.repeat(30) + '日本語のテキスト', '- '.repeat(25) + 'deep']) {
      const lines = layout(parseMarkdown(md), { width: 40, color: true });
      for (const l of lines) expect(stringWidth(stripAnsi(l.text))).toBeLessThanOrEqual(40);
    }
  });
  it('drops carriage returns from CRLF files', () => {
    const out = text('# T\r\n\r\n```\r\nx\r\n```\r\n\r\n<div>\r\n</div>\r\n').join('\n');
    expect(out).not.toContain('\r');
    expect(out).toContain('│ x');
  });
  it('turns tabs outside code into spaces and expands them in html', () => {
    expect(text('a\tb')[1]).toBe('  a b');
    expect(text('<p>\tx</p>')[1]).toBe('  <p> x</p>'); // tab stop at column 4
    expect(text('| a\tb |\n|---|\n| c |').join('\n')).not.toContain('\t');
  });
  it('strips control characters a document could use to inject escape codes', () => {
    const out = layout(parseMarkdown('x `a\x1b[31mb` y\n\n```\n\x1b[2Jz\x07\n```\n\n<b>\x1b[0m</b>\n'), { width: 40, color: false }).map(l => l.text).join('\n');
    expect(out).not.toContain('\x1b');
    expect(out).not.toContain('\x07');
    expect(out).toContain('a[31mb'); // the ESC is gone, the rest is harmless text
    expect(out).toContain('z');
  });
});

// Review fixes (2026-10-16): the rendering pipeline on hostile or outsized input.
describe('review fixes, second pass', () => {
  const ESC = '\x1b';
  it('strips raw control characters from link destinations, image urls and fence labels', () => {
    const md = [`[copy](<${ESC}]52;c;ZWNobyBoaQ==\x07>)`, '', `![a](<${ESC}[2J>)`, '', `www.a${ESC}[2Jb.com`, '', '```a' + ESC + '[2Jb', 'x', '```', '', 'c1 \u009b31m here'].join('\n');
    const lines = layout(parseMarkdown(md), { width: 60, color: true });
    for (const l of lines) {
      expect(stripAnsi(l.text)).not.toMatch(/[\x00-\x08\x0b-\x1f\x7f\u0080-\u009f]/);
      for (const link of l.links ?? []) expect(link.url).not.toMatch(/[\x00-\x1f\u0080-\u009f]/);
    }
  });
  it('lays out a 150,000-line code block and a 150,000-row table without overflowing the stack', () => {
    const code = '```\n' + 'x\n'.repeat(150_000) + '```';
    expect(layout(parseMarkdown(code), { width: 40 }).length).toBeGreaterThan(150_000);
    // Built by hand: remark itself takes tens of seconds to parse a table this long.
    const cell = (v: string): TableCell => ({ type: 'tableCell', children: [{ type: 'text', value: v }] });
    const row = (): TableRow => ({ type: 'tableRow', children: [cell('1'), cell('2')] });
    const table: Table = { type: 'table', align: [null, null], children: Array.from({ length: 150_000 }, row) };
    expect(renderTable(table, 40, { definitions: new Map(), footnotes: new Map(), depth: 0 }).length).toBeGreaterThan(150_000);
  });
  it('flattens nesting too deep to render instead of overflowing the stack', () => {
    // 5,000 bars leave no room for the words (layout cuts a row at the width): it must simply not throw.
    expect(text('>'.repeat(5000) + ' deep text').length).toBeGreaterThan(0);
    const stars = text('*'.repeat(3000) + 'a' + '*'.repeat(3000));
    expect(stars.join('\n')).toContain('a');
  });
  it('lets the first definition of a label win, as GFM does', () => {
    const out = text('[a]\n\n[a]: /one\n[a]: /two\n\nx[^1]\n\n[^1]: first\n[^1]: second').join('\n');
    expect(out).toContain('(/one)');
    expect(out).not.toContain('/two');
    expect(out).toContain('first');
    expect(out).not.toContain('second');
  });
  it('shows a www. autolink once', () => {
    expect(text('see www.example.com now', 60).join('\n')).not.toContain('(http://www.example.com)');
    expect(text('see [example](http://www.example.com)', 60).join('\n')).toContain('(http://www.example.com)');
  });
  it('expands tabs by grapheme width', () => {
    expect(text('```\n👍🏽\tx\n```', 40).find(l => l.includes('x'))).toContain('👍🏽  x');
  });
  it('recognises lower-case alerts', () => {
    expect(text('> [!note]\n> body').join('\n')).toContain('NOTE');
  });
  it('clips rows at widths below the layout minimum', () => {
    for (const l of layout(parseMarkdown('# Heading text\n\nsome words here and a [link](http://x.y)'), { width: 8 })) {
      expect(stringWidth(stripAnsi(l.text))).toBeLessThanOrEqual(14); // what layout promises: the viewer clips the rest
    }
  });
});
