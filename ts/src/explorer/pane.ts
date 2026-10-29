// The explorer pane on the left of browse mode: a cursor over the file tree, its keys, and its rows.
import { basename, join, relative, sep } from 'node:path';
import { FileTree, nodeFs, type TreeFs, type TreeRow } from './tree.js';
import { ignoredPaths, listFiles, type FileList } from './files.js';
import { changedFiles, type ChangedFile } from './status.js';
import { grepFiles } from './grep.js';
import { iconFor } from './icons.js';
import { fitText, graphemes, renderSegments, sanitise, seg, segmentsWidth, textWidth, truncateSegments, type Segment, type Style } from '../style/text.js';
import { theme } from '../style/theme.js';

/** What a key or click in the explorer asks the viewer to do. */
export interface ExplorerAction {
  /** Show this file in the viewer (the cursor landed on it). */
  preview?: string;
  /** Move the focus to the viewer (Enter or `→` on a file). */
  focusViewer?: boolean;
  /** Go to the previous (-1) or next (1) change in the document: a click on the arrows in `d`. */
  step?: 1 | -1;
}

/** The shown file's changes, for the `d` banner: how many, and which one `{` / `}` last went to (-1: none yet). */
export interface ChangeCount {
  total: number;
  current: number;
}

/** The `d` banner, and the arrows under it: a click on one steps through the document's changes, as `{` / `}` do. */
const DIFF_LABEL = 'File Diff';
const ARROWS_GAP = 2;

/**
 * A name as one row: control characters removed (ESC included), and line breaks and tabs, which
 * `sanitise` keeps for documents, shown as `?` (a newline would push every row below it down).
 */
export function oneLine(name: string): string {
  return sanitise(name).replace(/[\t\n\r]/g, '?');
}

/** Segments drawn exactly `width` cells wide: cut with '…' or padded, in the row's `style`. */
function markedLine(segs: Segment[], style: Style, width: number): string {
  if (segmentsWidth(segs) > width) {
    const cut = truncateSegments(segs, Math.max(0, width - 1));
    const fitted = width > 0 ? [...cut, seg('…', style)] : cut;
    return renderSegments([...fitted, seg(' '.repeat(Math.max(0, width - segmentsWidth(fitted))), style)]);
  }
  return renderSegments([...segs, seg(' '.repeat(width - segmentsWidth(segs)), style)]);
}

/** The banner in `d`: " File Diff (5)" for five changes, " File Diff (2/5)" once `{` / `}` went to the second. */
function diffBanner(count: ChangeCount | null): string {
  if (!count) return ` ${DIFF_LABEL}`;
  if (count.current >= 0) return ` ${DIFF_LABEL} (${count.current + 1}/${count.total})`;
  return ` ${DIFF_LABEL} (${count.total})`;
}

/** The arrows' labels: "↑ prev" / "↓ next" when they fit in `width`, else "↑" / "↓". */
function arrowLabels(width: number): { prev: string; next: string } {
  const full = 1 + 2 * textWidth('↑ prev') + ARROWS_GAP;
  return full <= width ? { prev: '↑ prev', next: '↓ next' } : { prev: '↑', next: '↓' };
}

/** The arrows row under the `d` banner, for `width` cells: " ↑ prev  ↓ next". */
function arrowsRow(width: number): string {
  const { prev, next } = arrowLabels(width);
  return ` ${prev}${' '.repeat(ARROWS_GAP)}${next}`;
}

/** Which arrow column `col` of the arrows row is on; none in the gap or past them. */
function arrowAt(col: number, width: number): ExplorerAction {
  const { prev, next } = arrowLabels(width);
  const prevStart = 1;
  const prevEnd = prevStart + textWidth(prev);
  const nextStart = prevEnd + ARROWS_GAP;
  if (col >= prevStart && col < prevEnd) return { step: -1 };
  if (col >= nextStart && col < nextStart + textWidth(next)) return { step: 1 };
  return {};
}

/** Cells a row is indented by: 2 a level near the root, 1 a level deeper, so deep names keep room. */
export function indentOf(depth: number): number {
  return depth <= 2 ? 2 * depth : 4 + (depth - 2);
}

