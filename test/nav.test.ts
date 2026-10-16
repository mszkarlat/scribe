import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterAll, describe, expect, it } from 'vitest';
import stringWidth from 'string-width';
import { parseMarkdown } from '../src/document.js';
import { layout, type Line } from '../src/layout/index.js';
import { overlayCells, parseCells, renderCells, sliceParsed, truncateCells } from '../src/style/cells.js';

/** The cells [start, end) of an ANSI string, styles kept, wide characters never split. */
const sliceCells = (text: string, start: number, end: number): string => renderCells(sliceParsed(parseCells(text), start, end));
/** The plain text of cells [start, end) (no ANSI). */
const cellText = (text: string, start: number, end: number): string => sliceParsed(parseCells(text), start, end).filter(c => c.w > 0).map(c => c.g).join('');
import { renderSegments, seg, type Style } from '../src/style/text.js';
import { stripAnsi } from './helpers.js';
import { copiedMessage, selectionText, wordAt } from '../src/nav/select.js';
import { findMatches, firstFrom, isCaseSensitive, matchStatus } from '../src/nav/search.js';
import { anchorIds, currentHeading, headingCount, headings, nextHeading, prevHeading, slug } from '../src/nav/outline.js';
import { assignHints, hintPrompt, resolveTarget } from '../src/nav/links.js';
import { loadSavedPosition, savePosition, stateDir } from '../src/nav/state.js';

const loadPosition = (file: string, dir: string) => loadSavedPosition(file, dir)?.line ?? null;
/** Restyle cells [start, end) of an ANSI string, as the overlays do. */
const styleCells = (text: string, start: number, end: number, style: Style) => { const cells = parseCells(text); overlayCells(cells, start, end, style); return renderCells(cells); };
import { renderRow, rowOverflow } from '../src/nav/row.js';
import { clipboardTool, copyWithTool, osc52 } from '../src/nav/clipboard.js';
import { feedDigit, groupThousands, labelWidth, matchLabel, missingMessage, numberingStatus, placeLabels, typingPrompt } from '../src/nav/numbers.js';

// Real files and symlinks for resolveTarget (it checks what a link really points at).
const linkDir = mkdtempSync(join(tmpdir(), 'scribe-links-'));
const real = realpathSync(linkDir);
const doc = join(linkDir, 'x.md');
mkdirSync(join(linkDir, 'docs')); mkdirSync(join(linkDir, 'img')); mkdirSync(join(linkDir, 'dir.md'));
mkdirSync(join(linkDir, 'Thing.app', 'Contents'), { recursive: true });
for (const f of ['x.md', 'docs/y.md', 'img/a b.PNG', 'bad%zz.md', 'run.command', 'tools.app', 'LICENSE', 'page.html', 'page.htm', 'pic.svg', 'data.csv']) writeFileSync(join(linkDir, f), '');
symlinkSync(join(linkDir, 'Thing.app'), join(linkDir, 'notes.md'));
symlinkSync(join(linkDir, 'run.command'), join(linkDir, 'run.txt'));
symlinkSync(join(linkDir, 'docs', 'y.md'), join(linkDir, 'alias.md'));
symlinkSync(join(linkDir, 'nowhere.md'), join(linkDir, 'dangling.md'));
afterAll(() => rmSync(linkDir, { recursive: true, force: true }));

const lay = (md: string, width = 40, wrap = true): Line[] => layout(parseMarkdown(md), { width, color: true, wrap });

