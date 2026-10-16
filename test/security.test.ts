// Regressions for the security review of 2026-10-16: what a document, a file name or a paste
// must not be able to do to the terminal, the process or the machine.
import { describe, expect, it, vi } from 'vitest';
import { mkdtempSync, readdirSync, rmSync, statSync, utimesSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { sanitise } from '../src/style/text.js';
import { parseMarkdown } from '../src/document.js';
import { layout } from '../src/layout/index.js';
import { diagramListing } from '../src/diagram/fallback.js';
import { parseC4 } from '../src/diagram/c4.js';
import { MAX_WIDTH, parseArgs } from '../src/args.js';
import { describeTarget, resolveTarget } from '../src/nav/links.js';
import { writeFileAtomic } from '../src/atomic.js';
import { DiagramCache } from '../src/diagram/cache.js';
import { KeyDecoder } from '../src/term/input.js';
import { DiagramService } from '../src/diagram/service.js';
import { rasterWidth } from '../src/diagram/render.js';
import { inlineSvgVariables } from '../src/diagram/svg.js';
import { Viewer } from '../src/viewer.js';
import { budget } from './helpers.js';

// The diagram worker, replaced by one that fails every job at once, or never answers.
const worker = vi.hoisted(() => ({ answer: true, posted: 0 }));
vi.mock('node:worker_threads', async () => {
  const { EventEmitter } = await import('node:events');
  class Worker extends EventEmitter {
    postMessage(m: { id: number; request: { source: string } }): void {
      worker.posted++;
      if (!worker.answer) return;
      const ok = m.request.source.startsWith('ok');
      setImmediate(() => this.emit('message', ok
        ? { id: m.id, ok: true, png: new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0, 0, 0, 0]), cols: 1, rows: 1, width: 1, height: 1 }
        : { id: m.id, ok: false, error: 'nope' }));
    }
    unref(): void {}
    async terminate(): Promise<number> { return 0; }
  }
  return { Worker };
});

const ms = (f: () => void): number => { const t = performance.now(); f(); return performance.now() - t; };
const texts = (md: string, width = 80) => layout(parseMarkdown(md), { width, color: false }).map(l => l.text.trim()).filter(Boolean);
const sleep = (t: number) => new Promise(r => setTimeout(r, t));