/** The last `cells` cells of `segs`, never splitting a character. */
function lastCells(segs: readonly Segment[], cells: number): Segment[] {
  const out: Segment[] = [];
  let left = cells;
  for (let k = segs.length - 1; k >= 0 && left > 0; k--) {
    const gs = graphemes(segs[k]!.text);
    let text = '';
    for (let g = gs.length - 1; g >= 0; g--) {
      if (gs[g]!.w > left) { left = 0; break; }
      text = gs[g]!.g + text;
      left -= gs[g]!.w;
    }
    if (text) out.unshift(seg(text, segs[k]!.style));
  }
  return out;
}

/**
 * A name's segments in at most `width` cells. Too wide, it is cut in the middle with '…', so its
 * end stays: at least `keepEnd` cells (a file's extension) and two fifths of the room, the start
 * taking the rest. Too narrow for that, it is cut at the end.
 */
export function fitName(segs: readonly Segment[], width: number, keepEnd: number, style: Style): Segment[] {
  if (segmentsWidth(segs) <= width) return [...segs];
  const room = width - 1; // the '…'
  if (room < 4) return [...truncateSegments(segs, Math.max(0, room)), seg('…', style)];
  const tail = Math.min(room - 2, Math.max(keepEnd, Math.ceil((room * 2) / 5)));
  const end = lastCells(segs, tail);
  const start = truncateSegments(segs, room - segmentsWidth(end));
  return [...start, seg('…', style), ...end];
}

/** Cells a file name's extension takes (`.ts`), dot included; 0 without one. */
function extensionCells(name: string): number {
  const dot = name.lastIndexOf('.');
  return dot > 0 ? textWidth(name.slice(dot)) : 0;
}

/** A README in the root folder is what a folder is opened at. */
const README = /^readme(\.(md|markdown|mdown|mkd|mkdn|txt|rst))?$/i;

export class Explorer {
  private fileTree: FileTree;
  /** Index of the cursor row in `tree.rows()`. */
  private cursor = 0;
  /** First tree row drawn (the row under the header). */
  private scroll = 0;

  /** Draw a Nerd Font icon before each name (the `icons` setting). */
  private readonly icons: boolean;

  constructor(root: string, options: { icons?: boolean } = {}, private readonly fs: TreeFs = nodeFs) {
    this.fileTree = new FileTree(root, fs);
    this.icons = options.icons ?? false;
  }

  get tree(): FileTree { return this.fileTree; }

  /**
   * Browse another folder (a `!` command that ended in a `cd`): a fresh tree with every folder
   * closed, the cursor at the top, no search, and nothing ignored until `loadIgnored` runs again.
   */
  setRoot(root: string): void {
    this.stopListing();
    // The changed-files mode stays on: the caller lists the new folder's changes (`showChanges`).
    this.changing?.abort();
    this.changing = null;
    this.changes = null;
    this.fileTree = new FileTree(root, this.fs);
    this.cursor = 0;
    this.scroll = 0;
    this.ignored = new Set();
    // A content search stays on too (`stopListing` stopped a run): the caller searches the new folder (`grep`).
    this.grepHits = null;
  }

  get rows(): TreeRow[] { return this.tree.rows(); }
  get current(): TreeRow | undefined { return this.rows[this.cursor]; }

  /**
   * The file a folder opens at: its README, else its first file that is not hidden (not `.env`
   * or `.DS_Store` on screen at once), else any file; null when the root holds no file.
   */
  initialFile(): string | null {
    const files = this.rows.filter(r => r.depth === 0 && r.kind === 'file');
    return (files.find(r => README.test(r.name)) ?? files.find(r => !r.name.startsWith('.')) ?? files[0])?.path ?? null;
  }

  /**
   * Put the cursor on `path`, opening the folders above it; with `height`, scrolled into view.
   * False when the tree has no such row (a file made after its folder was read): the cursor stays.
   */
  select(path: string, height?: number): boolean {
    this.tree.reveal(path);
    const i = this.rows.findIndex(r => r.path === path && r.kind !== 'error');
    if (i >= 0) this.cursor = i;
    if (height !== undefined) this.keepVisible(height);
    return i >= 0;
  }

  /** The first file row, or null when there is none. */
  firstFile(): string | null {
    return this.rows.find(r => r.kind === 'file')?.path ?? null;
  }

  /** The changed-files mode (`D`): on from the request, also while its listing runs. */
  private changesWanted = false;
  /** Changed files by absolute path, and whether the listing limit cut them short; null until listed, and with the mode off. */
  private changes: { byPath: Map<string, ChangedFile>; partial: boolean } | null = null;
  private changing: AbortController | null = null;

