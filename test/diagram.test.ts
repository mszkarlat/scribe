import { describe, expect, it } from 'vitest';
import { mkdtempSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import stringWidth from 'string-width';
import { readFixture } from './helpers.js';
import { detectDiagram } from '../src/diagram/detect.js';
import { c4ToFlowchart, parseC4 } from '../src/diagram/c4.js';
import { diagramListing } from '../src/diagram/fallback.js';
import { blend, inlineSvgVariables, svgSize } from '../src/diagram/svg.js';
import { renderDiagram } from '../src/diagram/render.js';
import { placeholderCells, transmitSequence, idSgr } from '../src/diagram/kitty.js';
import { DiagramCache } from '../src/diagram/cache.js';
import { CapsProbe } from '../src/term/caps.js';
import { KeyDecoder } from '../src/term/input.js';

/** Run a chunk through the decoder as the viewer does: replies to the probe, keys typed (as text). */
function typedThrough(p: CapsProbe, d: KeyDecoder, chunk: string): string {
  let typed = '';
  for (const k of d.feed(chunk)) {
    if (k.kind === 'reply') p.reply(k.seq);
    else if (k.kind === 'key') typed += k.name;
  }
  return typed;
}
import { segmentsText, stripAnsi } from './helpers.js';
import { parseMarkdown } from '../src/document.js';
import { layout } from '../src/layout/index.js';

const fences = () => [...readFixture('architecture.md').matchAll(/```mermaid\n([\s\S]*?)```/g)].map(m => m[1]!);
const [c4ctx, c4cont, state] = fences() as [string, string, string];

describe('detectDiagram', () => {
  it('identifies types, skipping comments and config blocks', () => {
    expect(detectDiagram(c4ctx).type).toBe('c4');
    expect(detectDiagram(c4cont).c4Kind).toBe('Container');
    expect(detectDiagram(state).type).toBe('state');
    expect(detectDiagram('%% comment\n\ngraph LR\n a-->b').type).toBe('flowchart');
    expect(detectDiagram('---\nconfig: x\n---\nsequenceDiagram\n A->>B: hi').type).toBe('sequence');
    expect(detectDiagram('pie\n "a": 1').type).toBe('unknown');
  });
});

describe('C4 translator', () => {
  it('keeps every element and relationship of the context diagram', () => {
    const m = parseC4(c4ctx);
    expect(m.elements.map(e => e.alias)).toEqual(['dev', 'swarm', 'claude', 'codex', 'agy', 'git']);
    expect(m.elements.filter(e => e.external).length).toBe(4);
    expect(m.rels.length).toBe(8);
    expect(m.unknown).toEqual([]);
    expect(c4ToFlowchart(m)).toMatchSnapshot();
  });
  it('nests boundaries as subgraphs and carries technology and descriptions', () => {
    const m = parseC4(c4cont);
    expect(m.boundaries.map(b => b.alias)).toEqual(['sa']);
    expect(m.elements.filter(e => e.boundary === 'sa').length).toBe(6);
    const fc = c4ToFlowchart(m);
    expect(fc).toContain('subgraph sa[');
    expect(fc).toContain('state[("');
    expect(fc).not.toMatch(/\["[^"\n]*\][^"\n]*"\]/); // no stray ] inside a label
    expect(fc).toMatchSnapshot();
  });
  it('reads named arguments and treats apostrophes as text', () => {
    const m = parseC4(`C4Container\n  Person(a, "A", $descr="hello")\n  Container(b, "B", $techn="Go", $descr="d", $tags="x")\n  Person(c, "Bob's", "it's")\n  Rel(a, b, $label="uses", $techn="https")`);
    expect(m.elements[0]!.desc).toBe('hello');
    expect(m.elements[1]).toMatchObject({ tech: 'Go', desc: 'd' });
    expect(m.elements[2]).toMatchObject({ label: "Bob's", desc: "it's" });
    expect(m.rels[0]).toMatchObject({ label: 'uses', tech: 'https' });
  });
  it('handles Rel_Back, BiRel, named args and unknown macros without failing', () => {
    const m = parseC4(`C4Context\n  Person(a, "A", $tags="x")\n  System_Ext(b, "B")\n  Rel_Back(a, b, "back")\n  BiRel(a, b, "both", "https")\n  Weird(a, b)\n  UpdateElementStyle(a, $bgColor="red")`);
    expect(m.rels).toEqual([
      { from: 'b', to: 'a', label: 'back', bidirectional: false },
      { from: 'a', to: 'b', label: 'both', tech: 'https', bidirectional: true },
    ]);
    expect(m.unknown).toEqual(['Weird(a, b)']);
    expect(c4ToFlowchart(m)).toContain('a <-->|both ‹https›| b');
  });
});

