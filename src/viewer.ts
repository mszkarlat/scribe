// The pager: holds the laid-out lines, handles keys, mouse and resize, draws frames.
import { basename } from 'node:path';
import type { Root } from 'mdast';
import { layout, type Line } from './layout/index.js';
import { fitTail, fitText, PLAIN, renderSegments, seg, textWidth, type Segment } from './style/text.js';
import { truncateCells } from './style/cells.js';
import { theme } from './style/theme.js';
import type { HighlightFn } from './highlight.js';
import { Screen } from './term/screen.js';
import { KeyDecoder, type Key } from './term/input.js';
import { CapsProbe, type Caps } from './term/caps.js';
import type { DiagramService } from './diagram/service.js';
import { deleteAllSequence } from './diagram/kitty.js';
import { copiedMessage, lineRange, selectionText, wordAt, type Pos, type Selection } from './nav/select.js';
import { findMatches, firstFrom, matchStatus, type Match } from './nav/search.js';
import { currentHeading, headingCount, headings, nextHeading, prevHeading, slug, type Heading } from './nav/outline.js';
import { assignHints, hintCount, hintPrompt, openExternal, resolveTarget, type Hint } from './nav/links.js';
import { renderRow, rowOverflow, scrollWidth, type Mark } from './nav/row.js';
import { copyWithTool, osc52 } from './nav/clipboard.js';

export interface ViewerOptions {
  mouse: boolean;
  highlight?: HighlightFn | undefined;
  /** Called on `r`: must return a freshly parsed tree. */
  reload?: () => Promise<Root>;
  /** Source line to open at (remembered position). */
  initialLine?: number | null | undefined;
}

const HELP: [string, string][] = [
  ['j k ↓ ↑', 'scroll one line'],
  ['d u', 'half page down / up'],
  ['space b PgDn PgUp', 'page down / up'],
  ['g G Home End', 'top / bottom'],
  ['/ n N', 'search; next / previous match'],
  ['o', 'outline: jump to a heading'],
  ['[ ]', 'previous / next heading'],
  ['f', 'number the links on screen, type one to open it'],
  ['mouse drag', 'select text, copied on release'],
  ['double / triple click', 'select a word / a line'],
  ['w', 'no-wrap: code and tables keep their width'],
  ['h l ← →', 'no-wrap: scroll the topmost wide block on'],
  ['', 'screen sideways (or wheel left/right on it)'],
  ['F', 'follow mode: jump to the end on every change'],
  ['r', 'reload the file'],
  ['?', 'toggle this help'],
  ['Esc', 'clear selection or search, else quit'],
  ['q Ctrl-C', 'quit'],
];

/** Layout margin (cells each side), matching `layout()`'s default. */
const MARGIN = 2;
/** Cells per `h` / `l` press, and per horizontal wheel notch. */
const HSTEP = 8;
const WHEEL_HSTEP = 4;
/** Clicks closer together than this (ms) on the same spot count as a double or triple click. */
const MULTI_CLICK_MS = 400;

type Mode = 'normal' | 'help' | 'search' | 'outline' | 'hints';

export class Viewer {
  private lines: Line[] = [];
  private top = 0;
  private mode: Mode = 'normal';
  /** 'off' | 'on' | 'paused' (paused: user scrolled up; F resumes). */
  private follow: 'off' | 'on' | 'paused' = 'off';
  private message: { text: string; until: number } | null = null;
  private messageTimer: NodeJS.Timeout | null = null;
  private readonly screen: Screen;
  private resolveDone: (() => void) | null = null;
  private running = false;
  private closed = false;
  private readonly decoder = new KeyDecoder();
  private escTimer: NodeJS.Timeout | null = null;
  private tree: Root;
  private diagrams: DiagramService | null = null;
  private diagramText: 'source' | 'listing' = 'source';
  private readonly probe = new CapsProbe();
  /** Terminal capabilities, known shortly after `run()` (probe answered or timed out). */
  readonly caps: Promise<Caps> = this.probe.done.then(() => this.probe.result);

  // Selection (document coordinates, so it survives scrolling).
  private selection: Selection | null = null;
  private dragging = false;
  private dragged = false;
  private lastClick = { time: 0, line: -1, col: -1, count: 0 };
  private lastPointer = { row: 0, col: 0 };
  private edgeTimer: NodeJS.Timeout | null = null;
  private edgeDir = 0;

