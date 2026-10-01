import { mkdtempSync, rmSync, writeFileSync, readFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterAll, describe, expect, it } from 'vitest';
import stringWidth from 'string-width';
import { parseMarkdown } from '../src/document.js';
import { layout, type Line } from '../src/layout/index.js';
import { cellText, sliceCells, styleCells, truncateCells } from '../src/style/cells.js';
import { renderSegments, seg, stripAnsi } from '../src/style/text.js';
import { copiedMessage, selectionText, wordAt } from '../src/nav/select.js';
import { findMatches, firstFrom, isCaseSensitive, matchStatus } from '../src/nav/search.js';
import { currentHeading, headingCount, headings, nextHeading, prevHeading, slug } from '../src/nav/outline.js';
import { assignHints, hintPrompt, resolveTarget } from '../src/nav/links.js';
import { loadPosition, savePosition, stateDir } from '../src/nav/state.js';
import { renderRow, rowOverflow } from '../src/nav/row.js';
import { clipboardTool, osc52 } from '../src/nav/clipboard.js';

const lay = (md: string, width = 40, wrap = true): Line[] => layout(parseMarkdown(md), { width, color: true, wrap });
const plain = (s: string) => stripAnsi(s);

describe('ANSI cell ranges', () => {
  const styled = renderSegments([seg('ab', { fg: 1 }), seg('日本', { bold: true }), seg('cd')]);
  // cells: a b 日 日 本 本 c d

  it('restyles a cell range on top of existing styles and keeps the text', () => {
    const out = styleCells(styled, 1, 3, { inverse: true });
    expect(plain(out)).toBe('ab日本cd');
    expect(out).toContain('\x1b[31m\x1b[7mb'); // red kept, inverse added
    expect(out).toContain('\x1b[1m\x1b[7m日');
    expect(out).toContain('\x1b[0mcd'); // style closed before the plain tail
  });
  it('never splits a wide character when restyling', () => {
    // [3, 4) starts on the second half of 日: the whole character is styled.
    const out = styleCells(styled, 3, 4, { inverse: true });
    expect(out).toContain('\x1b[1m\x1b[7m日\x1b[0m\x1b[1m本');
  });
  it('slices by cells, replacing a cut wide character with a space', () => {
    expect(plain(sliceCells(styled, 1, 4))).toBe('b日');
    expect(plain(sliceCells(styled, 3, 7))).toBe(' 本c'); // starts mid-日
    expect(plain(sliceCells(styled, 0, 3))).toBe('ab '); // ends mid-日
    expect(stringWidth(plain(sliceCells(styled, 3, 5)))).toBe(2);
    expect(sliceCells(styled, 0, 2)).toBe('\x1b[31mab\x1b[0m');
  });
  it('reads plain text of a cell range and truncates to a width', () => {
    expect(cellText(styled, 2, 6)).toBe('日本');
    expect(stringWidth(plain(truncateCells('日本語のテキスト', 5)))).toBeLessThanOrEqual(5);
    expect(styleCells('abc', 2, 2, { inverse: true })).toBe('abc');
  });
});

describe('selection text', () => {
  it('strips the margin, trailing spaces and ANSI', () => {
    const lines = lay('Hello **world** here.\n\nSecond para.');
    const t = selectionText(lines, { anchor: { line: 1, col: 0 }, head: { line: 3, col: 200 } });
    expect(t).toBe('Hello world here.\n\nSecond para.');
  });
  it('takes the columns between the end points on the first and last line', () => {
    const lines = lay('Hello world here.');
    expect(selectionText(lines, { anchor: { line: 1, col: 8 }, head: { line: 1, col: 2 } })).toBe('Hello w'); // both end cells included
  });
  it('copies code without the frame and re-joins soft-wrapped lines', () => {
    const long = 'const x = ' + '1 + '.repeat(15) + '1;';
    const lines = lay('```ts\n' + long + '\n  indented();\n```', 40);
    const code = lines.filter(l => l.kind === 'code');
    expect(code.some(l => plain(l.text).includes('↳'))).toBe(true);
    const first = lines.indexOf(code[0]!);
    const last = lines.indexOf(code[code.length - 1]!);
    const t = selectionText(lines, { anchor: { line: first, col: 0 }, head: { line: last, col: 100 } });
    expect(t).toBe(long + '\n  indented();');
  });
  it('strips the frame of code inside a list item', () => {
    const lines = lay('- item\n\n  ```\n  inner code\n  ```');
    const i = lines.findIndex(l => plain(l.text).includes('inner code'));
    expect(selectionText(lines, { anchor: { line: i, col: 0 }, head: { line: i, col: 99 } })).toBe('inner code');
  });
  it('skips image placeholder rows', () => {
    const lines: Line[] = [
      { text: '  before', width: 8, source: null, block: 0, kind: 'text' },
      { text: '\x1b[38;5;3m\u{10EEEE}̅̅\x1b[0m', width: 1, source: null, block: 1, kind: 'diagram' },
      { text: '  after', width: 7, source: null, block: 2, kind: 'text' },
    ];
    expect(selectionText(lines, { anchor: { line: 0, col: 0 }, head: { line: 2, col: 50 } })).toBe('before\nafter');
    expect(selectionText(lines, { anchor: { line: 1, col: 0 }, head: { line: 1, col: 5 } })).toBe('');
  });
  it('reads the copied message correctly for zero, one and many', () => {
    expect(copiedMessage('')).toBe('nothing to copy');
    expect(copiedMessage('👍🏽')).toBe('copied 1 character');
    expect(copiedMessage('日本')).toBe('copied 2 characters');
  });
  it('finds the word under a cell', () => {
    expect(wordAt('  hello world', 4)).toEqual([2, 7]);
    expect(wordAt('  hello world', 7)).toBeNull();
    expect(wordAt('│ 日本 x', 3)).toEqual([2, 6]);
  });
});

