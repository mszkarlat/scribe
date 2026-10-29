// mdast → Line[]: the pre-rendered document the viewer scrolls through.
import type { Blockquote, Definition, FootnoteDefinition, List, ListItem, Paragraph, Root, RootContent } from 'mdast';
import { walk } from '../document.js';
import { expandTabs, pushAll, renderSegments, sanitise, seg, segmentsWidth, splitByWidth, truncateSegments, type Segment, type Style, PLAIN, textWidth } from '../style/text.js';
import { theme } from '../style/theme.js';
import type { HighlightFn } from '../highlight.js';
import { footnoteNumber, plainText, renderInline, type InlineContext, MAX_DEPTH, deepText } from './inline.js';
import { wrapSegments } from './wrap.js';
import { frameLines, renderCode, type CodeRow } from './code.js';
import { renderTable } from './table.js';
import { diagramListing } from '../diagram/fallback.js';
import { idSgr, placeholderCells } from '../diagram/kitty.js';
import type { DiagramStatus } from '../diagram/service.js';

export type LineKind =
  | 'text' | 'heading' | 'code' | 'diagram' | 'table' | 'rule' | 'blank' | 'html' | 'frontmatter' | 'footnote';

export interface Line {
  /** Final ANSI string, margin included. Never wider than the layout width. */
  text: string;
  /** Display width in cells. */
  width: number;
  /** Source line range [start, end] (1-based) this line came from, if known. */
  source: [number, number] | null;
  /** Id shared by every line of one leaf block. */
  block: number;
  kind: LineKind;
  /** On the first line of a heading: its level (1-6) and readable text (from the syntax tree). */
  heading?: { level: number; text: string };
  /** Links on this line: target and cell range [start, end), margin included. */
  links?: LinkRange[];
  /**
   * On rows of framed blocks (code, diagram listings) that hold code: the cell range of the code
   * itself, frame and right padding excluded. `cont` marks a soft-wrap continuation of the previous row.
   */
  code?: { start: number; end: number; cont: boolean };
  /**
   * No-wrap mode only, on code and table rows: the first cell that scrolls sideways. Cells before
   * it (the margin, list and quote prefixes) stay put. Such rows may be wider than the layout width.
   */
  scrollFrom?: number;
}

export interface LinkRange { url: string; start: number; end: number }

export interface LayoutOptions {
  width: number;
  /** Emit ANSI colour (default true). */
  color?: boolean;
  /** Left and right margin in cells (default 2). */
  margin?: number;
  highlight?: HighlightFn | undefined;
  /** Image lookup for mermaid fences (sync; a miss returns `pending`). Absent: no images. */
  diagram?: ((source: string, maxCols: number) => DiagramStatus) | undefined;
  /** What to show for a mermaid fence that has no image: its source (default) or a text listing. */
  diagramText?: 'source' | 'listing' | undefined;
  /** Soft-wrap code blocks and fit tables to the width (default). Off: both keep their natural width. */
  wrap?: boolean | undefined;
}

interface SLine {
  segs: Segment[];
  kind: LineKind;
  block: number;
  source: [number, number] | null;
  /** Width of the block's own segments (before list/quote prefixes are added in front). */
  own?: number;
  /** Code range relative to the block's own segments (see `Line.code`). */
  code?: CodeRow['code'];
  heading?: { level: number; text: string };
}

interface Ctx extends InlineContext {
  highlight: HighlightFn | undefined;
  diagram: LayoutOptions['diagram'];
  diagramText: 'source' | 'listing';
  wrap: boolean;
  nextBlock: number;
  listDepth: number;
  footnoteDefs: Map<string, FootnoteDefinition>;
}

type Positioned = { position?: { start: { line: number }; end: { line: number } } | undefined };

function sourceOf(n: Positioned): [number, number] | null {
  return n.position ? [n.position.start.line, n.position.end.line] : null;
}