  // Search.
  private prompt = '';
  private search: { query: string; matches: Match[]; byLine: Map<number, number[]>; current: number } | null = null;

  // Outline.
  private outline: { items: Heading[]; sel: number; scroll: number } | null = null;

  // Link hints.
  private hints: Hint[] = [];
  private hintTyped = '';

  // No-wrap mode: per-block horizontal offsets, and how far each block can scroll.
  private wrap = true;
  private readonly hoff = new Map<string, number>();
  private blockOverflow = new Map<number, number>();

  constructor(private readonly path: string, tree: Root, private readonly opts: ViewerOptions) {
    this.tree = tree;
    this.screen = new Screen(process.stdout, { mouse: opts.mouse });
  }

  private get bodyHeight(): number { return Math.max(1, this.screen.rows - 1); }
  private get maxTop(): number { return Math.max(0, this.lines.length - this.bodyHeight); }

  /** Be told when the terminal answers the probe after it already timed out. */
  onLateCaps(cb: (caps: Caps) => void): void { this.probe.onLate = cb; }

  /** Turn on image rendering (after the capability probe) or choose the text form for fences. */
  setDiagrams(service: DiagramService | null, text: 'source' | 'listing'): void {
    this.diagrams = service;
    this.diagramText = text;
    this.relayout();
    this.paint();
  }

  /** Lay the document out for the current width. Keeps the reading position by source line. */
  relayout(): void {
    if (this.closed) return;
    const anchor = this.anchorLine();
    const before = { count: this.lines.length, cols: this.layoutCols };
    this.diagrams?.beginLayout();
    this.layoutCols = this.screen.cols;
    this.lines = layout(this.tree, {
      width: this.screen.cols,
      highlight: this.opts.highlight,
      diagram: this.diagrams ? (src, cols) => this.diagrams!.status(src, cols) : undefined,
      diagramText: this.diagramText,
      wrap: this.wrap,
    });
    if (anchor !== null) this.top = this.indexForSourceLine(anchor);
    this.top = Math.min(this.top, this.maxTop);
    this.computeOverflow();
    // A selection is held by line index: keep it only if the lines it points at did not move.
    if (this.lines.length !== before.count || this.layoutCols !== before.cols) this.clearSelection();
    if (this.search) this.setMatches(this.search.query, false);
    // Overlays point at line indices: refresh them rather than closing them under the reader.
    if (this.mode === 'outline' && this.outline) {
      const items = headings(this.lines);
      if (items.length) this.outline = { items, sel: Math.min(this.outline.sel, items.length - 1), scroll: this.outline.scroll };
      else this.mode = 'normal';
    }
    if (this.mode === 'hints') {
      this.hints = this.hintsOnScreen();
      if (!this.hints.length) this.mode = 'normal';
      else if (this.hintTyped.length >= this.hints[0]!.label.length) this.hintTyped = '';
    }
  }
  private layoutCols = 0;

  setTree(tree: Root): void {
    this.tree = tree;
    this.clearSelection();
    this.relayout();
    this.paint();
  }

  /** The file changed on disk: re-render, keep the position (or follow the end), and say so. */
  update(tree: Root): void {
    this.tree = tree;
    this.clearSelection();
    this.relayout();
    if (this.follow === 'on') this.top = this.maxTop;
    const now = new Date();
    const hh = String(now.getHours()).padStart(2, '0');
    const mm = String(now.getMinutes()).padStart(2, '0');
    const ss = String(now.getSeconds()).padStart(2, '0');
    this.notify(`updated ${hh}:${mm}:${ss}`, 3000);
  }

  /** The source line at the top of the screen, for remembering the position; null at the very top. */
  topSourceLine(): number | null {
    return this.top === 0 ? null : this.anchorLine();
  }

  private toggleFollow(): void {
    if (this.follow === 'on') { this.follow = 'off'; this.notify('follow off'); return; }
    this.follow = 'on';
    this.top = this.maxTop;
    this.notify('follow on');
  }

  private anchorLine(): number | null {
    for (let i = this.top; i < this.lines.length; i++) {
      const s = this.lines[i]!.source;
      if (s) return s[0];
    }
    return null;
  }

  private indexForSourceLine(line: number): number {
    for (let i = 0; i < this.lines.length; i++) {
      const s = this.lines[i]!.source;
      if (s && s[0] >= line) return i;
    }
    return this.maxTop;
  }