describe('ANSI cell ranges', () => {
  const styled = renderSegments([seg('ab', { fg: 1 }), seg('日本', { bold: true }), seg('cd')]);
  // cells: a b 日 日 本 本 c d

  it('restyles a cell range on top of existing styles and keeps the text', () => {
    const out = styleCells(styled, 1, 3, { inverse: true });
    expect(stripAnsi(out)).toBe('ab日本cd');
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
    expect(stripAnsi(sliceCells(styled, 1, 4))).toBe('b日');
    expect(stripAnsi(sliceCells(styled, 3, 7))).toBe(' 本c'); // starts mid-日
    expect(stripAnsi(sliceCells(styled, 0, 3))).toBe('ab '); // ends mid-日
    expect(stringWidth(stripAnsi(sliceCells(styled, 3, 5)))).toBe(2);
    expect(sliceCells(styled, 0, 2)).toBe('\x1b[31mab\x1b[0m');
  });
  it('reads plain text of a cell range and truncates to a width', () => {
    expect(cellText(styled, 2, 6)).toBe('日本');
    expect(stringWidth(stripAnsi(truncateCells('日本語のテキスト', 5)))).toBeLessThanOrEqual(5);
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
  // Review fix (2026-10-16): a wide character covered by only one of its two cells was dropped.
  it('copies a wide character whole when the selection touches either half of it', () => {
    const lines = lay('日本語 text'); // 日 at cells 2-3, 本 at 4-5, 語 at 6-7
    const sel = (a: number, b: number) => selectionText(lines, { anchor: { line: 1, col: a }, head: { line: 1, col: b } });
    expect(sel(2, 2)).toBe('日');
    expect(sel(3, 4)).toBe('日本');
    expect(sel(4, 6)).toBe('本語');
    expect(sel(5, 5)).toBe('本');
  });
  it('copies code without the frame and re-joins soft-wrapped lines', () => {
    const long = 'const x = ' + '1 + '.repeat(15) + '1;';
    const lines = lay('```ts\n' + long + '\n  indented();\n```', 40);
    const code = lines.filter(l => l.kind === 'code');
    expect(code.some(l => stripAnsi(l.text).includes('↳'))).toBe(true);
    const first = lines.indexOf(code[0]!);
    const last = lines.indexOf(code[code.length - 1]!);
    const t = selectionText(lines, { anchor: { line: first, col: 0 }, head: { line: last, col: 100 } });
    expect(t).toBe(long + '\n  indented();');
  });
  it('strips the frame of code inside a list item', () => {
    const lines = lay('- item\n\n  ```\n  inner code\n  ```');
    const i = lines.findIndex(l => stripAnsi(l.text).includes('inner code'));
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
    expect(stripAnsi(lines[hs[0]!.line]!.text)).toContain('(http://x.y)');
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
    const twice = headings(lay('# Usage\n\ntext\n\n## Usage\n\n## Other\n\n### Usage'));
    expect(anchorIds(twice)).toEqual(['usage', 'usage-1', 'other', 'usage-2']);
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
    const text = stripAnsi(l.text);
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
    expect(resolveTarget('docs/y.md#s', doc)).toEqual({ kind: 'open', target: join(real, 'docs', 'y.md') });
    // A document from anywhere must not launch apps or scripts with one keystroke.
    expect(resolveTarget('file:///Applications/Calculator.app', '/d/x.md').kind).toBe('refused');
    expect(resolveTarget('x-apple.systempreferences:foo', '/d/x.md').kind).toBe('refused');
    expect(resolveTarget('./run.command', doc)).toMatchObject({ kind: 'refused', target: join(linkDir, 'run.command') });
    expect(resolveTarget('tools/thing.app', doc).kind).toBe('refused');
    expect(resolveTarget('LICENSE', doc).kind).toBe('refused');
    expect(resolveTarget('img/a%20b.PNG', doc)).toEqual({ kind: 'open', target: join(real, 'img', 'a b.PNG') });
    expect(resolveTarget('bad%zz.md', doc)).toEqual({ kind: 'open', target: join(real, 'bad%zz.md') }); // malformed escape: no throw
    expect(resolveTarget('#bad%zz', '/d/x.md')).toEqual({ kind: 'anchor', id: 'bad%zz' });
  });
  // Review fix (2026-10-02): the allow-list is applied to what the link really points at.
  it('refuses symlinks to apps and scripts, directories, bundles and missing files', () => {
    expect(resolveTarget('notes.md', doc)).toMatchObject({ kind: 'refused', reason: 'not a regular file' }); // -> an .app bundle
    expect(resolveTarget('run.txt', doc)).toMatchObject({ kind: 'refused', reason: 'symlink to a file type that is not opened' });
    expect(resolveTarget('dir.md', doc)).toMatchObject({ kind: 'refused', reason: 'not a regular file' });
    expect(resolveTarget('Thing.app', doc)).toMatchObject({ kind: 'refused' });
    expect(resolveTarget('missing.md', doc)).toMatchObject({ kind: 'refused', reason: 'target does not exist' });
    expect(resolveTarget('dangling.md', doc)).toMatchObject({ kind: 'refused', reason: 'target does not exist' });
    // A symlink to an allowed file opens the real file.
    expect(resolveTarget('alias.md', doc)).toEqual({ kind: 'open', target: join(real, 'docs', 'y.md') });
  });
  it('does not open web pages, SVG or spreadsheets (they run scripts or formulas)', () => {
    for (const f of ['page.html', 'page.htm', 'pic.svg', 'data.csv']) {
      const t = resolveTarget(f, doc);
      expect(t.kind, f).toBe('refused');
      if (t.kind === 'refused') expect(t.reason, f).toMatch(/scripts|spreadsheet/);
    }
  });
});

describe('no-wrap mode', () => {
  const md = '- item\n\n  ```\n  ' + 'x'.repeat(100) + '\n  ```\n\n| a | b |\n|---|---|\n| ' + 'y'.repeat(60) + ' | ' + 'z'.repeat(30) + ' |\n\nprose';
  it('leaves the default (wrap) layout untouched', () => {
    const lines = lay(md, 40);
    expect(lines.every(l => l.scrollFrom === undefined)).toBe(true);
    for (const l of lines) expect(stringWidth(stripAnsi(l.text))).toBeLessThanOrEqual(40);
  });
  it('keeps code and tables at natural width and marks where scrolling starts', () => {
    const lines = lay(md, 40, false);
    const code = lines.find(l => l.kind === 'code' && stripAnsi(l.text).includes('xxx'))!;
    expect(code.width).toBeGreaterThan(100);
    expect(code.scrollFrom).toBe(4); // margin 2 + list indent 2
    const table = lines.find(l => l.kind === 'table')!;
    expect(table.width).toBeGreaterThan(90);
    expect(lines.find(l => stripAnsi(l.text).includes('prose'))!.scrollFrom).toBeUndefined();
  });
  it('clips rows to the pane, with marks where content continues', () => {
    const lines = lay(md, 40, false);
    const code = lines.find(l => l.kind === 'code' && stripAnsi(l.text).includes('xxx'))!;
    const style = { inverse: true };
    for (const off of [0, 8, rowOverflow(code, 40, 2)]) {
      for (const l of lines) {
        const out = stripAnsi(renderRow(l, { hscroll: { offset: off, cols: 40, margin: 2, markStyle: style } }));
        expect(stringWidth(out)).toBeLessThanOrEqual(40);
      }
    }
    const start = stripAnsi(renderRow(code, { hscroll: { offset: 0, cols: 40, margin: 2, markStyle: style } }));
    expect(start.endsWith('›')).toBe(true);
    const mid = stripAnsi(renderRow(code, { hscroll: { offset: 8, cols: 40, margin: 2, markStyle: style } }));
    expect(mid.startsWith(' ‹')).toBe(true);
    const end = stripAnsi(renderRow(code, { hscroll: { offset: rowOverflow(code, 40, 2), cols: 40, margin: 2, markStyle: style } }));
    expect(end.trimEnd().endsWith('│')).toBe(true);
  });
  it('lets code and tables inside a footnote scroll too, losing nothing', () => {
    const fn = 'Text[^1].\n\n[^1]: Note.\n\n    ```\n    ' + 'q'.repeat(80) + 'END\n    ```';
    const lines = lay(fn, 40, false);
    const row = lines.find(l => stripAnsi(l.text).includes('qqq'))!;
    expect(row.kind).toBe('code');
    expect(row.scrollFrom).toBeDefined();
    expect(stripAnsi(row.text)).toContain('END');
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
  // Review fix (2026-10-02): a state file whose `files` is not a plain object is replaced.
  it('replaces a state file whose files entry is an array', () => {
    writeFileSync(join(dir, 'positions.json'), '{"version":1,"files":[]}');
    expect(loadPosition('a.md', dir)).toBeNull();
    savePosition('a.md', 12, dir);
    expect(loadPosition('a.md', dir)).toBe(12);
    expect(Array.isArray(JSON.parse(readFileSync(join(dir, 'positions.json'), 'utf8')).files)).toBe(false);
  });
  // Review fix (2026-10-16): once over the limit, pruning read `.at` on a damaged entry and threw,
  // and the catch-all then stopped every save for good.
  it('still saves and prunes when the file holds a damaged entry', () => {
    const files: Record<string, unknown> = { '/damaged.md': null, '/no-at.md': { line: 2 } };
    for (let i = 0; i < 510; i++) files[`/f${i}.md`] = { line: 5, at: 1000 + i };
    writeFileSync(join(dir, 'positions.json'), JSON.stringify({ version: 1, files }));
    savePosition('a.md', 9, dir);
    expect(loadSavedPosition('a.md', dir)?.line).toBe(9);
    const kept = JSON.parse(readFileSync(join(dir, 'positions.json'), 'utf8')).files;
    expect(Object.keys(kept).length).toBe(500);
    expect(kept['/damaged.md']).toBeUndefined();
    expect(kept['/no-at.md']).toBeUndefined();
  });
  it('keeps the row inside a block, and reads old line-only entries', () => {
    savePosition('p.md', { line: 1, row: 4, rows: 9 }, dir);    // deep in a paragraph on line 1: kept
    expect(loadSavedPosition('p.md', dir)).toEqual({ line: 1, row: 4, rows: 9 });
    savePosition('q.md', 30, dir);
    expect(loadSavedPosition('q.md', dir)).toEqual({ line: 30, row: 0, rows: 1 });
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
  it('reports a clipboard tool that is missing, and nothing when there is none', async () => {
    expect(await copyWithTool('x', null)).toBeNull();
    expect(await copyWithTool('x', ['scribe-no-such-clipboard-tool', []])).toBe('scribe-no-such-clipboard-tool not found');
    expect(await copyWithTool('x', ['true', []])).toBeNull();
    expect(await copyWithTool('x', ['false', []])).toBe('false failed (status 1)');
  });
});

describe('numbered search results', () => {
  it('sizes labels by the match count: 1, 2 or 3 digits, none for 0 or 1,000+', () => {
    const cases: [number, number][] = [[0, 0], [1, 1], [9, 1], [10, 2], [99, 2], [100, 3], [999, 3], [1000, 0], [2431, 0]];
    for (const [count, w] of cases) expect(labelWidth(count), `count ${count}`).toBe(w);
    expect(matchLabel(0, 1)).toBe('1');
    expect(matchLabel(8, 9)).toBe('9');
    expect(matchLabel(0, 10)).toBe('01');
    expect(matchLabel(98, 99)).toBe('99');
    expect(matchLabel(6, 100)).toBe('007');
    expect(matchLabel(998, 999)).toBe('999');
    expect(placeLabels([{ index: 0, start: 0, end: 5 }], 0)).toEqual([]);
    expect(placeLabels([{ index: 0, start: 0, end: 5 }], 1000)).toEqual([]);
  });
  it('words the status for too many, a missing number and a partial number', () => {
    expect(numberingStatus(999)).toBe('');
    expect(numberingStatus(1000)).toBe('1,000 matches, too many to number');
    expect(numberingStatus(2431)).toBe('2,431 matches, too many to number');
    expect(groupThousands(1234567)).toBe('1,234,567');
    expect(missingMessage('23', 17)).toBe('no match 23, there are 17');
    expect(missingMessage('7', 1)).toBe('no match 7, there is only 1');
    expect(typingPrompt('4', 60)).toBe('go to match 4_  Esc cancels the number');
  });
  it('jumps when the last digit of the width is typed, and rejects out-of-range numbers', () => {
    expect(feedDigit('', '3', 7)).toEqual({ kind: 'jump', index: 2 });
    expect(feedDigit('', '1', 1)).toEqual({ kind: 'jump', index: 0 });
    expect(feedDigit('', '0', 7)).toEqual({ kind: 'missing', typed: '0' });
    expect(feedDigit('', '8', 7)).toEqual({ kind: 'missing', typed: '8' });
    expect(feedDigit('', '0', 17)).toEqual({ kind: 'pending', typed: '0' });
    expect(feedDigit('0', '7', 17)).toEqual({ kind: 'jump', index: 6 });
    expect(feedDigit('2', '3', 17)).toEqual({ kind: 'missing', typed: '23' });
    expect(feedDigit('0', '0', 17)).toEqual({ kind: 'missing', typed: '00' });
    expect(feedDigit('10', '0', 100)).toEqual({ kind: 'jump', index: 99 });
    expect(feedDigit('99', '9', 999)).toEqual({ kind: 'jump', index: 998 });
    expect(feedDigit('', '1', 0)).toEqual({ kind: 'ignored' });
    expect(feedDigit('', '1', 1000)).toEqual({ kind: 'ignored' });
    // A stale partial number longer than the width (cannot normally happen) starts over.
    expect(feedDigit('12', '5', 9)).toEqual({ kind: 'jump', index: 4 });
  });
  it('draws a label in the cells just before its match, even for a one-cell match', () => {
    const placed = placeLabels([{ index: 3, start: 6, end: 7 }, { index: 4, start: 10, end: 12 }], 12);
    expect(placed).toEqual([{ index: 3, start: 4, label: '04' }, { index: 4, start: 8, label: '05' }]);
    // The label ends exactly where the match starts: no cell of the match is covered.
    for (const p of placed) expect(p.start + p.label.length).toBe([6, 10][placed.indexOf(p)]);
  });
  it('keeps the matched text fully visible: "Search" reads "1Search", not "1earch"', () => {
    const lines = lay('Use Search here', 40);
    const [m] = findMatches(lines, 'Search');
    const line = lines[m!.line]!;
    const labels = placeLabels([{ index: 0, start: m!.start, end: m!.end }], 1);
    expect(labels).toEqual([{ index: 0, start: m!.start - 1, label: '1' }]);
    const out = stripAnsi(renderRow(line, { labels, labelStyle: { bold: true } }));
    expect(out).toContain('Use1Search here');
    expect(out).not.toContain('1earch');
  });
  it('uses the left margin for a match at the start of the content, and skips a label left of column 0', () => {
    const lines = lay('Start of line', 40);
    const [m] = findMatches(lines, 'Start');
    expect(m!.start).toBe(2);
    const on = [{ index: 0, start: m!.start, end: m!.end }];
    expect(placeLabels(on, 12)).toEqual([{ index: 0, start: 0, label: '01' }]);
    expect(stripAnsi(renderRow(lines[m!.line]!, { labels: placeLabels(on, 12) }))).toBe('01Start of line');
    expect(placeLabels(on, 120)).toEqual([]); // three digits would start at column -1
    expect(placeLabels([{ index: 0, start: 0, end: 3 }], 1)).toEqual([]);
  });
  it('a wider label covers the tail of the preceding text but never another match', () => {
    // "ab cd": match "cd" at 5..7 with a 3-digit label takes columns 2..5 (the "b" and the space).
    expect(placeLabels([{ index: 0, start: 5, end: 7 }], 100)).toEqual([{ index: 0, start: 2, label: '001' }]);
    // Another match inside those cells blocks the label; the earlier match keeps its own.
    expect(placeLabels([{ index: 0, start: 2, end: 3 }, { index: 1, start: 5, end: 7 }], 100)).toEqual([]);
    expect(placeLabels([{ index: 0, start: 3, end: 4 }, { index: 1, start: 5, end: 7 }], 10)).toEqual([{ index: 0, start: 1, label: '01' }]);
    expect(feedDigit('0', '2', 10)).toEqual({ kind: 'jump', index: 1 }); // the unlabelled match is still reachable
  });
  it('labels the first of two adjacent matches and skips the second, whose label would cover the first', () => {
    const lines = lay('aaaa', 40);
    const m = findMatches(lines, 'aa').map((x, index) => ({ index, start: x.start, end: x.end }));
    expect(m.map(x => [x.start, x.end])).toEqual([[2, 4], [4, 6]]);
    expect(placeLabels(m, 12).map(p => [p.start, p.label])).toEqual([[0, '01']]);
    expect(placeLabels(m, 120)).toEqual([]); // three digits: the first would start at -1, the second covers the first
    // Two labels never overlap: the earlier match wins.
    expect(placeLabels([{ index: 0, start: 4, end: 5 }, { index: 1, start: 7, end: 8 }], 100)).toEqual([{ index: 0, start: 1, label: '001' }]);
    // Overlapping ranges (not produced by findMatches): the earlier match keeps its label.
    expect(placeLabels([{ index: 1, start: 3, end: 6 }, { index: 0, start: 2, end: 4 }], 5)).toEqual([{ index: 0, start: 1, label: '1' }]);
  });
  it('counts wide characters as two cells, and a label on half a wide character keeps the row width', () => {
    const lines = lay('x 日本 y 日 z', 40);
    const m = findMatches(lines, '日本').concat(findMatches(lines, '日').slice(1));
    const on = m.map((x, index) => ({ index, start: x.start, end: x.end }));
    expect(on.map(x => x.end - x.start)).toEqual([4, 2]);
    const placed = placeLabels(on, 100);
    expect(placed.map(p => p.label)).toEqual(['001', '002']);
    const line = lines[m[0]!.line]!;
    const out = renderRow(line, { labels: placed, labelStyle: { bold: true } });
    expect(stripAnsi(out)).toBe(' 001日本002日 z');
    expect(stringWidth(stripAnsi(out))).toBe(stringWidth(stripAnsi(line.text)));
    // A one-digit label on the second cell of a preceding wide character: that character becomes a space.
    const wide = lay('日x', 40);
    const [xm] = findMatches(wide, 'x');
    const one = placeLabels([{ index: 0, start: xm!.start, end: xm!.end }], 1);
    expect(one).toEqual([{ index: 0, start: xm!.start - 1, label: '1' }]);
    const row = stripAnsi(renderRow(wide[xm!.line]!, { labels: one }));
    expect(row).toBe('   1x');
    expect(stringWidth(row)).toBe(stringWidth(stripAnsi(wide[xm!.line]!.text)));
  });
  it('skips a label whose cells are clipped in no-wrap mode', () => {
    const lines = lay('word '.repeat(6) + 'edge', 40);
    const [m] = findMatches(lines, 'edge');
    const on = [{ index: 0, start: m!.start, end: m!.end }];
    expect(placeLabels(on, 1)).toEqual([{ index: 0, start: m!.start - 1, label: '1' }]);
    // The pane starts at the match: the cells before it are scrolled out of view to the left.
    const from = m!.start;
    expect(placeLabels(on, 1, (a) => a >= from)).toEqual([]);
    // The pane starts one cell before the match: a 1-digit label fits, a 2-digit one would be cut.
    expect(placeLabels(on, 1, (a) => a >= from - 1)).toHaveLength(1);
    expect(placeLabels(on, 10, (a) => a >= from - 1)).toEqual([]);
  });
  it('changes the width with the count after a recompute (17 matches to 9: 07 becomes 7)', () => {
    const before = findMatches(lay(Array.from({ length: 17 }, () => 'hit').join('\n\n')), 'hit');
    const after = findMatches(lay(Array.from({ length: 9 }, () => 'hit').join('\n\n')), 'hit');
    expect(before).toHaveLength(17);
    expect(matchLabel(6, before.length)).toBe('07');
    expect(matchLabel(6, after.length)).toBe('7');
  });
  it('layers numbers over highlights, keeping the selection visible under a number', () => {
    const lines = lay('find me', 40);
    const line = lines.find(l => l.text)!;
    const [m] = findMatches(lines, 'find');
    const labels = placeLabels([{ index: 0, start: m!.start, end: m!.end }], 1);
    const out = renderRow(line, {
      marks: [{ start: m!.start, end: m!.end, style: { bg: 3 } }],
      labels, labelStyle: { bg: 13 }, labelSelectedStyle: { inverse: true, underline: true }, selected: [0, 40],
    });
    expect(stripAnsi(out)).toBe(' 1find me');
    expect(out).toContain('\x1b[4;7m1'); // selected number: inverse kept
    const unselected = renderRow(line, { labels, labelStyle: { bg: 13 } });
    expect(unselected).toContain('\x1b[105m1');
  });
});