describe('text listings', () => {
  it('lists every state transition grouped by source state', () => {
    const l = diagramListing(state)!;
    const text = l.lines.map(segmentsText).join('\n');
    expect(l.title).toBe('state diagram');
    const transitions = (state.match(/-->/g) ?? []).length;
    expect((text.match(/→/g) ?? []).length).toBe(transitions);
    expect(text).toContain('gate_plan');
    expect(text).toContain('human approves');
    expect(text).not.toContain('_end');
    expect(text).toMatchSnapshot();
  });
  it('lists C4 elements by boundary, then relationships, then unknown macros', () => {
    const text = diagramListing(c4cont)!.lines.map(segmentsText).join('\n');
    expect(text).toContain('example-project (TypeScript, one npm package)  [boundary]');
    expect(text).toContain('  swarmd  (container, Node, long-lived)');
    expect(text).toContain('Relationships');
    expect(text).toMatchSnapshot();
  });
  it('lists flowchart nodes and edges, and sequence messages', () => {
    const f = diagramListing('graph LR\n  a[Start] --> b{Choice}\n  b -->|yes| c\n  subgraph g[Group]\n    c\n  end')!;
    expect(f.lines.map(segmentsText).join('\n')).toContain('a → b');
    const s = diagramListing('sequenceDiagram\n  participant A as Alice\n  A->>B: hello\n  B-->>A: hi back')!;
    const text = s.lines.map(segmentsText).join('\n');
    expect(text).toContain('A  (Alice)');
    expect(text).toContain('A → B  hello');
    expect(text).toContain('B ⇢ A  hi back');
  });
  it('returns null for types without a listing', () => {
    expect(diagramListing('pie\n "a": 1')).toBeNull();
  });
});

describe('SVG inlining and rasterising', () => {
  it('leaves no CSS variables or color-mix() behind and reads the viewBox', () => {
    const svg = '<svg viewBox="0 0 120 80" style="--bg:#000;--fg:#fff"><style>:root{--line:color-mix(in srgb, var(--fg) 40%, var(--bg));}</style><rect fill="var(--bg)" stroke="var(--line)"/></svg>';
    const out = inlineSvgVariables(svg);
    expect(out).not.toContain('var(');
    expect(out).not.toContain('color-mix(');
    expect(out).toContain('stroke="#666666"');
    expect(svgSize(svg)).toEqual({ width: 120, height: 80 });
  });
  it('renders each architecture diagram to a PNG sized for the pane', () => {
    for (const src of [c4ctx, c4cont, state]) {
      const r = renderDiagram({ source: src, colors: { bg: '#0d1117', fg: '#e6edf3' }, maxCols: 80, cellW: 10, cellH: 21 });
      expect(r.cols).toBeLessThanOrEqual(80);
      expect(r.rows).toBeGreaterThan(5);
      expect(r.png.subarray(0, 8)).toEqual(Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]));
      expect(r.width).toBe(r.cols * 10 * 2);
      // The terminal stretches the PNG to the cell box, so the PNG must already have the box's aspect ratio.
      expect(Math.abs(r.width / r.height - (r.cols * 10) / (r.rows * 21))).toBeLessThan(0.01);
    }
  });
  it('keeps the aspect ratio of a diagram taller than the placeholder table by narrowing it', () => {
    const tall = 'sequenceDiagram\n' + Array.from({ length: 400 }, (_, i) => `  A->>B: m${i}`).join('\n');
    const r = renderDiagram({ source: tall, colors: { bg: '#0d1117', fg: '#e6edf3' }, maxCols: 80, cellW: 10, cellH: 21 });
    expect(r.rows).toBe(297);
    expect(Math.abs(r.width / r.height - (r.cols * 10) / (r.rows * 21))).toBeLessThan(0.01);
  });
});