  /** Enter the alternate screen, paint, and resolve when the user quits. */
  run(): Promise<void> {
    this.running = true;
    this.screen.enter();
    this.relayout();
    if (this.opts.initialLine) this.top = Math.min(this.maxTop, this.indexForSourceLine(this.opts.initialLine));
    this.paint();
    process.stdin.setRawMode?.(true);
    process.stdin.resume();
    process.stdin.setEncoding('utf8');
    this.screen.write(this.probe.query());
    const onData = (raw: string) => {
      const chunk = this.probe.consume(raw);
      for (const k of this.decoder.feed(chunk)) this.handle(k);
      if (this.escTimer) { clearTimeout(this.escTimer); this.escTimer = null; }
      if (this.decoder.pending) {
        this.escTimer = setTimeout(() => { this.escTimer = null; for (const k of this.decoder.flush()) this.handle(k); }, 50);
      }
    };
    const onResize = () => { this.relayout(); this.paint(); };
    process.stdin.on('data', onData);
    process.stdout.on('resize', onResize);
    const onSignal = () => this.quit();
    process.on('SIGTERM', onSignal);
    process.on('SIGINT', onSignal);
    return new Promise<void>(resolve => {
      this.resolveDone = () => {
        this.closed = true;
        if (this.messageTimer) clearTimeout(this.messageTimer);
        if (this.escTimer) clearTimeout(this.escTimer);
        this.stopEdgeScroll();
        process.stdin.off('data', onData);
        process.stdout.off('resize', onResize);
        process.off('SIGTERM', onSignal);
        process.off('SIGINT', onSignal);
        process.stdin.setRawMode?.(false);
        process.stdin.pause();
        this.screen.leave(this.diagrams ? deleteAllSequence : '');
        resolve();
      };
    });
  }

  quit(): void {
    this.resolveDone?.();
    this.resolveDone = null;
  }

  private scrollTo(top: number): void {
    this.top = Math.max(0, Math.min(this.maxTop, top));
    if (this.follow === 'on' && this.top < this.maxTop) this.follow = 'paused';
    this.paint();
  }

  private handle(key: Key): void {
    if (key.kind === 'wheel') return this.onWheel(key);
    if (key.kind === 'mouse') return this.onMouse(key);
    if (key.ctrl && key.name === 'c') return this.quit();
    switch (this.mode) {
      case 'help': this.mode = 'normal'; return this.paint();
      case 'search': return this.searchKey(key);
      case 'outline': return this.outlineKey(key);
      case 'hints': return this.hintKey(key);
      case 'normal': break;
    }
    if (key.alt) return;
    const h = this.bodyHeight;
    switch (key.name) {
      case 'q': return this.quit();
      case 'escape':
        if (this.selection || this.search) { this.clearSelection(); this.search = null; return this.paint(); }
        return this.quit();
      case 'j': case 'down': return this.scrollTo(this.top + 1);
      case 'k': case 'up': return this.scrollTo(this.top - 1);
      case 'd': return this.scrollTo(this.top + Math.floor(h / 2));
      case 'u': return this.scrollTo(this.top - Math.floor(h / 2));
      case ' ': case 'pgdn': return this.scrollTo(this.top + h);
      case 'b': case 'pgup': return this.scrollTo(this.top - h);
      case 'g': case 'home': return this.scrollTo(0);
      case 'G': case 'end': return this.scrollTo(this.maxTop);
      case '?': this.mode = 'help'; return this.paint();
      case 'F': return this.toggleFollow();
      case 'r': void this.reload(); return;
      case '/': this.mode = 'search'; this.prompt = ''; return this.paint();
      case 'n': return this.step(1);
      case 'N': return this.step(-1);
      case 'o': return this.openOutline();
      case '[': return this.jumpHeading(-1);
      case ']': return this.jumpHeading(1);
      case 'f': return this.openHints();
      case 'w': return this.toggleWrap();
      case 'h': case 'left': return this.hscrollKey(-1);
      case 'l': case 'right': return this.hscrollKey(1);
    }
  }

  private async reload(): Promise<void> {
    if (!this.opts.reload) return;
    try {
      const tree = await this.opts.reload();
      this.tree = tree;
      this.clearSelection();
      this.relayout();
      this.notify('reloaded');
    } catch (err) {
      this.notify(`reload failed: ${(err as Error).message}`);
    }
  }