describe('search', () => {
  const lines = lay('Needle one.\n\nneedle two, NEEDLE three.\n\n日本 needle');
  it('is smart-case', () => {
    expect(isCaseSensitive('needle')).toBe(false);
    expect(isCaseSensitive('Needle')).toBe(true);
    expect(findMatches(lines, 'needle')).toHaveLength(4);
    expect(findMatches(lines, 'NEEDLE')).toHaveLength(1);
    expect(findMatches(lines, 'Needle')).toHaveLength(1);
  });
  it('reports cell columns, wide characters counted as two', () => {
    const last = findMatches(lines, 'needle').pop()!;
    expect(last).toEqual({ line: last.line, start: 2 + 5, end: 2 + 5 + 6 });
  });
  it('picks the first match from the top of the screen and words the status', () => {
    const m = findMatches(lines, 'needle');
    expect(firstFrom(m, 3)).toBe(1);
    expect(firstFrom(m, 99)).toBe(0);
    expect(firstFrom([], 0)).toBe(-1);
    expect(matchStatus('x', 0, 0)).toBe('no matches for "x"');
    expect(matchStatus('x', 17, 2)).toBe('3/17');
  });
  it('ignores image placeholder rows and empty queries', () => {
    expect(findMatches(lines, '')).toEqual([]);
    const rows: Line[] = [{ text: '\x1b[38;5;3m\u{10EEEE}\u0305\u0305\x1b[0m', width: 1, source: null, block: 0, kind: 'diagram' }];
    expect(findMatches(rows, '\u{10EEEE}')).toEqual([]);
  });
});

describe('outline', () => {
  const lines = lay('# Top [link](http://x.y) `code`\n\ntext\n\n## Second\n\n### Third ![pic](p.png)\n\nend');
  const hs = headings(lines);
  it('takes level and readable text from the syntax tree, not the rendered line', () => {
    expect(hs.map(h => [h.level, h.text])).toEqual([[1, 'Top link code'], [2, 'Second'], [3, 'Third pic']]);
    expect(plain(lines[hs[0]!.line]!.text)).toContain('(http://x.y)');
  });
  it('finds the current, previous and next heading', () => {
    expect(currentHeading(hs, 0)).toBe(-1);
    expect(currentHeading(hs, hs[1]!.line + 1)).toBe(1);
    expect(nextHeading(hs, hs[0]!.line)?.text).toBe('Second');
    expect(prevHeading(hs, hs[1]!.line)?.text).toBe('Top link code');
    expect(prevHeading(hs, hs[0]!.line)).toBeNull();
  });
  it('makes GitHub-style slugs and counts headings', () => {
    expect(slug('Third section: the end!')).toBe('third-section-the-end');
    expect(headingCount(0)).toBe('no headings');
    expect(headingCount(1)).toBe('1 heading');
    expect(headingCount(4)).toBe('4 headings');
    expect(headings(lay('just text'))).toEqual([]);
  });
});