  get showingChanges(): boolean { return this.changesWanted; }

  /** The changed-files mode also marks each file against HEAD (`d`, not `D`): named in the line under the header. */
  marked = false;

  /** How `path` (absolute) differs from HEAD; undefined when it does not, or the mode is off. */
  changeOf(path: string): ChangedFile | undefined {
    return this.changes?.byPath.get(path);
  }

  /**
   * Show only the files that differ from HEAD, listed afresh on every call. 'superseded' when a
   * later call, `hideChanges` or `setRoot` replaced this one; 'not-git' when the folder is not in a
   * git work tree, which turns the mode off, as a failed listing does (it rethrows).
   */
  async showChanges(): Promise<'shown' | 'superseded' | 'not-git'> {
    this.changing?.abort();
    const ctl = new AbortController();
    this.changing = ctl;
    this.changesWanted = true;
    let list;
    try {
      list = await changedFiles(this.tree.root, ctl.signal);
    } catch (err) {
      if (ctl.signal.aborted) return 'superseded';
      this.hideChanges();
      throw err;
    }
    if (this.changing !== ctl) return 'superseded';
    this.changing = null;
    if (!list) {
      this.hideChanges();
      return 'not-git';
    }
    const at = this.current?.path;
    this.changes = {
      byPath: new Map(list.files.map(f => [join(this.tree.root, f.path), f])),
      partial: list.partial,
    };
    this.applyFilter(at);
    return 'shown';
  }

  /** Show every file again; the cursor stays on the same path. */
  hideChanges(): void {
    this.changing?.abort();
    this.changing = null;
    this.changesWanted = false;
    this.changes = null;
    this.applyFilter(this.current?.path);
  }

  /** The content search (`/`): the text searched for; null with none. */
  private grepText: string | null = null;
  /** The last search's matching files: relative paths, and lines matched by absolute path. Kept while the next search runs. */
  private grepHits: { paths: string[]; counts: Map<string, number>; partial: boolean } | null = null;
  private grepping: AbortController | null = null;

  /** The text the explorer is filtered by; null with no content search. */
  get grepQuery(): string | null { return this.grepText; }

  /** Lines of `path` (absolute) that contain the searched text; undefined when it has none, or there is no search. */
  countOf(path: string): number | undefined {
    return this.grepHits?.counts.get(path);
  }

  /**
   * List only the files that contain `text`, within the changed files in `d` / `D`. 'superseded'
   * when a later call, `clearGrep` or `setRoot` replaced this one; 'not-git' when the folder is
   * not in a git work tree, which ends the search, as a failed one does (it rethrows).
   */
  async grep(text: string): Promise<'shown' | 'superseded' | 'not-git'> {
    this.grepping?.abort();
    const ctl = new AbortController();
    this.grepping = ctl;
    this.grepText = text;
    let result;
    try {
      result = await grepFiles(this.tree.root, text, ctl.signal);
    } catch (err) {
      if (ctl.signal.aborted) return 'superseded';
      this.clearGrep();
      throw err;
    }
    if (this.grepping !== ctl) return 'superseded';
    this.grepping = null;
    if (!result) {
      this.clearGrep();
      return 'not-git';
    }
    const at = this.current?.path;
    this.grepHits = {
      paths: result.hits.map(h => h.path),
      counts: new Map(result.hits.map(h => [join(this.tree.root, h.path), h.count])),
      partial: result.partial,
    };
    this.applyFilter(at);
    return 'shown';
  }

  /** End the content search: the files the pane listed before it are listed again. */
  clearGrep(): void {
    this.grepping?.abort();
    this.grepping = null;
    this.grepText = null;
    this.grepHits = null;
    this.applyFilter(this.current?.path);
  }

  /** The files listed: the changed files and the search's matches, each narrowing the other; null lists the disk. */
  private filterPaths(): string[] | null {
    const changed = this.changes ? [...this.changes.byPath.values()].map(f => f.path) : null;
    if (!this.grepHits) return changed;
    if (!changed) return this.grepHits.paths;
    const listed = new Set(changed);
    return this.grepHits.paths.filter(p => listed.has(p));
  }

  /** List what the filters leave, the cursor staying on `at` (or the nearest folder above it still listed). */
  private applyFilter(at: string | undefined): void {
    const paths = this.filterPaths();
    if (!paths && !this.tree.filtered) return;
    this.tree.showOnly(paths);
    this.placeCursor(at);
  }