  // ---- mouse: wheel and selection ----

  private onWheel(key: Key & { kind: 'wheel' }): void {
    if (this.mode === 'help' || this.mode === 'outline') return;
    if (this.mode === 'hints') this.mode = 'normal'; // the numbered links would scroll away
    if (key.dir === 'left' || key.dir === 'right') {
      const i = this.top + key.y - 1;
      const line = this.lines[i];
      if (this.wrap || !line || line.scrollFrom === undefined) return;
      this.hscrollBlock(line, key.dir === 'right' ? WHEEL_HSTEP : -WHEEL_HSTEP);
      return;
    }
    this.scrollTo(this.top + (key.dir === 'down' ? 3 : -3));
  }

  /** Document position under a screen cell (0-based), clamped to the document; null below its end. */
  private posAt(row: number, col: number, clamp: boolean): Pos | null {
    const r = Math.max(0, Math.min(this.bodyHeight - 1, row));
    let i = this.top + r;
    if (i >= this.lines.length) {
      if (!clamp || !this.lines.length) return null;
      i = this.lines.length - 1;
    }
    return { line: i, col: this.docCol(this.lines[i]!, Math.max(0, col)) };
  }

  /** Screen column → column in the line's full text (no-wrap rows are scrolled). */
  private docCol(line: Line, col: number): number {
    if (this.wrap || line.scrollFrom === undefined || col < line.scrollFrom) return col;
    return col + this.offsetOf(line);
  }

  private onMouse(key: Key & { kind: 'mouse' }): void {
    if (this.mode !== 'normal' || key.button !== 0) return;
    const row = key.y - 1;
    const col = key.x - 1;
    this.lastPointer = { row, col };
    if (key.action === 'press') {
      if (row >= this.bodyHeight) return; // the status bar
      const pos = this.posAt(row, col, false);
      if (!pos) { this.clearSelection(); return this.paint(); }
      const now = Date.now();
      const c = this.lastClick;
      const repeat = now - c.time < MULTI_CLICK_MS && c.line === pos.line && Math.abs(c.col - pos.col) <= 1;
      const count = repeat ? (c.count % 3) + 1 : 1;
      this.lastClick = { time: now, line: pos.line, col: pos.col, count };
      const line = this.lines[pos.line]!;
      this.selection = { anchor: pos, head: pos };
      this.dragged = false;
      if (count === 2) {
        const w = wordAt(line.text, pos.col);
        if (w) { this.selection = { anchor: { line: pos.line, col: w[0] }, head: { line: pos.line, col: w[1] - 1 } }; this.dragged = true; }
      } else if (count === 3 && line.width > MARGIN) {
        this.selection = { anchor: { line: pos.line, col: MARGIN }, head: { line: pos.line, col: line.width - 1 } };
        this.dragged = true;
      }
      this.dragging = true;
      return this.paint();
    }
    if (!this.dragging || !this.selection) return;
    if (key.action === 'drag') {
      this.extendTo(row, col);
      // Past the top or bottom edge: keep scrolling while the pointer stays there.
      const dir = row <= 0 && this.top > 0 ? -1 : row >= this.bodyHeight ? 1 : 0;
      if (dir !== this.edgeDir) {
        this.stopEdgeScroll();
        if (dir !== 0) this.startEdgeScroll(dir);
      }
      return this.paint();
    }
    // release
    this.dragging = false;
    this.stopEdgeScroll();
    if (this.dragged) {
      this.copySelection();
    } else {
      this.clearSelection(); // a plain click: clear, copy nothing
      this.paint();
    }
  }

  private extendTo(row: number, col: number): void {
    if (!this.selection) return;
    const pos = this.posAt(row, col, true);
    if (!pos) return;
    this.selection = { anchor: this.selection.anchor, head: pos };
    const a = this.selection.anchor;
    if (pos.line !== a.line || pos.col !== a.col) this.dragged = true;
  }

  private startEdgeScroll(dir: number): void {
    this.edgeDir = dir;
    const tick = () => {
      if (this.closed || !this.dragging) return this.stopEdgeScroll();
      const next = Math.max(0, Math.min(this.maxTop, this.top + dir));
      if (next === this.top) return;
      this.top = next;
      if (this.follow === 'on' && this.top < this.maxTop) this.follow = 'paused';
      this.extendTo(this.lastPointer.row, this.lastPointer.col);
      this.paint();
    };
    tick();
    this.edgeTimer = setInterval(tick, 50);
  }

