// The pager: holds the laid-out lines, handles keys and resize, draws frames.
import { basename } from 'node:path';
import type { Root } from 'mdast';
import { layout, type Line } from './layout/index.js';
import { renderSegments, seg, textWidth, type Segment } from './style/text.js';
import { theme } from './style/theme.js';
import type { HighlightFn } from './highlight.js';
import { Screen } from './term/screen.js';
import { KeyDecoder, type Key } from './term/input.js';
import { CapsProbe, type Caps } from './term/caps.js';
import type { DiagramService } from './diagram/service.js';
import { deleteAllSequence } from './diagram/kitty.js';

export interface ViewerOptions {
  mouse: boolean;
  highlight?: HighlightFn | undefined;
  /** Called on `r`: must return a freshly parsed tree. */
  reload?: () => Promise<Root>;
}

const HELP: [string, string][] = [
  ['j k ↓ ↑', 'scroll one line'],
  ['d u', 'half page down / up'],
  ['space b PgDn PgUp', 'page down / up'],
  ['g G Home End', 'top / bottom'],
  ['F', 'follow mode: jump to the end on every change'],
  ['r', 'reload the file'],
  ['?', 'toggle this help'],
  ['q Esc Ctrl-C', 'quit'],
];

export class Viewer {
  private lines: Line[] = [];
  private top = 0;
  private helpOpen = false;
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

  constructor(private readonly path: string, tree: Root, private readonly opts: ViewerOptions) {
    this.tree = tree;
    this.screen = new Screen(process.stdout, { mouse: opts.mouse });
  }

  private get bodyHeight(): number { return Math.max(1, this.screen.rows - 1); }
  private get maxTop(): number { return Math.max(0, this.lines.length - this.bodyHeight); }

  /** Lay the document out for the current width. Keeps the reading position by source line. */
  /** Be told when the terminal answers the probe after it already timed out. */
  onLateCaps(cb: (caps: Caps) => void): void { this.probe.onLate = cb; }

  /** Turn on image rendering (after the capability probe) or choose the text form for fences. */
  setDiagrams(service: DiagramService | null, text: 'source' | 'listing'): void {
    this.diagrams = service;
    this.diagramText = text;
    this.relayout();
    this.paint();
  }

  relayout(): void {
    if (this.closed) return;
    const anchor = this.anchorLine();
    this.diagrams?.beginLayout();
    this.lines = layout(this.tree, {
      width: this.screen.cols,
      highlight: this.opts.highlight,
      diagram: this.diagrams ? (src, cols) => this.diagrams!.status(src, cols) : undefined,
      diagramText: this.diagramText,
    });
    if (anchor !== null) this.top = this.indexForSourceLine(anchor);
    this.top = Math.min(this.top, this.maxTop);
  }

  setTree(tree: Root): void {
    this.tree = tree;
    this.relayout();
    this.paint();
  }

  /** The file changed on disk: re-render, keep the position (or follow the end), and say so. */
  update(tree: Root): void {
    this.tree = tree;
    this.relayout();
    if (this.follow === 'on') this.top = this.maxTop;
    const now = new Date();
    const hh = String(now.getHours()).padStart(2, '0');
    const mm = String(now.getMinutes()).padStart(2, '0');
    const ss = String(now.getSeconds()).padStart(2, '0');
    this.notify(`updated ${hh}:${mm}:${ss}`, 3000);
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
    if (key.kind === 'wheel') {
      if (this.helpOpen) return;
      this.scrollTo(this.top + (key.dir === 'down' ? 3 : -3));
      return;
    }
    if (key.ctrl && key.name === 'c') return this.quit();
    if (key.alt) return;
    if (this.helpOpen) { this.helpOpen = false; this.paint(); return; }
    const h = this.bodyHeight;
    switch (key.name) {
      case 'q': case 'escape': return this.quit();
      case 'j': case 'down': return this.scrollTo(this.top + 1);
      case 'k': case 'up': return this.scrollTo(this.top - 1);
      case 'd': return this.scrollTo(this.top + Math.floor(h / 2));
      case 'u': return this.scrollTo(this.top - Math.floor(h / 2));
      case ' ': case 'pgdn': case 'f': return this.scrollTo(this.top + h);
      case 'b': case 'pgup': return this.scrollTo(this.top - h);
      case 'g': case 'home': return this.scrollTo(0);
      case 'G': case 'end': return this.scrollTo(this.maxTop);
      case '?': this.helpOpen = true; return this.paint();
      case 'F': return this.toggleFollow();
      case 'r': void this.reload(); return;
    }
  }

  private async reload(): Promise<void> {
    if (!this.opts.reload) return;
    try {
      const tree = await this.opts.reload();
      this.tree = tree;
      this.relayout();
      this.notify('reloaded');
    } catch (err) {
      this.notify(`reload failed: ${(err as Error).message}`);
    }
  }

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
    const body = this.lines.slice(this.top, this.top + h).map(l => l.text);
    if (this.helpOpen) this.overlayHelp(body);
    this.screen.frame(body, this.statusBar(), this.diagrams?.pendingSequences() ?? '');
  }

  private overlayHelp(body: string[]): void {
    const cols = this.screen.cols;
    const keyW = Math.max(...HELP.map(([k]) => k.length));
    const rows = HELP.map(([k, d]) => `  ${k.padEnd(keyW)}   ${d}  `);
    const w = Math.min(cols, Math.max(...rows.map(r => r.length)) + 2);
    const box = [
      '╭' + '─'.repeat(w - 2) + '╮',
      ...rows.map(r => '│' + r.padEnd(w - 2).slice(0, w - 2) + '│'),
      '╰' + '─'.repeat(w - 2) + '╯',
    ];
    const left = Math.max(0, Math.floor((cols - w) / 2));
    const topRow = Math.max(0, Math.floor((this.bodyHeight - box.length) / 2));
    box.forEach((line, i) => {
      body[topRow + i] = ' '.repeat(left) + renderSegments([seg(line, theme.helpBox)]);
    });
    for (let i = 0; i < topRow + box.length; i++) body[i] ??= '';
  }

  private statusBar(): string {
    const cols = this.screen.cols;
    const pct = this.maxTop === 0 ? 100 : Math.round((this.top / this.maxTop) * 100);
    const name = ` ${basename(this.path)} `;
    const msg = this.message && this.message.until > Date.now() ? ` ${this.message.text} ` : '';
    const follow = this.follow === 'on' ? ' FOLLOW ' : this.follow === 'paused' ? ' follow paused ' : '';
    const right = ` ${pct}%  ?:help  q:quit `;
    const left: Segment[] = [seg(name, theme.statusKey), seg(follow, theme.statusKey), seg(msg, theme.statusBar)];
    const used = textWidth(name) + textWidth(follow) + textWidth(msg) + textWidth(right);
    const gap = Math.max(0, cols - used);
    const segs = [...left, seg(' '.repeat(gap), theme.statusBar), seg(right, theme.statusBar)];
    // Never exceed the width, or the terminal scrolls.
    let out = renderSegments(segs);
    if (used > cols) out = renderSegments([seg((name + follow + msg + right).slice(0, cols), theme.statusBar)]);
    return out;
  }
}