export function layout(tree: Root, opts: LayoutOptions): Line[] {
  const margin = opts.margin ?? 2;
  const width = Math.max(10, opts.width - 2 * margin);
  const ctx: Ctx = {
    definitions: new Map(),
    footnotes: new Map(),
    highlight: opts.highlight && budgeted(opts.highlight),
    diagram: opts.diagram,
    diagramText: opts.diagramText ?? 'source',
    wrap: opts.wrap ?? true,
    nextBlock: 0,
    listDepth: 0,
    depth: 0,
    footnoteDefs: new Map(),
  };
  collectDefinitions(tree, ctx);

  const lines = blocks(tree.children, width, ctx, false);
  const footnotes = renderFootnotes(width, ctx);
  if (footnotes.length) {
    lines.push(blank(), { segs: [seg('─'.repeat(Math.min(width, 20)), theme.rule)], kind: 'rule', block: -1, source: null });
    pushAll(lines, footnotes);
  }
  // One blank line of top margin, like glow.
  const color = opts.color ?? true;
  const pad = ' '.repeat(margin);
  const out: Line[] = [{ text: '', width: 0, source: null, block: -1, kind: 'blank' }];
  for (const l of lines) {
    const total = segmentsWidth(l.segs);
    // In no-wrap mode code and table rows keep their natural width; the viewer clips them.
    const scrolls = !ctx.wrap && l.own !== undefined && (l.kind === 'code' || l.kind === 'table');
    // Absurd nesting can push a line past the width; never let that reach the terminal.
    const segs = !scrolls && total > width ? truncateSegments(l.segs, width) : l.segs;
    const text = segs.length ? pad + renderSegments(segs, color) : '';
    const line: Line = { text, width: segs.length ? margin + segmentsWidth(segs) : 0, source: l.source, block: l.block, kind: l.kind };
    const prefix = margin + total - (l.own ?? total);
    if (l.heading) line.heading = l.heading;
    if (l.code) line.code = { start: prefix + l.code.start, end: Math.min(line.width, prefix + l.code.end), cont: l.code.cont };
    if (scrolls) line.scrollFrom = prefix;
    const links = linkRanges(segs, margin);
    if (links.length) line.links = links;
    out.push(line);
  }
  return out;
}

/** Cell ranges of segments carrying a link target; adjacent segments with one target merge. */
function linkRanges(segs: readonly Segment[], margin: number): LinkRange[] {
  const out: LinkRange[] = [];
  let col = margin;
  for (const s of segs) {
    const w = textWidth(s.text);
    const url = s.style.href;
    if (url && w > 0) {
      const last = out[out.length - 1];
      if (last && last.url === url && last.end === col) last.end = col + w;
      else out.push({ url, start: col, end: col + w });
    }
    col += w;
  }
  return out;
}

/** Reference definitions, first one of a label wins (as in GFM). Walked without recursion: nesting is unbounded. */
function collectDefinitions(tree: Root, ctx: Ctx): void {
  for (const node of walk(tree)) {
    if (node.type === 'definition') {
      const key = node.identifier.toLowerCase();
      if (!ctx.definitions.has(key)) ctx.definitions.set(key, node);
    } else if (node.type === 'footnoteDefinition') {
      if (!ctx.footnoteDefs.has(node.identifier)) ctx.footnoteDefs.set(node.identifier, node);
    }
  }
}

const blank = (): SLine => ({ segs: [], kind: 'blank', block: -1, source: null });

/** Render sibling blocks, separated by one blank line unless `tight`. */
function blocks(nodes: readonly RootContent[], width: number, ctx: Ctx, tight: boolean): SLine[] {
  const out: SLine[] = [];
  ctx.depth++;
  try {
    for (const n of nodes) {
      const lines = block(n, width, ctx, tight);
      if (!lines.length) continue;
      if (out.length && !tight) out.push(blank());
      pushAll(out, lines);
    }
  } finally { ctx.depth--; }
  return out;
}

function leaf(segsLines: Segment[][], kind: LineKind, node: Positioned, ctx: Ctx): SLine[] {
  const block = ctx.nextBlock++;
  const source = sourceOf(node);
  return segsLines.map(segs => ({ segs, kind, block, source }));
}

/** A framed block: rows keep their code range and own width, so prefixes added later can be measured. */
function framedLeaf(rows: CodeRow[], kind: LineKind, node: Positioned, ctx: Ctx): SLine[] {
  const block = ctx.nextBlock++;
  const source = sourceOf(node);
  return rows.map(r => {
    const l: SLine = { segs: r.segs, kind, block, source, own: segmentsWidth(r.segs) };
    if (r.code) l.code = r.code;
    return l;
  });
}