  private stopEdgeScroll(): void {
    if (this.edgeTimer) clearInterval(this.edgeTimer);
    this.edgeTimer = null;
    this.edgeDir = 0;
  }

  private clearSelection(): void {
    this.selection = null;
    this.dragging = false;
    this.stopEdgeScroll();
  }

  private copySelection(): void {
    if (!this.selection) return;
    const text = selectionText(this.lines, this.selection, MARGIN);
    if (text) {
      this.screen.write(osc52(text));
      copyWithTool(text);
    }
    this.notify(copiedMessage(text));
  }

  // ---- search ----

  private searchKey(key: Key & { kind: 'key' }): void {
    if (key.name === 'escape') { this.mode = 'normal'; return this.paint(); }
    if (key.name === 'enter') {
      this.mode = 'normal';
      const q = this.prompt;
      if (!q) { this.search = null; return this.paint(); }
      this.setMatches(q, true);
      if (!this.search!.matches.length) {
        this.search = null;
        return this.notify(matchStatus(q, 0, 0));
      }
      return this.reveal();
    }
    if (key.name === 'backspace') { this.prompt = [...this.prompt].slice(0, -1).join(''); return this.paint(); }
    if (key.ctrl) {
      if (key.name === 'u') { this.prompt = ''; this.paint(); }
      return;
    }
    if (key.alt || key.name.length !== 1) return;
    this.prompt += key.name;
    this.paint();
  }

  /** (Re)compute matches; `fresh` picks the first match from the top of the screen. */
  private setMatches(query: string, fresh: boolean): void {
    const matches = findMatches(this.lines, query);
    const byLine = new Map<number, number[]>();
    matches.forEach((m, i) => { const a = byLine.get(m.line); if (a) a.push(i); else byLine.set(m.line, [i]); });
    let current = firstFrom(matches, this.top);
    if (!fresh && this.search && matches.length) {
      // After a re-layout, keep the same ordinal if it still exists and is on screen; else nearest.
      const prev = matches[this.search.current];
      if (prev && prev.line >= this.top && prev.line < this.top + this.bodyHeight) current = this.search.current;
    }
    this.search = { query, matches, byLine, current };
  }

  private step(dir: 1 | -1): void {
    if (!this.search) return this.notify('no search: press / to search');
    const n = this.search.matches.length;
    if (!n) return this.notify(matchStatus(this.search.query, 0, 0));
    const old = this.search.current;
    const next = (old + dir + n) % n;
    this.search.current = next;
    this.reveal();
    if (n > 1 && dir > 0 && next < old) this.notify('search wrapped to the top');
    else if (n > 1 && dir < 0 && next > old) this.notify('search wrapped to the bottom');
  }

  /** Scroll the current match into view, vertically and (in no-wrap mode) sideways. */
  private reveal(): void {
    const m = this.search?.matches[this.search.current];
    if (!m) return this.paint();
    const h = this.bodyHeight;
    if (m.line < this.top || m.line >= this.top + h) {
      this.top = Math.max(0, Math.min(this.maxTop, m.line - Math.floor(h / 3)));
      if (this.follow === 'on' && this.top < this.maxTop) this.follow = 'paused';
    }
    const line = this.lines[m.line]!;
    if (!this.wrap && line.scrollFrom !== undefined) {
      const from = line.scrollFrom;
      const off = this.offsetOf(line);
      const avail = scrollWidth(from, this.screen.cols, MARGIN);
      if (m.start < from + off || m.end > from + off + avail) {
        const max = this.blockOverflow.get(line.block) ?? 0;
        this.hoff.set(this.blockKey(line), Math.max(0, Math.min(max, m.start - from - 4)));
      }
    }
    this.paint();
  }

  // ---- outline ----

  private openOutline(): void {
    const items = headings(this.lines);
    if (!items.length) return this.notify('no headings in this document');
    this.outline = { items, sel: Math.max(0, currentHeading(items, this.readingTop())), scroll: 0 };
    this.mode = 'outline';
    this.paint();
  }