  /** The cursor on `at`, or, when that row is gone, the nearest folder above it still there (else the top). */
  private placeCursor(at: string | undefined): void {
    let i = -1;
    for (let p: string | null | undefined = at; p && i < 0; p = this.tree.parentOf(p)) i = this.rows.findIndex(r => r.path === p && r.kind !== 'error');
    this.cursor = Math.max(0, i);
  }

  /** Every file under the root, for the find-a-file box: listed once, again after `refresh`. */
  private fileList: Promise<FileList> | null = null;
  private listing: AbortController | null = null;

  files(): Promise<FileList> {
    if (this.fileList) return this.fileList;
    this.listing = new AbortController();
    const listing = listFiles(this.tree.root, this.listing.signal);
    this.fileList = listing;
    // A failed listing is not kept: the next `p` tries again.
    listing.catch(() => { if (this.fileList === listing) this.fileList = null; });
    return listing;
  }

  /** What git ignores under the root (relative paths), drawn dim; empty until `loadIgnored`. */
  private ignored = new Set<string>();
  private ignoring: AbortController | null = null;

  /**
   * Ask git what it ignores (once at start, again after `refresh`). False when a later call or
   * `stopListing` superseded this one: nothing changed. Outside a git work tree nothing is ignored.
   */
  async loadIgnored(): Promise<boolean> {
    this.ignoring?.abort();
    const ctl = new AbortController();
    this.ignoring = ctl;
    let found: Set<string> | null;
    try {
      found = await ignoredPaths(this.tree.root, ctl.signal);
    } catch (err) {
      if (ctl.signal.aborted) return false;
      throw err;
    }
    if (this.ignoring !== ctl) return false;
    this.ignoring = null;
    this.ignored = found ?? new Set();
    return true;
  }

  /** `path` or a folder above it (up to the root) is one git ignores. */
  isIgnored(path: string): boolean {
    if (!this.ignored.size) return false;
    // The browsed folder is itself ignored (`scribe node_modules`): so is everything in it.
    if (this.ignored.has('.')) return true;
    let rel = '';
    for (const part of relative(this.tree.root, path).split(sep)) {
      rel = rel ? `${rel}/${part}` : part;
      if (this.ignored.has(rel)) return true;
    }
    return false;
  }

  /** Stop listings in flight and forget the file list (on quit, a running walk would keep scribe alive). */
  stopListing(): void {
    this.listing?.abort();
    this.listing = null;
    this.fileList = null;
    this.ignoring?.abort();
    this.ignoring = null;
    // The search's text stays: the caller searches again (`grep`) when it reads the folders again.
    this.grepping?.abort();
    this.grepping = null;
  }

  /**
   * The folder's name, and in the changed-files mode or a content search a line saying so; in `d`
   * a third row with the previous / next change arrows.
   */
  private get headerRows(): number {
    if (this.showsArrows) return 3;
    return this.changesWanted || this.grepText !== null ? 2 : 1;
  }

  /**
   * In `d` with its changes listed (all of them, no content search): the banner reads "File Diff"
   * with the shown file's change count, and the previous / next change arrows go under it.
   */
  private get showsArrows(): boolean {
    if (!this.changesWanted || !this.marked || this.grepText !== null || !this.changes) return false;
    return this.changes.byPath.size > 0 && !this.changes.partial;
  }

  /** Rows available for the tree under the header. */
  private visible(height: number): number { return Math.max(1, height - this.headerRows); }

  /** Scroll so the cursor is on screen. */
  private keepVisible(height: number): void {
    const v = this.visible(height);
    if (this.cursor < this.scroll) this.scroll = this.cursor;
    if (this.cursor >= this.scroll + v) this.scroll = this.cursor - v + 1;
  }

  private moveTo(index: number, height: number): ExplorerAction {
    const n = this.rows.length;
    this.cursor = Math.max(0, Math.min(n - 1, index));
    this.keepVisible(height);
    const row = this.current;
    return row?.kind === 'file' ? { preview: row.path } : {};
  }