function block(node: RootContent, width: number, ctx: Ctx, tight: boolean): SLine[] {
  // Nesting deeper than any real document (`>` 5,000 times) would overflow the stack: flatten it to text.
  if (ctx.depth >= MAX_DEPTH) return leaf(wrapSegments([seg(sanitise(deepText(node)).replace(/\s+/g, ' '), PLAIN)], width), 'text', node, ctx);
  switch (node.type) {
    case 'paragraph':
      return leaf(wrapSegments(renderInline(node.children, PLAIN, ctx), width), 'text', node, ctx);

    case 'heading': {
      const depth = Math.min(6, Math.max(1, node.depth));
      const style = theme.heading[depth - 1]!;
      const marker = '#'.repeat(depth) + ' ';
      const body = renderInline(node.children, style, ctx);
      const wrapped = wrapSegments(body, Math.max(1, width - marker.length));
      const lines = wrapped.map((l, i) => (i === 0 ? [seg(marker, theme.headingMarker), ...l] : [seg(' '.repeat(marker.length), PLAIN), ...l]));
      if (depth === 1) lines.push([seg('━'.repeat(Math.max(1, width)), theme.h1Rule)]);
      const out = leaf(lines, 'heading', node, ctx);
      out[0]!.heading = { level: depth, text: plainText(node.children) };
      return out;
    }

    case 'thematicBreak':
      return leaf([[seg('─'.repeat(Math.max(1, width)), theme.rule)]], 'rule', node, ctx);

    case 'blockquote':
      return blockquote(node, width, ctx);

    case 'list':
      return list(node, width, ctx);

    case 'code': {
      const lang = node.lang ?? null;
      if (lang && /^mermaid\b/i.test(lang)) return framedLeaf(diagram(node.value, width, ctx), 'diagram', node, ctx);
      const bare = (node.data as { bare?: boolean } | undefined)?.bare === true;
      return framedLeaf(renderCode(node.value, lang, width, ctx.highlight, ctx.wrap, bare), 'code', node, ctx);
    }

    case 'table':
      return leaf(renderTable(node, width, ctx, ctx.wrap), 'table', node, ctx).map(l => ({ ...l, own: segmentsWidth(l.segs) }));

    case 'html':
      return leaf(sanitise(node.value).split('\n').flatMap(l => splitByWidth([seg(expandTabs(l), theme.html)], width)), 'html', node, ctx);

    case 'definition':
      return [];

    case 'footnoteDefinition':
      return []; // rendered at the end of the document

    default: {
      const any = node as { type: string; value?: string; children?: RootContent[] };
      if (any.type === 'yaml' || any.type === 'toml') return frontMatter(any.value ?? '', any.type, width, node, ctx);
      if (any.children) return blocks(any.children, width, ctx, tight);
      if (typeof any.value === 'string') return leaf(sanitise(any.value).split('\n').flatMap(l => splitByWidth([seg(expandTabs(l), PLAIN)], width)), 'text', node, ctx);
      return [];
    }
  }
}

/** A renderer's error message as one line of plain text (a module loader's message has a stack in it). */
const oneLine = (s: string) => sanitise(s).replace(/\s+/g, ' ').trim();

/** A mermaid fence: image placeholder rows when rendered, otherwise a text listing or the source. */
function diagram(source: string, width: number, ctx: Ctx): CodeRow[] {
  source = sanitise(source);
  const status = ctx.diagram?.(source, width);
  if (status?.state === 'ready') {
    const { imageId, cols, rows } = status.placement;
    const style: Style = { fgSgr: idSgr(imageId) };
    const lines: CodeRow[] = [];
    for (let r = 0; r < rows; r++) lines.push({ segs: [seg(placeholderCells(r, cols), style)] });
    return lines;
  }
  const wantListing = ctx.diagramText === 'listing' || status?.state === 'failed';
  if (wantListing) {
    const listing = diagramListing(source);
    if (listing) {
      const lines = listing.lines.slice();
      if (status?.state === 'failed') lines.unshift([seg(`image failed: ${oneLine(status.error)}`, theme.url)], []);
      return frameLines(lines, `${listing.title} · text`, width);
    }
    if (status?.state === 'failed') {
      // No listing for this type: the (highlighted) source, with the error on top so it is not lost.
      const src = expandTabs(source);
      const code = (ctx.highlight?.(src, 'mermaid')) ?? src.split('\n').map(l => [seg(l, PLAIN)]);
      return frameLines([[seg(`image failed: ${oneLine(status.error)}`, theme.url)], []].concat(code), 'mermaid', width);
    }
  }
  return renderCode(source, 'mermaid', width, ctx.highlight);
}

/** Prefix lines with a marker (first line) and indent (rest). Blank lines stay blank. */
function prefixLines(lines: SLine[], first: Segment[], rest: Segment[]): SLine[] {
  return lines.map((l, i) => (i > 0 && !l.segs.length ? l : { ...l, segs: [...(i === 0 ? first : rest), ...l.segs] }));
}

const ALERT = /^\[!(NOTE|TIP|IMPORTANT|WARNING|CAUTION)\]\s*/i;

function blockquote(node: Blockquote, width: number, ctx: Ctx): SLine[] {
  let children = node.children;
  let barStyle: Style = theme.quoteBar;
  const out: SLine[] = [];
  const first = children[0];
  if (first?.type === 'paragraph' && first.children[0]?.type === 'text') {
    const m = ALERT.exec(first.children[0].value);
    if (m) {
      const kind = m[1]!.toUpperCase();
      barStyle = { fg: theme.alert[kind]!.fg ?? 7 };
      const rest = first.children[0].value.slice(m[0].length);
      const para: Paragraph = { ...first, children: [{ type: 'text', value: rest }, ...first.children.slice(1)] };
      if (!rest && para.children.length === 1) children = children.slice(1);
      else children = [para, ...children.slice(1)];
      out.push({ segs: [seg(kind, theme.alert[kind]!)], kind: 'text', block: ctx.nextBlock++, source: sourceOf(first) });
    }
  }
  pushAll(out, blocks(children, Math.max(1, width - 2), ctx, false));
  const bar = [seg('▌ ', barStyle)];
  const bareBar = [seg('▌', barStyle)];
  return out.map(l => ({ ...l, segs: [...(l.segs.length ? bar : bareBar), ...l.segs] }));
}