  private outlineKey(key: Key & { kind: 'key' }): void {
    const o = this.outline;
    if (!o) { this.mode = 'normal'; return this.paint(); }
    const n = o.items.length;
    const page = Math.max(1, this.bodyHeight - 4);
    switch (key.name) {
      case 'j': case 'down': o.sel = Math.min(n - 1, o.sel + 1); break;
      case 'k': case 'up': o.sel = Math.max(0, o.sel - 1); break;
      case 'pgdn': case ' ': case 'd': o.sel = Math.min(n - 1, o.sel + page); break;
      case 'pgup': case 'b': case 'u': o.sel = Math.max(0, o.sel - page); break;
      case 'g': case 'home': o.sel = 0; break;
      case 'G': case 'end': o.sel = n - 1; break;
      case 'enter': {
        this.mode = 'normal';
        const target = o.items[o.sel]!;
        return this.scrollTo(target.line);
      }
      case 'escape': case 'o': case 'q': this.mode = 'normal'; break;
      default: return;
    }
    this.paint();
  }

  /** The first non-blank line on screen: a heading below only blank lines counts as at the top. */
  private readingTop(): number {
    let i = this.top;
    while (i < this.lines.length - 1 && this.lines[i]!.kind === 'blank' && i < this.top + this.bodyHeight - 1) i++;
    return i;
  }

  private jumpHeading(dir: 1 | -1): void {
    const hs = headings(this.lines);
    if (!hs.length) return this.notify('no headings in this document');
    const at = this.readingTop();
    const target = dir > 0 ? nextHeading(hs, at) : prevHeading(hs, at);
    if (!target || (dir > 0 && this.top >= this.maxTop)) return this.notify(dir > 0 ? 'no next heading' : 'no previous heading');
    this.scrollTo(target.line);
  }

  // ---- link hints ----

  private openHints(): void {
    const hints = this.hintsOnScreen();
    if (!hints.length) return this.notify('no links on screen');
    this.hints = hints;
    this.hintTyped = '';
    this.mode = 'hints';
    this.paint();
  }

  private hintsOnScreen(): Hint[] {
    return assignHints(this.lines, this.top, this.bodyHeight, (i, start) => this.cellVisible(this.lines[i]!, start));
  }

  private hintKey(key: Key & { kind: 'key' }): void {
    if (key.name === 'backspace' && this.hintTyped) { this.hintTyped = this.hintTyped.slice(0, -1); return this.paint(); }
    if (!/^[0-9]$/.test(key.name) || key.alt || key.ctrl) { this.mode = 'normal'; return this.paint(); }
    this.hintTyped += key.name;
    const digits = this.hints[0]!.label.length;
    if (this.hintTyped.length < digits) return this.paint();
    this.mode = 'normal';
    const hit = this.hints.find(h => h.label === this.hintTyped);
    if (!hit) return this.notify(`no link ${this.hintTyped}`);
    this.openLink(hit.url);
  }

  private openLink(url: string): void {
    const t = resolveTarget(url, this.path);
    if (t.kind === 'anchor') {
      const h = headings(this.lines).find(x => slug(x.text) === t.id.toLowerCase());
      if (!h) return this.notify(`no heading for #${t.id}`);
      return this.scrollTo(h.line);
    }
    if (t.kind === 'refused') return this.notify(`not opened (${t.reason}): ${t.target}`, 4000);
    this.notify(`opening ${t.target}`);
    openExternal(t.target).catch((err: Error) => this.notify(`could not open link: ${err.message}`));
  }

  // ---- no-wrap mode ----

  private toggleWrap(): void {
    this.wrap = !this.wrap;
    this.clearSelection();
    this.relayout();
    if (this.wrap) return this.notify('wrap on');
    const wide = [...this.blockOverflow.values()].filter(v => v > 0).length;
    this.notify(wide ? 'no-wrap: h / l scroll a wide block sideways' : 'no-wrap (every block fits the pane)');
  }

  private blockKey(line: Line): string {
    return `${line.source?.[0] ?? `b${line.block}`}:${line.kind}`;
  }

  private computeOverflow(): void {
    this.blockOverflow = new Map();
    if (this.wrap) return;
    for (const l of this.lines) {
      if (l.scrollFrom === undefined) continue;
      const o = rowOverflow(l, this.screen.cols, MARGIN);
      this.blockOverflow.set(l.block, Math.max(o, this.blockOverflow.get(l.block) ?? 0));
    }
  }