  /** A key while the explorer has the focus; null when it is not an explorer key (the viewer handles it). */
  key(name: string, height: number): ExplorerAction | null {
    const row = this.current;
    const page = this.visible(height);
    switch (name) {
      case 'j': case 'down': return this.moveTo(this.cursor + 1, height);
      case 'k': case 'up': return this.moveTo(this.cursor - 1, height);
      case 'J': return this.moveTo(this.cursor + Math.floor(page / 2), height);
      case 'K': return this.moveTo(this.cursor - Math.floor(page / 2), height);
      case 'pgdn': return this.moveTo(this.cursor + page, height);
      case 'b': case 'pgup': return this.moveTo(this.cursor - page, height);
      case 'g': case 'home': return this.moveTo(0, height);
      case 'G': case 'end': return this.moveTo(this.rows.length - 1, height);
      // `h` and `l` are the viewer's (cd .. and the cd box): the arrows move in the tree.
      case 'right':
        // The wheel may have scrolled the cursor away: whatever a key does, it does in view.
        this.keepVisible(height);
        if (row?.kind === 'dir') {
          if (!row.open) { this.tree.expand(row.path); return {}; }
          // Already open: step onto its first entry, if it has one.
          const next = this.rows[this.cursor + 1];
          return next && next.depth > row.depth ? this.moveTo(this.cursor + 1, height) : {};
        }
        return row?.kind === 'file' ? { focusViewer: true } : {};
      // Space acts as Enter here (fold a folder in one key), not as page down.
      case 'enter': case ' ':
        this.keepVisible(height);
        if (row?.kind === 'dir') { if (row.open) this.tree.collapse(row.path); else this.tree.expand(row.path); return {}; }
        return row?.kind === 'file' ? { focusViewer: true } : {};
      case 'left': {
        this.keepVisible(height);
        if (row?.kind === 'dir' && row.open) { this.tree.collapse(row.path); return {}; }
        // Elsewhere: go up to the folder row this row is under (by depth: a chain row stands for several folders).
        const parent = this.parentRow(this.cursor);
        return parent < 0 ? {} : this.moveTo(parent, height);
      }
    }
    return null;
  }

  /** The nearest row above row `i` that is less deep: the folder it is in; -1 for the root's entries. */
  private parentRow(i: number): number {
    const rows = this.rows;
    const depth = rows[i]?.depth ?? 0;
    for (let k = i - 1; k >= 0; k--) if (rows[k]!.depth < depth) return k;
    return -1;
  }

  /**
   * A click on body row `row` (0-based; the header takes row 0, and row 1 too in the changed-files
   * mode, and row 2 for the change arrows in `d`): the cursor goes there, a folder opens or
   * closes, a file is shown. `col` is the explorer's column and `width` its width, for the arrows.
   */
  click(row: number, col: number, width: number, height: number): ExplorerAction {
    if (this.showsArrows && row === 2) return arrowAt(col, width);
    const i = this.scroll + row - this.headerRows;
    if (row < this.headerRows || i >= this.rows.length) return {};
    const r = this.rows[i]!;
    this.cursor = i;
    if (r.kind === 'dir') { if (r.open) this.tree.collapse(r.path); else this.tree.expand(r.path); }
    this.keepVisible(height);
    return r.kind === 'file' ? { preview: r.path } : {};
  }

  /** The wheel scrolls the list, not the cursor. */
  wheel(delta: number, height: number): void {
    const max = Math.max(0, this.rows.length - this.visible(height));
    this.scroll = Math.max(0, Math.min(max, this.scroll + delta));
  }

  /**
   * Read the folders again. The cursor stays on the same path, or, when that is gone, moves to the
   * nearest folder above it that is still there (else the top).
   */
  refresh(height: number): void {
    const at = this.current?.path;
    this.tree.refresh();
    this.stopListing();
    this.placeCursor(at);
    this.keepVisible(height);
  }