describe('Kitty encoding', () => {
  it('placeholder rows are exactly `cols` cells wide and carry no escapes', () => {
    const row = placeholderCells(3, 40);
    expect(stringWidth(row)).toBe(40);
    expect(row).not.toContain('\x1b');
    expect(idSgr(42)).toBe('38;5;42');
    expect(idSgr(0x010203)).toBe('38;2;1;2;3');
  });
  it('chunks transmissions at 4096 bytes of base64 with m=1 continuations', () => {
    const seq = transmitSequence(7, Buffer.alloc(10000, 1), 20, 5);
    const chunks = seq.split('\x1b\\').filter(Boolean);
    expect(chunks[0]).toMatch(/^\x1b_Ga=T,U=1,q=2,f=100,i=7,c=20,r=5,m=1;/);
    expect(chunks[chunks.length - 1]).toMatch(/^\x1b_Gm=0;/);
    expect(chunks.length).toBe(Math.ceil(Buffer.alloc(10000).toString('base64').length / 4096));
  });
  it('layout emits one placeholder line per image row with the image id as foreground', () => {
    const tree = parseMarkdown('# T\n\n```mermaid\nstateDiagram-v2\n  A --> B\n```\n');
    const lines = layout(tree, { width: 60, diagram: () => ({ state: 'ready', placement: { imageId: 42, cols: 20, rows: 3 } }) });
    const rows = lines.filter(l => l.kind === 'diagram');
    expect(rows.length).toBe(3);
    expect(rows[0]!.text).toContain('\x1b[38;5;42m');
    expect(rows[0]!.width).toBe(2 + 20);
    expect(stripAnsi(rows[0]!.text)).toContain('\u{10EEEE}');
  });
  it('layout shows the listing when images are disabled and the source while pending', () => {
    const tree = parseMarkdown('```mermaid\nstateDiagram-v2\n  A --> B: go\n```\n');
    const listing = layout(tree, { width: 60, diagram: () => ({ state: 'pending' }), diagramText: 'listing' });
    expect(stripAnsi(listing.map(l => l.text).join('\n'))).toContain('state diagram · text');
    const failed = layout(tree, { width: 60, diagram: () => ({ state: 'failed', error: 'boom' }) });
    expect(stripAnsi(failed.map(l => l.text).join('\n'))).toContain('image failed: boom');
    const noListing = layout(parseMarkdown('```mermaid\npie\n "a": 1\n```\n'), { width: 60, diagram: () => ({ state: 'failed', error: 'bad header' }) });
    expect(stripAnsi(noListing.map(l => l.text).join('\n'))).toContain('image failed: bad header');
    const pending = layout(tree, { width: 60, diagram: () => ({ state: 'pending' }) });
    expect(stripAnsi(pending.map(l => l.text).join('\n'))).toContain('A --> B: go');
  });
});

const PNG = Buffer.concat([Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), Buffer.from('rest-of-png')]);

describe('DiagramCache', () => {
  it('round-trips through disk', () => {
    const dir = mkdtempSync(join(tmpdir(), 'scribe-cache-'));
    try {
      const a = new DiagramCache(dir);
      a.set('k', { png: PNG, cols: 3, rows: 2, width: 30, height: 20 });
      const b = new DiagramCache(dir);
      const hit = b.get('k')!;
      expect(hit.cols).toBe(3);
      expect(hit.png.equals(PNG)).toBe(true);
      expect(new DiagramCache(dir, false).get('k')).toBeUndefined();
      expect(readdirSync(dir).filter(f => f.endsWith('.tmp'))).toEqual([]);
    } finally { rmSync(dir, { recursive: true, force: true }); }
  });
  // Review fix (2026-10-16): a damaged entry read as valid and made layout throw on every launch.
  it('treats a damaged entry as a miss', () => {
    const dir = mkdtempSync(join(tmpdir(), 'scribe-cache-'));
    try {
      const write = (meta: object, png: Buffer = PNG) => {
        writeFileSync(join(dir, 'k.json'), JSON.stringify(meta));
        writeFileSync(join(dir, 'k.png'), png);
        return new DiagramCache(dir).get('k');
      };
      expect(write({ cols: 3, rows: 400, width: 30, height: 20 })).toBeUndefined(); // past the placeholder table
      expect(write({ cols: 0, rows: 2, width: 30, height: 20 })).toBeUndefined();
      expect(write({ cols: 3, rows: 2 })).toBeUndefined();
      expect(write({ cols: 3, rows: 2, width: 30, height: 20 }, Buffer.from('not a png at all'))).toBeUndefined();
      expect(write({ cols: 3, rows: 2, width: 30, height: 20 })?.rows).toBe(2);
    } finally { rmSync(dir, { recursive: true, force: true }); }
  });
});