  private offsetOf(line: Line): number {
    const max = this.blockOverflow.get(line.block) ?? 0;
    return Math.min(max, this.hoff.get(this.blockKey(line)) ?? 0);
  }

  private cellVisible(line: Line, col: number): boolean {
    if (this.wrap || line.scrollFrom === undefined || col < line.scrollFrom) return col < this.screen.cols;
    const off = this.offsetOf(line);
    const avail = scrollWidth(line.scrollFrom, this.screen.cols, MARGIN);
    return col >= line.scrollFrom + off && col < line.scrollFrom + off + avail;
  }

  /** `h` / `l`: scroll the topmost block on screen that is wider than the pane. */
  private hscrollKey(dir: 1 | -1): void {
    if (this.wrap) return this.notify('sideways scrolling needs no-wrap mode: press w');
    for (let i = this.top; i < Math.min(this.lines.length, this.top + this.bodyHeight); i++) {
      const line = this.lines[i]!;
      if (line.scrollFrom !== undefined && (this.blockOverflow.get(line.block) ?? 0) > 0) {
        return this.hscrollBlock(line, dir * HSTEP);
      }
    }
    this.notify('no wide code block or table on screen');
  }

  private hscrollBlock(line: Line, delta: number): void {
    const max = this.blockOverflow.get(line.block) ?? 0;
    if (max === 0) return;
    this.hoff.set(this.blockKey(line), Math.max(0, Math.min(max, this.offsetOf(line) + delta)));
    this.paint();
  }

  // ---- drawing ----

  notify(text: string, ms = 2000): void {
    if (this.closed) return;
    this.message = { text, until: Date.now() + ms };
    if (this.messageTimer) clearTimeout(this.messageTimer);
    this.messageTimer = setTimeout(() => { this.message = null; this.paint(); }, ms);
    this.messageTimer.unref?.();
    this.paint();
  }

  paint(): void {
    if (this.closed || !this.running) return;
    const h = this.bodyHeight;
    const body: string[] = [];
    for (let r = 0; r < h; r++) {
      const i = this.top + r;
      const line = this.lines[i];
      if (!line) break;
      body.push(this.row(line, i));
    }
    if (this.mode === 'help') this.overlayHelp(body);
    if (this.mode === 'outline') this.overlayOutline(body);
    this.screen.frame(body, this.statusBar(), this.diagrams?.pendingSequences() ?? '');
  }

  private row(line: Line, i: number): string {
    const marks: Mark[] = [];
    const s = this.search;
    if (s) {
      for (const mi of s.byLine.get(i) ?? []) {
        const m = s.matches[mi]!;
        marks.push({ start: m.start, end: m.end, style: mi === s.current ? theme.searchCurrent : theme.searchMatch });
      }
    }
    if (this.selection) {
      const r = lineRange(this.selection, i);
      if (r) {
        const end = Math.min(r[1], line.width);
        if (end > r[0]) marks.push({ start: r[0], end, style: theme.selection });
      }
    }
    const hints = this.mode === 'hints' ? this.hints.filter(h => h.line === i).map(h => ({ start: h.start, label: h.label })) : [];
    const scrolls = !this.wrap && line.scrollFrom !== undefined;
    return renderRow(line, {
      marks,
      hints,
      hintStyle: theme.hint,
      ...(scrolls ? { hscroll: { offset: this.offsetOf(line), cols: this.screen.cols, margin: MARGIN, markStyle: theme.scrollMark } } : {}),
    });
  }

  private overlayHelp(body: string[]): void {
    const keyW = Math.max(...HELP.map(([k]) => k.length));
    const rows = HELP.map(([k, d]) => `  ${k.padEnd(keyW)}   ${d}  `);
    this.drawBox(body, rows.map(r => [seg(r, theme.helpBox)]));
  }