function list(node: List, width: number, ctx: Ctx): SLine[] {
  const tight = !node.spread;
  const ordered = !!node.ordered;
  const start = node.start ?? 1;
  const bullets = ['•', '◦', '▪'];
  const bullet = bullets[ctx.listDepth % bullets.length]!;
  const markerWidth = ordered ? String(start + node.children.length - 1).length + 2 : 2;
  const out: SLine[] = [];
  ctx.listDepth++;
  node.children.forEach((item: ListItem, i) => {
    let marker: Segment[];
    if (ordered) marker = [seg(`${String(start + i).padStart(markerWidth - 2)}. `, theme.bullet)];
    else marker = [seg(bullet + ' ', theme.bullet)];
    if (item.checked === true) marker.push(seg('[✓] ', theme.taskDone));
    else if (item.checked === false) marker.push(seg('[ ] ', theme.taskOpen));
    const mw = segmentsWidth(marker);
    const indent = [seg(' '.repeat(mw), PLAIN)];
    const itemTight = tight && !item.spread;
    let inner = blocks(item.children, Math.max(1, width - mw), ctx, itemTight);
    if (!inner.length) inner = [{ segs: [], kind: 'text', block: ctx.nextBlock++, source: sourceOf(item) }];
    if (out.length && !tight) out.push(blank());
    pushAll(out, prefixLines(inner, marker, indent));
  });
  ctx.listDepth--;
  return out;
}

function frontMatter(value: string, kind: string, width: number, node: Positioned, ctx: Ctx): SLine[] {
  const lines: Segment[][] = [];
  const label = ` ${kind} front matter `;
  lines.push([seg('┄'.repeat(2), theme.frontMatter), seg(label, theme.frontMatterLabel), seg('┄'.repeat(Math.max(0, width - textWidth(label) - 2)), theme.frontMatter)]);
  for (const l of sanitise(value).split('\n')) pushAll(lines, splitByWidth([seg(expandTabs(l), theme.frontMatter)], width));
  lines.push([seg('┄'.repeat(Math.max(1, width)), theme.frontMatter)]);
  return leaf(lines, 'frontmatter', node, ctx);
}

/**
 * Highlighting is bounded per block, but a document can hold any number of blocks: past this much
 * time in one layout the remaining blocks are shown plain (cache hits cost nothing, so a second
 * layout of the same document highlights more).
 */
const HIGHLIGHT_BUDGET_MS = 200;

function budgeted(fn: HighlightFn): HighlightFn {
  let spent = 0;
  return (code, lang) => {
    if (spent > HIGHLIGHT_BUDGET_MS) return null;
    const t = performance.now();
    try { return fn(code, lang); } finally { spent += performance.now() - t; }
  };
}

/** Kinds that keep their own kind inside a footnote: selection, no-wrap and tests rely on them. */
const FRAMED = new Set<LineKind>(['code', 'table', 'diagram']);

function renderFootnotes(width: number, ctx: Ctx): SLine[] {
  if (!ctx.footnoteDefs.size) return [];
  // Referenced footnotes first in reference order, then unreferenced definitions. A definition can
  // reference a footnote of its own, which gets its number as it is met: the queue grows while it runs.
  const ids: string[] = [];
  const queued = new Set<string>();
  const enqueue = (keys: Iterable<string>) => { for (const id of keys) if (ctx.footnoteDefs.has(id) && !queued.has(id)) { queued.add(id); ids.push(id); } };
  enqueue(ctx.footnotes.keys());
  const out: SLine[] = [];
  for (let i = 0; i < ids.length; i++) {
    const id = ids[i]!;
    const def = ctx.footnoteDefs.get(id)!;
    const n = footnoteNumber(ctx, id);
    const label = `[${n}] `;
    const inner = blocks(def.children, Math.max(1, width - label.length), ctx, true);
    const lines = inner.length ? inner : [{ segs: [], kind: 'footnote' as LineKind, block: ctx.nextBlock++, source: sourceOf(def) }];
    pushAll(out, prefixLines(lines, [seg(label, theme.footnoteLabel)], [seg(' '.repeat(label.length), PLAIN)]).map(l => (FRAMED.has(l.kind) ? l : { ...l, kind: 'footnote' as LineKind })));
    enqueue(ctx.footnotes.keys());
    if (i === ids.length - 1) enqueue(ctx.footnoteDefs.keys());
  }
  return out;
}