describe('terminal output', () => {
  it('strips bidi overrides and the Kitty placeholder along with control characters', () => {
    expect(sanitise('a‮b⁦c\u{10eeee}d\x1be')).toBe('abcde');
  });

  it('never shows a file name raw in the status bar', () => {
    const v = new Viewer('x\x1b]52;c;cHduZWQ=\x07\x1b]0;PWNED\x07.md', parseMarkdown('# hi'), { mouse: false });
    v.relayout();
    const bar = (v as unknown as { statusBar(): string }).statusBar();
    expect(bar.replace(/\x1b\[[0-9;]*m/g, '')).not.toContain('\x1b'); // only our own SGR
    expect(bar).not.toContain('\x07');
  });

  it('joins soft line breaks in linear time and keeps the surrounding text', () => {
    expect(texts('a \n   b\tc')).toEqual(['a b c']);
    expect(texts('  a\n b')).toEqual(['a b']);
    expect(ms(() => texts('a' + ' '.repeat(200_000) + 'b'))).toBeLessThan(budget(1000));
    expect(ms(() => texts('a' + ' \t'.repeat(100_000) + 'b'))).toBeLessThan(budget(1000));
  });

  it('lists a sequence diagram in linear time and still reads every arrow', () => {
    expect(ms(() => diagramListing('sequenceDiagram\na-' + 'x'.repeat(100_000) + '!'))).toBeLessThan(budget(500));
    const listing = JSON.stringify(diagramListing('sequenceDiagram\nA->>B: hi\nA-xB: no\nA-)B: async\nA-->>B: back'));
    for (const word of ['hi', 'no', 'async', 'back']) expect(listing).toContain(word);
  });

  it('parses a C4 line in linear time', () => {
    expect(ms(() => parseC4('C4Context\nPerson(a, "b")' + ' '.repeat(40_000) + 'x'))).toBeLessThan(budget(300));
    expect(parseC4('C4Context\nPerson(a, "b")   {\n}').elements).toHaveLength(1);
  });

  it('sanitises what character references decode to, in every parsed field', () => {
    const md = [
      '![&#x202e;gnp.exe&#x10eeee;](x.png)', '', '![&#x202e;a][r]', '', '[r]: x.png', '',
      '```&#x202e;js&#x10eeee;\ncode\n```', '', '[a](&#x202e;http://x)', '', 'a[^n]', '', '[^n]: note &#x10eeee;',
    ].join('\n');
    const lines = layout(parseMarkdown(md), { width: 80, color: false });
    for (const l of lines) {
      expect(l.text).not.toMatch(/[\u202a-\u202e\u2066-\u2069]|\u{10eeee}/u);
      for (const r of l.links ?? []) expect(r.url).not.toMatch(/[\u202a-\u202e\u2066-\u2069]/);
    }
  });

  it('parses a document the GFM transforms cannot recurse through (Node 22 gives out near 5,000 quotes)', () => {
    expect(parseMarkdown('>'.repeat(20_000) + ' deep').children.length).toBe(1);
  });

  it('caps the piped width', () => {
    const r = parseArgs(['--width', '99999999', 'f.md']);
    expect(r.kind === 'run' && r.args.width).toBe(MAX_WIDTH);
  });
});

describe('rendering', () => {
  it('shows a code span that crosses a line ending as one span', () => {
    expect(texts('x `a\nb` y')).toEqual(['x a b y']);
  });

  it('keeps tabs and line endings out of image alt text', () => {
    const [line] = texts('![a\tb\nc](x.png)');
    expect(line).not.toMatch(/[\t]/);
    expect(line).toContain('a b c');
  });

  it('opens the link, not the image, for a badge inside a link', () => {
    const lines = layout(parseMarkdown('[![CI](badge.svg)](https://ci.example/)'), { width: 80, color: false });
    const urls = new Set(lines.flatMap(l => l.links ?? []).map(r => r.url));
    expect(urls).toEqual(new Set(['https://ci.example/']));
  });

  it('numbers footnotes in the order they are met, definitions included', () => {
    const lines = texts('a[^a] b[^a]\n\n[^c]: c\n[^a]: A refs [^b]\n[^b]: B');
    const notes = lines.filter(l => /^\[\d\]/.test(l));
    expect(notes.map(l => l.slice(0, 3))).toEqual(['[1]', '[2]', '[3]']);
    expect(notes[1]).toContain('B');
  });

  it('restarts tab stops on every line of a raw block', () => {
    expect(texts('```\na\tb\n\tc\n```').map(l => l.replace(/[│╭╮╰╯─ ]+$/g, '').replace(/^[│ ]+/, ''))).toContain('c');
    const [l1, l2] = texts('```\na\tb\n\tc\n```').slice(1, 3);
    expect(l1!.indexOf('b') - l1!.indexOf('a')).toBe(4);
    expect(l2!.indexOf('c') - l1!.indexOf('a')).toBe(4);
  });

  it('lays out a 50,000-line code block in well under a second when warm', () => {
    const tree = parseMarkdown('```\n' + 'const x = 1; // a line of code\n'.repeat(50_000) + '```');
    layout(tree, { width: 100, color: false });
    const t = ms(() => layout(tree, { width: 100, color: false }));
    expect(t).toBeLessThan(budget(3000)); // about 200 ms on a laptop; 1.8 s before frame pieces were memoised
  });
});

describe('links', () => {
  it('hands the desktop a canonical URL, so a planted file cannot shadow it', () => {
    expect(resolveTarget('https://x.command', '/d/x.md')).toEqual({ kind: 'open', target: 'https://x.command/' });
    expect(resolveTarget('https://Good.Example/a b', '/d/x.md')).toEqual({ kind: 'open', target: 'https://good.example/a%20b' });
    expect(resolveTarget('https://', '/d/x.md')).toMatchObject({ kind: 'refused', reason: 'malformed URL' });
    expect(resolveTarget('//x.example/a b', '/d/x.md')).toEqual({ kind: 'open', target: 'https://x.example/a%20b' });
    expect(resolveTarget('//', '/d/x.md')).toMatchObject({ kind: 'refused', reason: 'malformed URL' });
  });

  it('keeps only the mail parameters a client needs', () => {
    expect(resolveTarget('mailto:a@b.c?subject=hi&attach=/etc/passwd&body=x&attachment=~/.ssh/id_rsa', '/d/x.md'))
      .toEqual({ kind: 'open', target: 'mailto:a@b.c?subject=hi&body=x' });
    expect(resolveTarget('mailto:a@b.c', '/d/x.md')).toEqual({ kind: 'open', target: 'mailto:a@b.c' });
    expect(resolveTarget('mailto:?to=a@b.c&subject=C%2B%2B+and+c', '/d/x.md')).toEqual({ kind: 'open', target: 'mailto:?to=a@b.c&subject=C%2B%2B+and+c' });
    expect(describeTarget('mailto:a%40b.c')).toBe('mail to a@b.c');
  });

  it('names the real host first when saying what it opens', () => {
    expect(describeTarget('https://accounts.google.com:' + 'x'.repeat(200) + '@evil.example/signin')).toMatch(/^evil\.example \(/);
    expect(describeTarget('mailto:a@b.c?subject=x')).toBe('mail to a@b.c');
    expect(describeTarget('/real/path.pdf')).toBe('/real/path.pdf');
  });
});

describe('files', () => {
  it('writes private files atomically, with nothing left behind', () => {
    const dir = mkdtempSync(join(tmpdir(), 'scribe-atomic-'));
    try {
      const path = join(dir, 'f');
      writeFileAtomic(path, 'one');
      writeFileAtomic(path, 'two');
      expect(readdirSync(dir)).toEqual(['f']);
      expect(statSync(path).mode & 0o777).toBe(0o600);
    } finally { rmSync(dir, { recursive: true, force: true }); }
  });

  it('reads an oversized cached image as a miss', () => {
    const dir = mkdtempSync(join(tmpdir(), 'scribe-cache-'));
    try {
      const big = Buffer.alloc(8_000_001); big.set([0x89, 0x50, 0x4e, 0x47]);
      writeFileSync(join(dir, 'k.png'), big);
      writeFileSync(join(dir, 'k.json'), JSON.stringify({ cols: 1, rows: 1, width: 1, height: 1 }));
      expect(new DiagramCache(dir, true).get('k')).toBeUndefined();
    } finally { rmSync(dir, { recursive: true, force: true }); }
  });

  it('keeps the disk cache bounded', () => {
    const dir = mkdtempSync(join(tmpdir(), 'scribe-cache-'));
    try {
      const png = Buffer.concat([Buffer.from([0x89, 0x50, 0x4e, 0x47]), Buffer.alloc(1020)]);
      const entry = { png, cols: 1, rows: 1, width: 1, height: 1 };
      const pngs = () => readdirSync(dir).filter(n => n.endsWith('.png'));
      const byCount = new DiagramCache(dir, true, { entries: 20, bytes: Infinity });
      for (let i = 0; i < 30; i++) byCount.set(`k${i}`, entry);
      expect(pngs().length).toBe(20);
      expect(readdirSync(dir).filter(n => n.endsWith('.json')).length).toBe(20);
      expect(new DiagramCache(dir, true).get('k29')).toBeTruthy(); // the newest survives, on disk
      expect(new DiagramCache(dir, true).get('k0')).toBeUndefined();
      const byBytes = new DiagramCache(dir, true, { entries: Infinity, bytes: 10 * 1024 });
      byBytes.set('big', entry);
      expect(pngs().length).toBe(10);
      // Leftovers: a temporary file from a killed process, and a .json without its image.
      writeFileSync(join(dir, 'x.png.abc.tmp'), 'half');
      const old = new Date(Date.now() - 120_000);
      utimesSync(join(dir, 'x.png.abc.tmp'), old, old);
      writeFileSync(join(dir, 'orphan.json'), '{}');
      byBytes.set('another', entry);
      expect(readdirSync(dir)).not.toContain('x.png.abc.tmp');
      expect(readdirSync(dir)).not.toContain('orphan.json');
    } finally { rmSync(dir, { recursive: true, force: true }); }
  });
});

describe('input', () => {
  const names = (keys: ReturnType<KeyDecoder['feed']>) => keys.map(k => (k.kind === 'paste' ? `paste:${k.text.length}` : k.kind === 'key' ? k.name : k.kind));

  it('never types the tail of an oversized paste as keys', () => {
    const d = new KeyDecoder();
    expect(names(d.feed('\x1b[200~' + 'x'.repeat(70_000)))).toEqual(['paste:65536']);
    expect(names(d.feed('qe:!\x1b[20'))).toEqual([]);
    expect(names(d.feed('1~j'))).toEqual(['j']);
    expect(d.pending).toBe(false);
  });

  it('delivers a paste that stalled, and still discards the rest of it', () => {
    const d = new KeyDecoder();
    expect(names(d.feed('\x1b[200~hello ', 0))).toEqual([]);
    expect(d.expire(600)).toEqual([]); // a paste in progress is given longer than a key sequence
    expect(names(d.expire(2100))).toEqual(['paste:6']);
    expect(names(d.feed('qef\x1b[201~', 2200))).toEqual([]);
    expect(names(d.feed('j', 2300))).toEqual(['j']);
  });

  it('leaves discard mode after a quiet moment, so keys are never swallowed for good', () => {
    const d = new KeyDecoder();
    d.feed('\x1b[200~' + 'x'.repeat(70_000), 0);
    expect(names(d.feed('abc', 100))).toEqual([]);
    expect(d.nextExpiry(100)).toBe(500);
    expect(d.expire(700)).toEqual([]);
    expect(names(d.feed('\x03', 800))).toEqual(['c']);
  });

  it('hands the terminal to an editor with discard mode off', () => {
    const d = new KeyDecoder();
    d.feed('\x1b[200~' + 'x'.repeat(70_000));
    d.flush();
    expect(names(d.feed('j'))).toEqual(['j']);
  });

  it('does not count a split end marker as paste text', () => {
    const d = new KeyDecoder();
    expect(d.feed('\x1b[200~' + 'x'.repeat(65_533) + '\x1b[201')).toEqual([]);
    expect(names(d.feed('~'))).toEqual(['paste:65533']);
  });

  it('drops a runaway control sequence instead of holding it forever', () => {
    const d = new KeyDecoder();
    d.feed('\x1b[' + '1;'.repeat(3000));
    expect(d.pending).toBe(false);
  });
});

describe('diagram rendering', () => {
  const colors = { bg: '#000000', fg: '#ffffff' };
  const service = (answer: boolean, timeoutMs: number) => {
    worker.answer = answer; worker.posted = 0;
    const svc = new DiagramService({ cellW: 8, cellH: 16, colors, onReady: () => {}, cache: new DiagramCache('/nonexistent', false), timeoutMs });
    // One layout pass over a document of fences, the way the viewer drives the service.
    const layoutOf = (sources: string[]) => { svc.beginLayout(); const states = sources.map(src => svc.status(src, 80).state); svc.endLayout(); return { states, sequences: svc.pendingSequences() }; };
    const pass = (n: number) => layoutOf(Array.from({ length: n }, (_, i) => `pie\n${i}`)).states;
    return { svc, pass, layoutOf };
  };

  it('does not render a failed diagram again just because the document has more than 64', async () => {
    const { svc, pass } = service(true, 1000);
    pass(70);
    await vi.waitFor(() => expect(worker.posted).toBe(70));
    for (let i = 0; i < 5; i++) expect(new Set(pass(70))).toEqual(new Set(['failed']));
    await sleep(20);
    expect(worker.posted).toBe(70);
    await svc.close();
  });

  it('stops trying after three renders hit the deadline', async () => {
    const { svc, pass } = service(false, 5);
    pass(10);
    await vi.waitFor(() => expect(worker.posted).toBe(3));
    await vi.waitFor(() => expect(new Set(pass(10))).toEqual(new Set(['failed'])));
    expect(svc.status('pie\nnew', 80)).toMatchObject({ state: 'failed', error: expect.stringContaining('timed out') });
    await svc.close();
  });

  it('starts the timeout budget over once the slow fences are gone, and asks for another layout', async () => {
    const { svc, pass, layoutOf } = service(false, 5);
    pass(5);
    await vi.waitFor(() => expect(worker.posted).toBe(3));
    await vi.waitFor(() => expect(new Set(pass(5))).toEqual(new Set(['failed'])));
    // The reader edits every fence: the old ones are no longer asked for.
    const edited = layoutOf(['pie\nfixed 1', 'pie\nfixed 2']);
    expect(new Set(edited.states)).toEqual(new Set(['failed'])); // still "not tried" in this layout
    await sleep(20); // the service asked for another layout (onReady) once the budget reset
    expect(new Set(layoutOf(['pie\nfixed 1', 'pie\nfixed 2']).states)).toEqual(new Set(['pending']));
    expect(worker.posted).toBe(4);
    await svc.close();
  });

  it('transmits an image once, deletes it when no layout shows it, and again after the terminal lost it', async () => {
    const { svc, layoutOf } = service(true, 1000);
    layoutOf(['ok\n1']);
    await sleep(20);
    const first = layoutOf(['ok\n1']);
    expect(first.states).toEqual(['ready']);
    expect(first.sequences).toMatch(/a=T,.*i=1,/);
    expect(layoutOf(['ok\n1']).sequences).toBe(''); // already on the terminal
    expect(layoutOf([]).sequences).toMatch(/a=d,d=I,i=1,/);
    const again = layoutOf(['ok\n1']);
    expect(again.states).toEqual(['ready']);
    expect(again.sequences).toMatch(/a=T,.*i=1,/);
    svc.forgetTransmissions();
    expect(layoutOf(['ok\n1']).sequences).toMatch(/a=T,.*i=1,/);
    await svc.close();
  });

  it('keeps the previous frame\'s images when a layout fails half way', async () => {
    const { svc, layoutOf } = service(true, 1000);
    layoutOf(['ok\n1']);
    await sleep(20);
    layoutOf(['ok\n1']);
    svc.beginLayout(); // a layout that throws before endLayout
    expect(svc.pendingSequences()).toBe(''); // no delete: the old lines still show the image
    expect(layoutOf(['ok\n1']).sequences).toBe('');
    await svc.close();
  });

  it('refuses a fence over 50 KB without queueing it', () => {
    const { svc } = service(false, 1000);
    expect(svc.status('graph LR\n' + 'a-->b\n'.repeat(10_000), 80)).toMatchObject({ state: 'failed', error: expect.stringContaining('50,000 characters') });
  });

  it('keeps a tall, thin drawing inside the pixel budget', () => {
    const w = rasterWidth(36, { width: 36, height: 1_260_000 });
    expect(w * (w * 1_260_000 / 36)).toBeLessThanOrEqual(16_000_001);
    expect(rasterWidth(800, { width: 800, height: 600 })).toBe(1600);
  });

  it('removes a theme import whole and only inside <style>', () => {
    const svg = `<svg style="--a: red"><style>@import url('https://f/css2?wght@400;500');.a{fill:var(--a);}</style><text>@import x</text><text>a &amp; b</text></svg>`;
    const out = inlineSvgVariables(svg);
    expect(out).toContain('<text>@import x</text><text>a &amp; b</text>');
    expect(out).toContain('<style>.a{fill: red;}</style>');
  });
});