  private overlayOutline(body: string[]): void {
    const o = this.outline!;
    const cols = this.screen.cols;
    const visible = Math.max(1, Math.min(o.items.length, this.bodyHeight - 4));
    if (o.sel < o.scroll) o.scroll = o.sel;
    if (o.sel >= o.scroll + visible) o.scroll = o.sel - visible + 1;
    o.scroll = Math.max(0, Math.min(o.scroll, o.items.length - visible));
    const title = `outline: ${headingCount(o.items.length)}`;
    const more = o.items.length > visible ? `  ${o.scroll + 1}-${o.scroll + visible} of ${o.items.length}` : '';
    const footer = 'j/k move  Enter jump  Esc close';
    const labels = o.items.map(h => '  '.repeat(h.level - 1) + h.text);
    const inner = Math.min(cols - 2, Math.max(textWidth(title + more), textWidth(footer), ...labels.map(l => textWidth(l))) + 2);
    const rows: Segment[][] = [[seg(fitText(` ${title}${more}`, inner).padEnd(inner), theme.helpBox)]];
    for (let k = o.scroll; k < o.scroll + visible; k++) {
      const text = ' ' + fitText(labels[k]!, inner - 2);
      const pad = ' '.repeat(Math.max(0, inner - textWidth(text)));
      const level = o.items[k]!.level;
      rows.push([seg(text + pad, k === o.sel ? theme.outlineSelected : (theme.heading[level - 1] ?? {}))]);
    }
    rows.push([seg(fitText(` ${footer}`, inner).padEnd(inner), theme.helpBox)]);
    this.drawBox(body, rows);
  }

  /** Draw a framed box of pre-styled rows in the middle of the body. */
  private drawBox(body: string[], rows: Segment[][]): void {
    const cols = this.screen.cols;
    if (cols < 4) return;
    const innerW = Math.min(cols - 2, Math.max(...rows.map(r => r.reduce((w, s) => w + textWidth(s.text), 0))));
    const w = innerW + 2;
    const frame = theme.helpBox;
    const box = [
      renderSegments([seg('╭' + '─'.repeat(innerW) + '╮', frame)]),
      ...rows.map(r => {
        const cut = truncateCells(renderSegments(r), innerW);
        const used = r.reduce((n, s) => n + textWidth(s.text), 0);
        return renderSegments([seg('│', frame)]) + cut + ' '.repeat(Math.max(0, innerW - used)) + renderSegments([seg('│', frame)]);
      }),
      renderSegments([seg('╰' + '─'.repeat(innerW) + '╯', frame)]),
    ];
    const left = Math.max(0, Math.floor((cols - w) / 2));
    const topRow = Math.max(0, Math.floor((this.bodyHeight - box.length) / 2));
    box.forEach((line, i) => { body[topRow + i] = ' '.repeat(left) + line; });
    for (let i = 0; i < topRow + box.length; i++) body[i] ??= '';
  }

  private statusBar(): string {
    const cols = this.screen.cols;
    if (this.mode === 'search') {
      // Keep the end of a long query (where the typing happens) on screen; the plain cell is the cursor.
      const text = '/' + fitTail(this.prompt, cols - 2);
      const segs = [seg(text, theme.statusKey), seg(' ', PLAIN), seg(' '.repeat(Math.max(0, cols - textWidth(text) - 1)), theme.statusBar)];
      return truncateCells(renderSegments(segs), cols);
    }
    const pct = this.maxTop === 0 ? 100 : Math.round((this.top / this.maxTop) * 100);
    const name = ` ${basename(this.path)} `;
    let msgText = this.message && this.message.until > Date.now() ? this.message.text : '';
    if (this.mode === 'hints') msgText = hintPrompt(hintCount(this.hints), this.hintTyped);
    const msg = msgText ? ` ${msgText} ` : '';
    const follow = this.follow === 'on' ? ' FOLLOW ' : this.follow === 'paused' ? ' follow paused ' : '';
    const nowrap = this.wrap ? '' : ' NOWRAP ';
    const s = this.search;
    const found = s ? ` /${fitText(s.query, 20)} ${s.matches.length ? matchStatus(s.query, s.matches.length, s.current) : 'no matches'} ` : '';
    const right = ` ${pct}%  ?:help  q:quit `;
    const left: Segment[] = [seg(name, theme.statusKey), seg(follow, theme.statusKey), seg(nowrap, theme.statusKey), seg(found, theme.statusKey), seg(msg, theme.statusBar)];
    const used = textWidth(name) + textWidth(follow) + textWidth(nowrap) + textWidth(found) + textWidth(msg) + textWidth(right);
    const gap = Math.max(0, cols - used);
    const segs = [...left, seg(' '.repeat(gap), theme.statusBar), seg(right, theme.statusBar)];
    // Never exceed the width, or the terminal scrolls. Cut by cells, never inside a character.
    if (used > cols) return truncateCells(renderSegments([...left, seg(right, theme.statusBar)]), cols);
    return renderSegments(segs);
  }
}