describe('link ranges and hints', () => {
  it('records each link with its cell range, URL suffix included', () => {
    const lines = lay('See [the docs](https://ex.com/d) and <https://a.b>.', 80);
    const l = lines.find(x => x.links)!;
    const text = plain(l.text);
    expect(l.links).toHaveLength(2);
    const [a, b] = l.links!;
    expect(a!.url).toBe('https://ex.com/d');
    expect(text.slice(a!.start, a!.end)).toBe('the docs (https://ex.com/d)');
    expect(text.slice(b!.start, b!.end)).toBe('https://a.b');
  });
  it('keeps the link on both halves of a wrapped link, and in table cells', () => {
    const lines = lay('word word word word [a long link text that wraps](http://w.x) end', 30);
    expect(lines.filter(l => l.links?.some(r => r.url === 'http://w.x')).length).toBeGreaterThan(1);
    const t = lay('| a |\n|---|\n| [x](http://t.u) |');
    expect(t.some(l => l.kind === 'table' && l.links?.[0]?.url === 'http://t.u')).toBe(true);
  });
  it('numbers links on screen, one number per URL, zero-padded past nine', () => {
    const lines = lay('[a](http://1) [b](http://2) [again](http://1)', 80);
    const hints = assignHints(lines, 0, 10);
    expect(hints.map(h => [h.label, h.url])).toEqual([['1', 'http://1'], ['2', 'http://2'], ['1', 'http://1']]);
    const many = lay(Array.from({ length: 12 }, (_, i) => `[l${i}](http://h/${i})`).join('\n\n'));
    const mh = assignHints(many, 0, 100);
    expect(mh[0]!.label).toBe('01');
    expect(mh[11]!.label).toBe('12');
    expect(assignHints(lay('none'), 0, 10)).toEqual([]);
  });
  it('words the hint prompt for one and many links', () => {
    expect(hintPrompt(1, '')).toBe('type 1 to open the link, Esc to cancel');
    expect(hintPrompt(7, '')).toBe('type a link number (1-7), Esc to cancel');
    expect(hintPrompt(12, '1')).toBe('open link: 1_  Esc to cancel');
    expect(hintPrompt(12, '')).toBe('type a link number (01-12), Esc to cancel'); // matches the 01..12 labels
  });
  it('resolves anchors, URLs and relative paths', () => {
    expect(resolveTarget('#third-section', '/d/x.md')).toEqual({ kind: 'anchor', id: 'third-section' });
    expect(resolveTarget('https://a.b/c', '/d/x.md')).toEqual({ kind: 'open', target: 'https://a.b/c' });
    expect(resolveTarget('mailto:a@b.c', '/d/x.md')).toEqual({ kind: 'open', target: 'mailto:a@b.c' });
    expect(resolveTarget('docs/y.md#s', '/d/x.md')).toEqual({ kind: 'open', target: '/d/docs/y.md' });
    // A document from anywhere must not launch apps or scripts with one keystroke.
    expect(resolveTarget('file:///Applications/Calculator.app', '/d/x.md').kind).toBe('refused');
    expect(resolveTarget('x-apple.systempreferences:foo', '/d/x.md').kind).toBe('refused');
    expect(resolveTarget('./run.command', '/d/x.md')).toMatchObject({ kind: 'refused', target: '/d/run.command' });
    expect(resolveTarget('tools/thing.app', '/d/x.md').kind).toBe('refused');
    expect(resolveTarget('LICENSE', '/d/x.md').kind).toBe('refused');
    expect(resolveTarget('img/a%20b.PNG', '/d/x.md')).toEqual({ kind: 'open', target: '/d/img/a b.PNG' });
    expect(resolveTarget('bad%zz.md', '/d/x.md')).toEqual({ kind: 'open', target: '/d/bad%zz.md' }); // malformed escape: no throw
    expect(resolveTarget('#bad%zz', '/d/x.md')).toEqual({ kind: 'anchor', id: 'bad%zz' });
  });
});