  /**
   * `height` rows, each exactly `width` cells: the root folder's name, then the tree. The file in
   * the viewer (`shown`) is highlighted; the cursor is drawn only while the explorer has the focus.
   * In the changed-files mode or a content search a line under the header says so; a file ends in
   * its count of matching lines and its change letter (`M A D R`), and a deleted file is dimmed.
   */
  render(width: number, height: number, focused: boolean, shown: string | null, count: ChangeCount | null = null): string[] {
    const rows = this.rows;
    const v = this.visible(height);
    // Folders closed or the window grown: never leave blank rows below while rows remain above.
    this.scroll = Math.max(0, Math.min(this.scroll, rows.length - v));
    if (this.cursor >= rows.length) this.cursor = Math.max(0, rows.length - 1);
    const line = (text: string, style: Style): string => {
      const fitted = fitText(text, width);
      return renderSegments([seg(fitted + ' '.repeat(Math.max(0, width - textWidth(fitted))), style)]);
    };
    // A file name may contain anything, ESC included: nothing in it reaches the terminal raw.
    const name = basename(this.tree.root);
    const out = [line(` ${name ? `${oneLine(name)}/` : oneLine(this.tree.root)}`, theme.explorerHeader)];
    if (this.headerRows >= 2 && height >= 2) {
      const note = this.showsArrows ? diffBanner(count) : ` ${this.filterNote()}`;
      out.push(line(note, theme.explorerNote));
    }
    if (this.showsArrows && height >= 3) out.push(line(arrowsRow(width), theme.explorerNote));
    for (let k = 0; k < v && k < height - this.headerRows; k++) {
      const i = this.scroll + k;
      const r = rows[i];
      if (!r) { out.push(' '.repeat(width)); continue; }
      const arrow = r.kind === 'dir' ? (r.open ? '▾ ' : '▸ ') : '  ';
      const prefix = ` ${' '.repeat(indentOf(r.depth))}${arrow}`;
      const shownName = oneLine(r.name);
      let style: Style = r.kind === 'dir' ? theme.explorerDir
        : r.kind === 'error' ? theme.explorerError
        : r.name.startsWith('.') ? theme.explorerHidden : {};
      if (r.kind !== 'error' && this.isIgnored(r.path)) style = { ...style, ...theme.explorerIgnored };
      const change = r.kind === 'file' ? this.changes?.byPath.get(r.path) : undefined;
      if (change?.kind === 'D') style = { ...style, ...theme.explorerIgnored };
      if (r.kind === 'file' && r.path === shown) style = theme.explorerShown;
      const onCursor = focused && i === this.cursor;
      if (onCursor) style = theme.explorerCursor;
      // The count and the change letter take the last cells (each after a space); the name the rest.
      const count = r.kind === 'file' ? this.grepHits?.counts.get(r.path) : undefined;
      const tail: Segment[] = [];
      if (count !== undefined) tail.push(seg(` ${count}`, onCursor ? style : theme.explorerNote));
      if (change) tail.push(seg(` ${change.kind}`, onCursor ? style : theme.explorerStatus[change.kind]));
      const cells = Math.max(0, width - segmentsWidth(tail));
      const head = [seg(prefix, style)];
      if (this.icons) head.push(this.iconSegment(r, style, onCursor));
      const room = cells - segmentsWidth(head);
      const nameSegs = fitName([seg(shownName, style)], room, r.kind === 'file' ? extensionCells(shownName) : 0, style);
      out.push(markedLine([...head, ...nameSegs], style, cells) + (tail.length ? renderSegments(tail) : ''));
    }
    while (out.length < height) out.push(' '.repeat(width));
    return out;
  }

  /** The line under the header: the content search's, else the changed-files mode's. */
  private filterNote(): string {
    if (this.grepText === null) return this.changesNote();
    const text = `"${oneLine(this.grepText)}"`;
    const kind = this.changesWanted ? 'changed ' : '';
    if (!this.grepHits) return `Searching ${kind}files for ${text}…`;
    const count = this.filterPaths()?.length ?? 0;
    const busy = this.grepping ? '…' : '';
    if (!count) return `No ${kind}files contain ${text}${busy}`;
    const limit = this.grepHits.partial ? 'the first ' : '';
    const noun = count === 1 ? 'file' : 'files';
    return `${text} in ${limit}${count.toLocaleString('en-US')} ${kind}${noun}${busy}`;
  }

  /** The changed-files line under the header. */
  private changesNote(): string {
    if (!this.changes) return 'Listing changed files…';
    const key = this.marked ? 'd' : 'D';
    const count = this.changes.byPath.size;
    if (!count) return `No changes against HEAD (${key})`;
    if (this.changes.partial) return `Only the first ${count.toLocaleString('en-US')} changed files (${key})`;
    return this.marked ? DIFF_LABEL : 'Changed, whole file (D)';
  }

  /**
   * A row's icon and the space after it: in the icon's colour (dim with a dim row), the name
   * staying in the row's style. On the cursor it takes the cursor's style: a colour inverted
   * would paint the cell, not the glyph.
   */
  private iconSegment(row: TreeRow, style: Style, onCursor: boolean): Segment {
    const icon = iconFor(row);
    if (onCursor || icon.color === null) return seg(`${icon.glyph} `, style);
    return seg(`${icon.glyph} `, { ...style, fg: icon.color });
  }
}
