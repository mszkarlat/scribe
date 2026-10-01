import { describe, expect, it } from 'vitest';
import stringWidth from 'string-width';
import { parseMarkdown } from '../src/document.js';
import { layout } from '../src/layout/index.js';
import { stripAnsi } from '../src/style/text.js';
import { Highlighter } from '../src/highlight.js';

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