describe('no-wrap mode', () => {
  const md = '- item\n\n  ```\n  ' + 'x'.repeat(100) + '\n  ```\n\n| a | b |\n|---|---|\n| ' + 'y'.repeat(60) + ' | ' + 'z'.repeat(30) + ' |\n\nprose';
  it('leaves the default (wrap) layout untouched', () => {
    const lines = lay(md, 40);
    expect(lines.every(l => l.scrollFrom === undefined)).toBe(true);
    for (const l of lines) expect(stringWidth(plain(l.text))).toBeLessThanOrEqual(40);
  });
  it('keeps code and tables at natural width and marks where scrolling starts', () => {
    const lines = lay(md, 40, false);
    const code = lines.find(l => l.kind === 'code' && plain(l.text).includes('xxx'))!;
    expect(code.width).toBeGreaterThan(100);
    expect(code.scrollFrom).toBe(4); // margin 2 + list indent 2
    const table = lines.find(l => l.kind === 'table')!;
    expect(table.width).toBeGreaterThan(90);
    expect(lines.find(l => plain(l.text).includes('prose'))!.scrollFrom).toBeUndefined();
  });
  it('clips rows to the pane, with marks where content continues', () => {
    const lines = lay(md, 40, false);
    const code = lines.find(l => l.kind === 'code' && plain(l.text).includes('xxx'))!;
    const style = { inverse: true };
    for (const off of [0, 8, rowOverflow(code, 40, 2)]) {
      for (const l of lines) {
        const out = plain(renderRow(l, { hscroll: { offset: off, cols: 40, margin: 2, markStyle: style } }));
        expect(stringWidth(out)).toBeLessThanOrEqual(40);
      }
    }
    const start = plain(renderRow(code, { hscroll: { offset: 0, cols: 40, margin: 2, markStyle: style } }));
    expect(start.endsWith('›')).toBe(true);
    const mid = plain(renderRow(code, { hscroll: { offset: 8, cols: 40, margin: 2, markStyle: style } }));
    expect(mid.startsWith(' ‹')).toBe(true);
    const end = plain(renderRow(code, { hscroll: { offset: rowOverflow(code, 40, 2), cols: 40, margin: 2, markStyle: style } }));
    expect(end.trimEnd().endsWith('│')).toBe(true);
  });
  it('lets code and tables inside a footnote scroll too, losing nothing', () => {
    const fn = 'Text[^1].\n\n[^1]: Note.\n\n    ```\n    ' + 'q'.repeat(80) + 'END\n    ```';
    const lines = lay(fn, 40, false);
    const row = lines.find(l => plain(l.text).includes('qqq'))!;
    expect(row.kind).toBe('code');
    expect(row.scrollFrom).toBeDefined();
    expect(plain(row.text)).toContain('END');
    const i = lines.indexOf(row);
    expect(selectionText(lines, { anchor: { line: i - 1, col: 0 }, head: { line: i + 1, col: 200 } })).toBe('q'.repeat(80) + 'END');
  });
  it('never puts an overlay on image placeholder rows', () => {
    const row: Line = { text: '\x1b[38;5;3m\u{10EEEE}̅̅\x1b[0m', width: 1, source: null, block: 0, kind: 'diagram' };
    expect(renderRow(row, { marks: [{ start: 0, end: 1, style: { inverse: true } }] })).toBe(row.text);
  });
});

describe('remembered positions', () => {
  const dir = mkdtempSync(join(tmpdir(), 'scribe-state-'));
  afterAll(() => rmSync(dir, { recursive: true, force: true }));
  it('round-trips a position by absolute path, and forgets the top', () => {
    expect(loadPosition('a.md', dir)).toBeNull();
    savePosition('a.md', 42, dir);
    savePosition(join(process.cwd(), 'b.md'), 7, dir);
    expect(loadPosition(join(process.cwd(), 'a.md'), dir)).toBe(42);
    expect(loadPosition('b.md', dir)).toBe(7);
    savePosition('a.md', null, dir);
    expect(loadPosition('a.md', dir)).toBeNull();
  });
  it('never throws on a corrupt or unwritable state file', () => {
    writeFileSync(join(dir, 'positions.json'), '{not json');
    expect(loadPosition('a.md', dir)).toBeNull();
    savePosition('a.md', 3, dir);
    expect(JSON.parse(readFileSync(join(dir, 'positions.json'), 'utf8')).version).toBe(1);
    expect(() => savePosition('a.md', 3, join(dir, 'positions.json', 'sub'))).not.toThrow();
  });
  it('lives under XDG_STATE_HOME, defaulting to ~/.local/state', () => {
    expect(stateDir({ XDG_STATE_HOME: '/s' })).toBe('/s/scribe');
    expect(stateDir({})).toMatch(/\.local\/state\/scribe$/);
  });
});

describe('clipboard', () => {
  it('encodes OSC 52 as UTF-8 base64', () => {
    expect(osc52('hé')).toBe(`\x1b]52;c;${Buffer.from('hé').toString('base64')}\x07`);
  });
  it('picks the platform tool, or none when limited to OSC 52', () => {
    expect(clipboardTool({}, 'darwin')).toEqual(['pbcopy', []]);
    expect(clipboardTool({ WAYLAND_DISPLAY: 'w' }, 'linux')).toEqual(['wl-copy', []]);
    expect(clipboardTool({ DISPLAY: ':0' }, 'linux')).toEqual(['xclip', ['-selection', 'clipboard']]);
    expect(clipboardTool({}, 'linux')).toBeNull();
    expect(clipboardTool({ SCRIBE_CLIPBOARD: 'osc52' }, 'darwin')).toBeNull();
  });
});