describe('CapsProbe', () => {
  it('asks for a reply: the graphics query must not carry a quiet flag', () => {
    const graphics = /\x1b_G([^;]*);/.exec(new CapsProbe(10).query())![1]!;
    expect(graphics).toContain('a=q');
    expect(graphics).not.toMatch(/(^|,)q=/);
  });
  // Since 2026-10-02 the key decoder separates replies from keys; the probe parses what it is handed.
  it('parses replies, strips them from input, and passes keys through', async () => {
    const p = new CapsProbe(5000);
    const d = new KeyDecoder();
    expect(typedThrough(p, d, 'j')).toBe('j');
    expect(typedThrough(p, d, '\x1b_Gi=31;OK\x1b\\\x1b[6;21;10t\x1b]10;rgb:cdcd/d6d6/f4f4\x1b\\\x1b]11;rgb:1e1e/1e1e/2e2e\x07k\x1b[?62;c')).toBe('k');
    await p.done;
    expect(p.result).toEqual({ graphics: true, cellW: 10, cellH: 21, fg: '#cdd6f4', bg: '#1e1e2e' });
  });
  it('holds back a partial reply until the rest arrives', () => {
    const p = new CapsProbe(5000);
    const d = new KeyDecoder();
    expect(typedThrough(p, d, '\x1b[6;2')).toBe('');
    expect(typedThrough(p, d, '1;10tq')).toBe('q');
    expect(p.result.cellH).toBe(21);
  });
  it('times out to defaults when the terminal never answers', async () => {
    const p = new CapsProbe(20);
    p.query();
    await p.done;
    expect(p.result).toEqual({ graphics: false, cellW: 8, cellH: 16, fg: null, bg: null });
  });
  it('still wins when the event loop was blocked past the timeout with replies waiting', async () => {
    // What happened in a real terminal: a 440 ms synchronous highlight pass outlasted the 400 ms
    // timer while the replies sat unread. Input queued for this loop turn must beat the timeout.
    const p = new CapsProbe(20);
    p.query();
    setImmediate(() => typedThrough(p, new KeyDecoder(), '\x1b_Gi=31;OK\x1b\\\x1b[6;21;10t\x1b[?62;c'));
    const until = Date.now() + 60;
    while (Date.now() < until) { /* block the loop past the timeout */ }
    await p.done;
    expect(p.result.graphics).toBe(true);
    expect(p.result.cellW).toBe(10);
  });
  it('parses and strips late replies, reports the change, and never holds keys back', async () => {
    const p = new CapsProbe(20);
    p.query();
    await p.done;
    const late: boolean[] = [];
    p.onLate = caps => late.push(caps.graphics);
    const d = new KeyDecoder();
    expect(typedThrough(p, d, '\x1b_Gi=31;OK\x1b\\j\x1b]11;rgb:0000/0000/0000\x1b\\')).toBe('j');
    expect(p.result.graphics).toBe(true);
    expect(p.result.bg).toBe('#000000');
    await new Promise(r => setTimeout(r, 200)); // no DA1 after them: reported once they settle
    expect(late).toEqual([true]);
    // A lone ESC is the decoder's to resolve (Escape after its short wait); the probe never holds it.
    expect(typedThrough(p, d, '\x1b')).toBe('');
    expect(d.flush()).toEqual([{ kind: 'key', name: 'escape' }]);
  });
});

// Review fixes (2026-10-16): the SVG pass and the sequence listing on hostile input.
describe('review fixes, diagrams', () => {
  it('leaves CSS-looking label text alone and never grows on an unclosed paren', () => {
    const svg = '<svg style="--gap: 4px"><style>.a { fill: var(--gap); }</style><text>a: var(b</text><text>CSS: var(--gap) and color-mix(in srgb, red 50%, blue);</text></svg>';
    const out = inlineSvgVariables(svg);
    expect(out.length).toBeLessThan(svg.length + 20);
    expect(out).toContain('<text>a: var(b</text>');
    expect(out).toContain('CSS: var(--gap) and color-mix(in srgb, red 50%, blue);');
    expect(out).toContain('fill: 4px;');
  });
  it('blends hex colours and leaves other colours as they are', () => {
    expect(blend('#000000', '#ffffff', 0.5)).toBe('#808080');
    expect(blend('#000', '#fff', 1)).toBe('#ffffff');
    expect(blend('red', '#fff', 0.5)).toBe('red');
    expect(inlineSvgVariables('<svg><style>.a { fill: color-mix(in srgb, red 50%, #fff); }</style></svg>')).not.toContain('NaN');
  });
  it('lists a sequence diagram with a long arrow-less line in linear time', () => {
    const src = 'sequenceDiagram\n  a' + ' '.repeat(80_000) + 'b\n  A->>B: hi';
    const t0 = performance.now();
    const lines = layout(parseMarkdown('```mermaid\n' + src + '\n```'), { width: 60, diagram: () => ({ state: 'pending' }), diagramText: 'listing' });
    expect(performance.now() - t0).toBeLessThan(500);
    expect(stripAnsi(lines.map(l => l.text).join('\n'))).toContain('hi');
  });
});
