// The pager: holds the laid-out lines, handles keys, mouse and resize, draws frames.
import { basename, dirname, join, relative, resolve as resolvePath, sep } from 'node:path';
import { readRegular } from './readfile.js';
import { realpath, stat } from 'node:fs/promises';
import type { Root } from 'mdast';
import { parseCode } from './document.js';
import { layout, type Line } from './layout/index.js';
import { fitTail, fitText, onBackground, PLAIN, renderSegments, RESET, sanitise, seg, textWidth, type Segment, type Style } from './style/text.js';
import { truncateCells } from './style/cells.js';
import { currentChangeStyle, sidebarBackground, theme } from './style/theme.js';
import type { HighlightFn } from './highlight.js';
import { Screen } from './term/screen.js';
import { KeyDecoder, type Key } from './term/input.js';
import { CapsProbe, type Caps } from './term/caps.js';
import type { DiagramService } from './diagram/service.js';
import { deleteAllSequence } from './diagram/kitty.js';
import { copiedMessage, lineRange, selectionText, wordAt, type Pos, type Selection } from './nav/select.js';
import { findMatches, firstFrom, matchStatus, type Match } from './nav/search.js';
import { anchorIds, currentHeading, headingCount, headings, nextHeading, prevHeading, type Heading } from './nav/outline.js';
import { assignHints, describeTarget, hintCount, hintPrompt, openExternal, resolveTarget, type Hint } from './nav/links.js';
import { renderRow, rowOverflow, scrollWidth, type Mark } from './nav/row.js';
import { feedDigit, labelWidth, missingMessage, numberingStatus, placeLabels, typingPrompt } from './nav/numbers.js';
import { copyWithTool, osc52 } from './nav/clipboard.js';
import { editorCommand, editOutcome } from './nav/editor.js';
import { runInTerminal, type ChildExit } from './term/child.js';
import { readProblem } from './watch.js';
import { shellCommand, shellFolder, shellOutcome } from './nav/shell.js';
import { commandStatus, outputLines, runCommand, type RunningCommand } from './nav/command.js';
import { commandCandidates, completeLine, fileCandidates, lastWord, type Candidate } from './nav/complete.js';
import { anchorAt, exactLines, topFor } from './nav/anchor.js';
import type { SavedPosition } from './nav/state.js';
import { diffLines, mapOldLine, splitLines, type Hunk } from './nav/diff.js';
import { withRemoved, type RemovedView } from './nav/removed.js';
import { headSource } from './explorer/status.js';
import { oneLine, type ChangeCount, type Explorer, type ExplorerAction } from './explorer/pane.js';
import { Finder, folderList, type FinderKind } from './explorer/finder.js';
import { META_ROWS, metaLine, metaRows, readMeta, type Meta } from './explorer/meta.js';
import { changeMarks, changeStatus, markGlyph, markIsAddition, noMarksMessage, stepMessage, stepTarget, summarize, whereOf, type ChangeMarks, type MarkKind, type NoMarks } from './nav/changes.js';

export interface ViewerOptions {
  mouse: boolean;
  /**
   * Opens the stream keys and terminal replies come from (default: stdin). A stream other than
   * stdin (/dev/tty) is closed while a child has the terminal and opened again after.
   */
  input?: () => NodeJS.ReadStream;
  highlight?: HighlightFn | undefined;
  /**
   * Called on `r`: must return the file's contents and their freshly parsed tree, or null when the
   * caller showed the file itself (browse mode, through `open`).
   */
  reload?: () => Promise<{ tree: Root; source: string } | null>;
  /** The source the first tree was parsed from: changes are diffed against it (default ''). */
  source?: string;
  /** Position to open at (remembered position). */
  initial?: SavedPosition | null | undefined;
  /**
   * Called on `e` after the editor exits, with the file's new contents: must return the parsed
   * tree (and is where the caller re-primes the watcher and runs the highlight pass), or null when
   * the caller shows the file itself (browse mode, a notice: through `open`). Throwing keeps the
   * last render.
   */
  edited?: (source: string) => Root | null;
  /** Browse mode: the explorer drawn on the left; the status bar names files relative to its folder. */
  explorer?: Explorer | undefined;
  /** Browse mode: the explorer's cursor landed on this file; the caller loads it and calls `open`. */
  select?: (path: string) => void;
  /** Start with long lines wrapped (default true); `w` toggles it. */
  wrap?: boolean;
  /** The widest the document is laid out, in columns (default: the pane's width). */
  maxWidth?: number | null;
  /** Remapped keys (config `[keys]`): the key pressed → the built-in key it acts as, in normal mode and the explorer. */
  keys?: ReadonlyMap<string, string>;
  /** The explorer's width in columns at start (`<` / `>` change it); default a quarter of the window. */
  explorerWidth?: number | null;
  /**
   * Load highlight grammars a view needs beyond the document's own fence languages (`d` shows
   * markdown as its source); the caller calls `refresh()` once anything new is loaded.
   */
  languages?: (ids: string[]) => void;
}

/** A file shown whole as code: one code block, without the frame a fence gets. */
function isBareCode(tree: Root): boolean {
  const only = tree.children.length === 1 ? tree.children[0] : undefined;
  return only?.type === 'code' && (only.data as { bare?: boolean } | undefined)?.bare === true;
}

/** What a status note is about: a file's note goes when another file opens, a folder's stays. */
type NoteAbout = 'file' | 'folder';

/** Shown when Esc has nothing to dismiss: Esc never quits, so say which keys do. */
export const ESC_HINT = 'press q to quit';

/** One heading of the help and its keys, as [keys, what they do]. */
interface HelpGroup {
  title: string;
  keys: [string, string][];
}

/** Browse mode's keys, shown at the top of the help. */
const EXPLORER_HELP: HelpGroup = {
  title: 'Explorer',
  keys: [
    ['Tab  t  o p', 'focus; hide; find a file by name'],
    ['/ (explorer)  s', 'list only the files containing a text'],
    ['j k ← → Enter  h l', 'move; close / open a folder; cd .. / cd'],
    ['d D', 'changed files: d diffs within file, D whole file'],
    ['< >', 'narrow, widen the explorer'],
  ],
};

// A description is at most 49 characters, so the box fits 80 columns. Each heading takes a row:
// on a short terminal the bottom of the box is cut.
const HELP: HelpGroup[] = [
  {
    title: 'Move',
    keys: [
      ['j k ↓ ↑', 'scroll one line'],
      ['J K', 'half page, down / up'],
      ['space b PgDn PgUp', 'page, down / up'],
      ['g G Home End', 'top / bottom'],
      ['o [ ]', 'outline (in the file); previous / next heading'],
      ['w', 'no-wrap: code and tables keep their width'],
      ['h l ← →', 'no-wrap: scroll the topmost wide block sideways'],
    ],
  },
  {
    title: 'Search',
    keys: [
      ['/ n N', 'search; next / previous match'],
      ['1-999', 'during a search: type a match\'s number to jump'],
    ],
  },
  {
    title: 'Links and copying',
    keys: [
      ['f', 'number the links on screen, type one to open it'],
      ['c', 'copy the whole file (its text as on disk)'],
      ['drag, 2 / 3 clicks', 'select text / a word / a line; copied'],
    ],
  },
  {
    title: 'Changes',
    keys: [
      ['F', 'follow mode: jump to the end on every change'],
      ['z', 'jump mode: scroll to the change on every change'],
      ['{ }', 'previous / next change (the current one on grey)'],
      ['r', 'reload the file'],
    ],
  },
  {
    title: 'File',
    keys: [
      ['e', 'edit the file in $VISUAL / $EDITOR at this line'],
      ['m', 'permissions, owner, size, date (explorer: strip)'],
      ['!', 'run a command ($f: the path); Enter alone: shell'],
    ],
  },
  {
    title: 'General',
    keys: [
      ['?', 'toggle this help'],
      ['Esc', 'clear a number, selection, search, d / D, marks; close'],
      ['q Ctrl-C', 'quit'],
    ],
  },
];

/** Layout margin (cells each side), matching `layout()`'s default. */
const MARGIN = 2;
/** How long a change is highlighted. */
const FLASH_MS = 1500;
/** Cells per `h` / `l` press, and per horizontal wheel notch. */
const HSTEP = 8;
const WHEEL_HSTEP = 4;
/**
 * The explorer takes a quarter of the window, within `auto`'s widths, until `<` / `>` (or the
 * config) set its width, within `min` and what leaves the document `DOCUMENT_MIN_COLS`. It hides
 * below `EXPLORER_MIN_COLS`.
 */
const EXPLORER_WIDTH = { auto: { min: 18, max: 36 }, min: 12, step: 4 };
const EXPLORER_MIN_COLS = 50;
const DOCUMENT_MIN_COLS = 30;
/** The explorer's info strip (`m`) is shown only while it leaves the tree at least this many rows. */
const MIN_TREE_ROWS = 8;
/** A content search runs once typing pauses this long (ms), and from this many characters. */
const GREP_DEBOUNCE_MS = 150;
const GREP_MIN_CHARS = 2;
/** Clicks closer together than this (ms) on the same spot count as a double or triple click. */
const MULTI_CLICK_MS = 400;

type Mode = 'normal' | 'help' | 'search' | 'outline' | 'hints' | 'finder' | 'command' | 'output';

/**
 * Whether a `!` command's shell ended somewhere other than where it started. The same folder
 * reached by another path (a symlink) is no move. A folder gone since (`cd x && rm -r ../x`) is
 * still a move: the explorer then says it cannot read it.
 */
async function changedFolder(started: string, ended: string): Promise<boolean> {
  if (started === ended) return false;
  try {
    return (await realpath(started)) !== (await realpath(ended));
  } catch (err) {
    if ((err as NodeJS.ErrnoException).code === 'ENOENT') return true;
    throw err;
  }
}

/** HH:MM:SS, local time. */
function clock(now = new Date()): string {
  return [now.getHours(), now.getMinutes(), now.getSeconds()].map(n => String(n).padStart(2, '0')).join(':');
}

/** A change marker's colour: green or red, bold on the change `{` / `}` last went to. */
function gutterStyle(mark: MarkKind, onCurrent: boolean): Style {
  const style = markIsAddition(mark) ? theme.changeMark : theme.deleteMark;
  return onCurrent ? { ...style, bold: true } : style;
}

export class Viewer {
  private lines: Line[] = [];
  private top = 0;
  private mode: Mode = 'normal';
  /** 'off' | 'on' | 'paused' (paused: user scrolled up; F resumes). */
  private follow: 'off' | 'on' | 'paused' = 'off';
  /** A status message; a function is fitted to the cells left free when the status bar is drawn. */
  /** The status bar's note. One `about` the folder ("browsing sub/") outlives a file being opened. */
  private message: { text: string | ((width: number) => string); until: number; about: NoteAbout } | null = null;
  private messageTimer: NodeJS.Timeout | null = null;
  private readonly screen: Screen;
  private readonly openInput: () => NodeJS.ReadStream;
  private input: NodeJS.ReadStream;
  /** A SIGTERM or SIGHUP arrived while the editor had the terminal: quit once it is back. */
  private quitWhenBack = false;
  private resolveDone: (() => void) | null = null;
  private running = false;
  private closed = false;
  /** The terminal is handed to the editor (`e`): nothing may be written or handled until it returns. */
  private suspended = false;
  /** The command typed at the `!` prompt. */
  private commandText = '';
  /** What the last Tab at the `!` prompt matched, shown beside it until the next key. */
  private commandMatches: string[] = [];
  /** `m` with the explorer shown: the info strip at its foot, about the row under the cursor. */
  private metaShown = false;
  /** Details looked up for the strip, by path; null while a lookup runs. */
  private readonly metaCache = new Map<string, { meta: Meta } | { error: string } | null>();
  /** The folder browsed before the last `cd` re-rooted the explorer: where `cd -` goes. */
  private previousRoot: string | null = null;
  /** The programs on $PATH, read at the first Tab that completes a command. */
  private commands: Promise<Candidate[]> | null = null;
  /** The `!` command running: keys other than Esc and Ctrl-C (which stop it) are ignored. */
  private commandRun: RunningCommand | null = null;
  /** Output of the last `!` command, shown in a panel until a key closes it. */
  private output: { title: string; lines: string[] } | null = null;
  /** Exact source line of the most recent mouse press, for `e`. */
  private clickSource: number | null = null;
  /** In `d`: each removed row → the current line it sat above (`removed.ts`); null otherwise. */
  private removedAt: Map<number, number> | null = null;
  private readonly decoder = new KeyDecoder();
  private escTimer: NodeJS.Timeout | null = null;
  private tree: Root;
  /** The file shown; null in browse mode before any file is picked. */
  private path: string | null;
  /** Browse mode: the explorer, whether it is shown (`t`), and whether it has the keys (Tab). */
  private readonly explorer: Explorer | null;
  /** The document came from stdin: no file behind it (one file shown, no path). */
  private readonly fromStdin: boolean;
  private explorerShown = true;
  private focus: 'explorer' | 'viewer' = 'viewer';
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
  /** What the open search prompt searches: the document, or (browse mode) the files' contents. */
  private searchTarget: 'document' | 'grep' = 'document';
  /** A content search waiting for typing to pause. */
  private grepTimer: NodeJS.Timeout | null = null;
  /** Digits of a search-result number typed so far (normal mode, search active). */
  private numberTyped = '';

  // Browse mode: the find-a-file box (`p`).
  private finder: Finder | null = null;
  // Outline.
  private outline: { items: Heading[]; sel: number; scroll: number } | null = null;

  // Link hints.
  private hints: Hint[] = [];
  private hintTyped = '';
  /** The view (`viewKey()`) the hints were numbered for: any change re-numbers or closes them. */
  private hintsFor = '';
  /** Bumped on every layout, so anything computed for an older layout can tell it is stale. */
  private layoutGen = 0;

  // Change markers. `source` is what is on screen; every content change is diffed against it.
  private source: string;
  /** Jump-to-change mode (`z`); mutually exclusive with follow mode. */
  private jump = false;
  /** Every change briefly highlights the changed rows; this clears the highlight. */
  private flashTimer: NodeJS.Timeout | null = null;
  /**
   * Hunks the markers show, in source lines: the last content change's, or in `d` everything that
   * differs from HEAD. Markers are recomputed from them on every layout.
   */
  private changes: Hunk[] | null = null;
  private marks: ChangeMarks | null = null;
  /** Hunks of the last content change, which the flash highlights (in `d` not the same as `changes`). */
  private flashHunks: Hunk[] | null = null;
  private flashMarks: ChangeMarks | null = null;
  /** `d`: markers measure the file shown against git's HEAD rather than against the last render. */
  private headMarks = false;
  /** The file shown as HEAD has it ('' when HEAD has none); null while not read, and outside `d`. */
  private base: string | null = null;
  /** Bumped by every read of `base`, so only the newest lands. */
  private baseGen = 0;
  /** The file's own text is shown: false for a notice (a binary, a large file) or a deleted file shown from HEAD. */
  private shownText = true;
  /** Index into `marks.targets` of the change `{` / `}` last went to (-1: none yet). */
  private changeCurrent = -1;
  /** Why there are no markers, for `{` / `}`. */
  private noMarks: NoMarks = 'unchanged';

  // No-wrap mode: per-block horizontal offsets, and how far each block can scroll.
  private wrap = true;
  private readonly hoff = new Map<string, number>();
  private blockOverflow = new Map<number, number>();

  constructor(path: string | null, tree: Root, private readonly opts: ViewerOptions) {
    this.path = path;
    this.tree = tree;
    this.explorer = opts.explorer ?? null;
    this.explorerWidth = opts.explorerWidth ?? null;
    this.wrap = opts.wrap ?? true;
    this.fromStdin = path === null && this.explorer === null;
    if (this.explorer) this.focus = 'explorer';
    this.source = opts.source ?? '';
    this.openInput = opts.input ?? (() => process.stdin);
    this.input = this.openInput();
    this.screen = new Screen(process.stdout, { mouse: opts.mouse });
  }

  /** Re-lay out and repaint. A layout failure keeps the last render and says so, rather than killing the reader. */
  refresh(): void {
    if (this.guarded(() => this.relayout())) this.paint();
  }

  private guarded(step: () => void): boolean {
    try { step(); return true; } catch (err) {
      this.notify(`layout failed, keeping last render: ${(err as Error).message}`, 4000);
      return false;
    }
  }

  private get bodyHeight(): number { return Math.max(1, this.screen.rows - 1); }

  /** Cells the explorer takes (0: none, hidden, or the window is too narrow), not counting its border. */
  private get explorerCols(): number {
    const cols = this.screen.cols;
    if (!this.explorer || !this.explorerShown || cols < EXPLORER_MIN_COLS) return 0;
    if (this.explorerWidth === null) return Math.max(EXPLORER_WIDTH.auto.min, Math.min(EXPLORER_WIDTH.auto.max, Math.floor(cols / 4)));
    return this.clampExplorer(this.explorerWidth, cols);
  }

  /** `width` within the explorer's least width and what leaves the document its least (the border takes a cell). */
  private clampExplorer(width: number, cols: number): number {
    return Math.max(EXPLORER_WIDTH.min, Math.min(cols - 1 - DOCUMENT_MIN_COLS, width));
  }

  /** The width set by `<` / `>` or the config, in columns; null: a quarter of the window. */
  private explorerWidth: number | null;

  /** `<` / `>`: narrow or widen the explorer by a step, from the width it has now. */
  private resizeExplorer(dir: 1 | -1): void {
    const now = this.explorerCols;
    if (!now) return this.notify(this.explorerShown ? 'the window is too narrow for the explorer' : 'press t to show the explorer');
    const next = this.clampExplorer(now + dir * EXPLORER_WIDTH.step, this.screen.cols);
    if (next === now) return this.notify(`explorer ${now} columns, ${dir > 0 ? 'as wide as it goes' : 'as narrow as it goes'}`);
    this.explorerWidth = next;
    this.clearSelection();
    this.refresh(); // the document's pane changed width
    this.notify(`explorer ${next} columns`);
  }
  /** Rows the info strip takes at the foot of the explorer (its rule and its rows): 0 when off or the window is too short. */
  private get stripRows(): number {
    if (!this.metaShown || !this.explorerCols) return 0;
    const rows = META_ROWS + 1;
    return this.bodyHeight - rows >= MIN_TREE_ROWS ? rows : 0;
  }
  /** Rows the explorer's tree takes: the body, less the info strip. */
  private get explorerHeight(): number { return this.bodyHeight - this.stripRows; }
  /** The document's pane: its first screen column (0-based) and its width. */
  private get paneLeft(): number { const w = this.explorerCols; return w ? w + 1 : 0; }
  private get paneCols(): number { return this.screen.cols - this.paneLeft; }
  /** The width the document is laid out at: the pane, capped by `maxWidth`. */
  private get layoutWidth(): number { return Math.min(this.paneCols, this.opts.maxWidth ?? Infinity); }
  /** The explorer has the keys: browse mode, shown, and focused. */
  private get explorerFocused(): boolean { return this.focus === 'explorer' && this.explorerCols > 0; }
  private get maxTop(): number { return Math.max(0, this.lines.length - this.bodyHeight); }

  /** Be told when the terminal answers the probe after it already timed out (the explorer's background may have come with it). */
  onLateCaps(cb: (caps: Caps) => void): void {
    this.probe.onLate = caps => {
      this.paint();
      cb(caps);
    };
  }

  /** Turn on image rendering (after the capability probe) or choose the text form for fences. */
  setDiagrams(service: DiagramService | null, text: 'source' | 'listing'): void {
    this.diagrams = service;
    this.diagramText = text;
    this.refresh();
  }

  /**
   * Lay the document out for the current width. Keeps the same content at the top (`nav/anchor.ts`:
   * the exact code line, or the row inside any other block), then, in follow mode, pins to the end.
   * Everything that depends on the line indices or on `top` is refreshed after that, in this order.
   * `mapLine` translates an old source line to the new file after a content change, so an edit
   * above the screen does not shift what is at the top.
   */
  relayout(mapLine?: (line: number) => number): void {
    if (this.closed || this.suspended) return;
    const found = anchorAt(this.lines, this.top);
    const anchor = found && mapLine ? { ...found, line: mapLine(found.line) } : found;
    const before = { count: this.lines.length, cols: this.layoutCols };
    this.diagrams?.beginLayout();
    this.layoutCols = this.layoutWidth;
    const tree = this.layoutTree();
    this.lines = layout(tree, {
      width: this.layoutWidth,
      highlight: this.opts.highlight,
      diagram: this.diagrams ? (src, cols) => this.diagrams!.status(src, cols) : undefined,
      diagramText: this.diagramText,
      wrap: this.wrap,
    });
    this.diagrams?.endLayout();
    // Before the anchor is looked up: the removed rows are part of what is on screen.
    const headView = this.removedView(tree);
    if (headView) this.lines = headView.lines;
    this.removedAt = headView ? headView.editAt : null;
    this.layoutGen++;
    if (anchor) this.top = topFor(this.lines, anchor);
    this.top = Math.max(0, Math.min(this.top, this.maxTop));
    // Follow mode stays at the end through every re-layout: file change, diagram, highlight, resize, r, w.
    if (this.follow === 'on') this.top = this.maxTop;
    // Markers are kept in source lines and mapped onto the new rows.
    if (headView) this.marks = headView.marks;
    else this.marks = this.changes ? changeMarks(this.lines, this.changes) : null;
    this.flashMarks = this.flashHunks ? changeMarks(this.lines, this.flashHunks) : null;
    this.computeOverflow();
    // A selection is held by line index: keep it only if the lines it points at did not move.
    if (this.lines.length !== before.count || this.layoutCols !== before.cols) this.clearSelection();
    if (this.search) this.setMatches(this.search.query, false);
    // Overlays point at line indices: refresh them rather than closing them under the reader.
    if (this.mode === 'outline' && this.outline) {
      const items = headings(this.lines);
      if (items.length) {
        // Keep the same heading selected (by text and level, the nearest such), not the same index:
        // a heading added above would otherwise move the selection to its neighbour.
        const old = this.outline.items[this.outline.sel];
        let sel = Math.min(this.outline.sel, items.length - 1);
        let best = Infinity;
        items.forEach((h, k) => {
          if (old && h.text === old.text && h.level === old.level && Math.abs(k - this.outline!.sel) < best) { best = Math.abs(k - this.outline!.sel); sel = k; }
        });
        this.outline = { items, sel, scroll: this.outline.scroll };
      } else this.mode = 'normal';
    }
    this.syncHints();
  }
  private layoutCols = 0;

  /**
   * What is laid out: in `d`, a markdown file as its source, one row per line, so every changed
   * line can be marked and every removed one shown; otherwise the document. A notice (a binary or
   * large file) is shown as it is.
   */
  private layoutTree(): Root {
    if (!this.headMarks || !this.shownText || isBareCode(this.tree)) return this.tree;
    if (this.sourceTree?.source !== this.source) this.sourceTree = { source: this.source, tree: parseCode(this.source, 'markdown') };
    return this.sourceTree.tree;
  }
  private sourceTree: { source: string; tree: Root } | null = null;

  /**
   * `d` on a file shown whole as code (`tree`, just laid out): the rows with each line HEAD has and
   * the file lost put back in red above where it was. Null otherwise.
   */
  private removedView(tree: Root): RemovedView | null {
    if (!this.headMarks || this.base === null || !this.changes || !isBareCode(tree)) return null;
    return withRemoved(this.lines, this.changes, splitLines(this.base), { width: this.layoutWidth, wrap: this.wrap, margin: MARGIN });
  }

  /**
   * The file changed on disk: re-render, keep the position (or follow the end, or in jump mode go
   * to the change), mark what changed, and say so.
   */
  update(tree: Root, source: string): void {
    // While the editor runs, its own saves land here: `e` re-reads the file when it returns.
    if (this.suspended || this.closed) return;
    // Its size and time changed: the strip looks it up again.
    if (this.path !== null) this.metaCache.delete(resolvePath(this.path));
    this.guarded(() => this.applyContent(tree, source, `updated ${clock()}`, 'updated'));
  }

  /** New content from disk: show it, in jump mode go to the change (unless mid-interaction), and say so. */
  private applyContent(tree: Root, source: string, lead: string, short: string): void {
    const busy = this.interacting(); // before takeContent, which ends a drag
    const hunks = this.takeContent(tree, source);
    if (hunks.length && !busy) this.jumpToChange();
    if (hunks.length) this.flashChanges();
    this.notifyChange(lead, short, hunks, 3000);
  }

  /**
   * Show new content: diff it against what is on screen, re-lay out with the reading anchor
   * carried across the edit (pinned to the end in follow mode), and replace the markers. Identical
   * content (no line differs) leaves the markers alone. Returns the hunks ([] for no change).
   */
  private takeContent(tree: Root, source: string): Hunk[] {
    const { hunks } = diffLines(this.source, source);
    this.tree = tree;
    this.source = source;
    this.clearSelection();
    if (!hunks.length) { this.relayout(); return hunks; }
    this.clickSource = null; // a line number from the old content may now point at other text
    this.changes = hunks;
    // In `d` the markers show everything the file differs from HEAD by (none when nothing does).
    const againstHead = this.base === null ? null : diffLines(this.base, source).hunks;
    if (againstHead) this.changes = againstHead.length ? againstHead : null;
    this.flashHunks = hunks;
    this.changeCurrent = -1;
    this.relayout(line => mapOldLine(hunks, line)); // before hints and search are refreshed
    if (againstHead && !againstHead.length) this.noMarks = 'same-as-head';
    else if (!this.marks?.targets.length) this.noMarks = 'nothing-shown';
    return hunks;
  }

  /**
   * Browse mode: show another file. This is not a change to the file on screen, so there are no
   * change markers and no "updated"; everything tied to the old file's rows (selection, sideways
   * offsets, outline, link hints, a typed number) goes. A search stays and is run again, so a term
   * can be followed from file to file. Refused (false) while the editor has the terminal.
   */
  open(path: string | null, tree: Root, source: string, initial: SavedPosition | null = null, text = true): boolean {
    if (this.closed || this.suspended) return false;
    this.path = path;
    this.shownText = text;
    this.tree = tree;
    this.source = source;
    this.clearSelection();
    this.clearChanges();
    this.noMarks = 'unchanged';
    this.base = null;
    this.baseGen++;
    this.hoff.clear();
    this.clickSource = null;
    this.lastClick = { time: 0, line: -1, col: -1, count: 0 };
    this.numberTyped = '';
    // A message about the old file ("updated ...") must not stand under the new one's name.
    if (this.message?.about !== 'folder') this.message = null;
    if (this.mode === 'outline' || this.mode === 'hints') this.mode = 'normal';
    // Nothing of the old file may anchor the new one's position.
    this.lines = [];
    this.top = 0;
    if (this.guarded(() => this.relayout()) && initial) {
      this.top = Math.min(this.maxTop, topFor(this.lines, initial));
      if (this.follow === 'on') this.top = this.maxTop;
    }
    // The kept search counts from where the new file opened, not from its top.
    if (this.search) this.setMatches(this.search.query, true);
    // In a content search a file opens at its first match instead.
    if (this.search && this.search.query === this.explorer?.grepQuery) this.revealFirstMatch();
    this.paint();
    if (this.headMarks) void this.loadBase();
    return true;
  }

  /** The file shown (browse mode: null before one is picked). */
  get file(): string | null { return this.path; }

  /** A prompt, an overlay, link hints, a partly typed number or a mouse drag is in progress. */
  private interacting(): boolean {
    return this.mode !== 'normal' || !!this.numberTyped || this.dragging;
  }

  /**
   * Jump mode: bring the first change into view, a third of the way down as a search jump does,
   * unless part of it is already on screen. The caller skips it during an interaction
   * (`interacting()`, checked before the new content ends a drag): the markers still update.
   */
  private jumpToChange(): void {
    if (!this.jump || this.interacting()) return;
    // In `d` the markers are every change against HEAD: go to what this save changed instead.
    if (this.headMarks) {
      const t = this.flashMarks?.targets[0];
      if (t) this.revealRows(t);
      return;
    }
    if (!this.marks?.targets.length) return;
    this.changeCurrent = 0;
    this.revealTarget(0);
  }

  /** Highlight the changed rows for FLASH_MS, then leave only the margin markers. */
  private flashChanges(): void {
    if (this.flashTimer) clearTimeout(this.flashTimer);
    this.flashTimer = setTimeout(() => {
      this.flashTimer = null;
      this.flashHunks = null;
      this.flashMarks = null;
      this.paint();
    }, FLASH_MS);
  }

  private stopFlash(): void {
    this.flashHunks = null;
    this.flashMarks = null;
    if (!this.flashTimer) return;
    clearTimeout(this.flashTimer);
    this.flashTimer = null;
  }

  /** Scroll so change `index` is on screen (a third of the way down), unless some of it already is. */
  private revealTarget(index: number): void {
    const t = this.marks?.targets[index];
    if (t) this.revealRows(t);
  }

  /** Scroll so rows `first`..`last` are on screen (a third of the way down), unless some of them already are. */
  private revealRows(t: { first: number; last: number }): void {
    if (t.last < this.top || t.first >= this.top + this.bodyHeight) this.setTop(t.first - Math.floor(this.bodyHeight / 3));
  }

  /** The status message for a content change, worded from the hunks and fitted when drawn. */
  private notifyChange(lead: string, short: string, hunks: Hunk[], ms: number): void {
    const summary = hunks.length ? summarize(hunks) : null;
    this.notify((w: number) => changeStatus({
      lead, short, summary,
      // Worked out at each frame: once the change is scrolled into view, "below" goes away.
      where: summary && this.whereMarks ? whereOf(this.whereMarks.targets, this.top, this.bodyHeight) : '',
    }, w), ms);
  }

  /** What a change's status points at: in `d` the save's own rows (gone with the flash), else the markers. */
  private get whereMarks(): ChangeMarks | null {
    return this.headMarks ? this.flashMarks : this.marks;
  }

  private clearChanges(): void {
    this.changes = null;
    this.marks = null;
    this.changeCurrent = -1;
    this.noMarks = 'cleared';
    this.stopFlash();
  }

  /** The shown file's changes for the explorer's `d` banner; null until they are worked out. */
  private changeCount(): ChangeCount | null {
    if (!this.headMarks) return null;
    if (this.marks) return { total: this.marks.targets.length, current: this.changeCurrent };
    // No marks: the file is as HEAD has it, or its diff is still being read (no count yet).
    return this.noMarks === 'same-as-head' ? { total: 0, current: -1 } : null;
  }

  /** `{` / `}`: go to the previous / next change, wrapping around. */
  private stepChange(dir: 1 | -1): void {
    const targets = this.marks?.targets ?? [];
    if (!targets.length) return this.notify(noMarksMessage(this.noMarks));
    const r = stepTarget(targets, this.changeCurrent, this.top, this.bodyHeight, dir)!;
    this.changeCurrent = r.index;
    this.revealTarget(r.index);
    this.notify(stepMessage(r.index, targets.length, r.wrapped, dir));
  }

  /** What is at the top of the screen, for remembering the position; null at the very top. */
  topPosition(): SavedPosition | null {
    if (this.top === 0) return null;
    const a = anchorAt(this.lines, this.top);
    return a ? { line: a.line, row: a.row, rows: a.rows } : null;
  }

  /** True once the viewer has quit. */
  get isClosed(): boolean { return this.closed; }

  private toggleFollow(): void {
    if (this.follow === 'on') { this.follow = 'off'; this.notify('follow off'); return; }
    this.follow = 'on';
    this.top = this.maxTop;
    // The reload behaviours are exclusive: following the end turns jump-to-change off.
    if (this.jump) { this.jump = false; this.notify('follow on, jump to change off'); return; }
    this.notify('follow on');
  }

  /** `z`: jump-to-change mode on or off; turning it on turns follow mode off. */
  private toggleJump(): void {
    if (this.jump) { this.jump = false; this.notify('jump to change off'); return; }
    this.jump = true;
    if (this.follow !== 'off') { this.follow = 'off'; this.notify('jump to change on, follow off'); return; }
    this.notify('jump to change on');
  }

  /** Enter the alternate screen, paint, and resolve when the user quits. */
  run(): Promise<void> {
    this.running = true;
    this.screen.enter();
    if (this.guarded(() => this.relayout()) && this.opts.initial) this.top = Math.min(this.maxTop, topFor(this.lines, this.opts.initial));
    this.paint();
    if (this.explorer) void this.loadIgnored();
    this.attachInput();
    this.screen.write(this.probe.query());
    process.stdout.on('resize', this.onResize);
    process.on('SIGTERM', this.onSigterm);
    process.on('SIGHUP', this.onSigterm);
    process.on('SIGINT', this.onSigint);
    return new Promise<void>(resolve => {
      this.resolveDone = () => {
        this.closed = true;
        if (this.messageTimer) clearTimeout(this.messageTimer);
        if (this.escTimer) clearTimeout(this.escTimer);
        this.cancelGrepTimer();
        this.stopFlash();
        this.stopEdgeScroll();
        this.commandRun?.stop();
        process.stdout.off('resize', this.onResize);
        process.off('SIGTERM', this.onSigterm);
        process.off('SIGHUP', this.onSigterm);
        process.off('SIGINT', this.onSigint);
        this.detachInput();
        this.screen.leave(this.diagrams ? deleteAllSequence : '');
        resolve();
      };
    });
  }

  /** Read keys: raw mode (no echo, no line buffering) and our data listener. */
  private attachInput(): void {
    if (this.input.destroyed) this.input = this.openInput();
    this.input.setEncoding('utf8');
    this.input.setRawMode?.(true);
    this.input.on('data', this.onData);
    this.input.resume();
  }

  /** Stop reading keys and give the terminal its cooked mode back (for a child, or at the end). */
  private detachInput(): void {
    this.input.off('data', this.onData);
    this.input.setRawMode?.(false);
    this.input.pause();
    // Only process.stdin stops reading on pause: a /dev/tty stream we opened would keep taking the
    // keys typed into a child (and fail with EIO once a shell takes the terminal), and would keep
    // scribe from exiting. Closed; `attachInput` opens it again.
    if (this.input !== process.stdin) this.input.destroy();
  }

  private readonly onData = (raw: string): void => {
    this.take(this.decoder.feed(raw));
    this.scheduleExpiry();
  };

  /** Decoded input: terminal replies go to the probe (never typed), everything else is handled. */
  private take(keys: Key[]): void {
    for (const k of keys) {
      if (k.kind === 'reply') this.probe.reply(k.seq);
      else this.handle(k);
    }
  }

  /**
   * Resolve a held sequence when its wait is over (a lone ESC: Escape after 50 ms; anything else
   * dropped whole after 500 ms). When the timer fires, input that queued up while the event loop
   * was blocked is still unread (Node runs timers before it polls), so give the loop one turn
   * first: the rest of a split sequence then arrives before the decision.
   */
  private scheduleExpiry(): void {
    if (this.escTimer) { clearTimeout(this.escTimer); this.escTimer = null; }
    const wait = this.decoder.nextExpiry();
    if (wait === null) return;
    this.escTimer = setTimeout(() => {
      this.escTimer = null;
      setImmediate(() => {
        if (this.closed || this.suspended) return;
        this.take(this.decoder.expire());
        this.scheduleExpiry();
      });
    }, wait);
  }
  private readonly onResize = (): void => this.refresh();
  /** While the editor has the terminal, quitting would reset its modes under it: quit on return. */
  private readonly onSigterm = (): void => { if (this.suspended) this.quitWhenBack = true; else this.quit(); };
  /** Ctrl-C typed in the editor reaches the whole foreground group, scribe included: ignore it then. */
  private readonly onSigint = (): void => { if (!this.suspended) this.quit(); };

  quit(): void {
    this.resolveDone?.();
    this.resolveDone = null;
  }

  /** Set the top line, clamped. Scrolling up while following pauses follow mode (F resumes it). */
  private setTop(top: number): void {
    this.top = Math.max(0, Math.min(this.maxTop, top));
    if (this.follow === 'on' && this.top < this.maxTop) this.follow = 'paused';
  }

  /** Bring line `i` on screen a third of the way down, unless it already is (a jump keeps context). */
  private revealLine(i: number): void {
    const h = this.bodyHeight;
    if (i < this.top || i >= this.top + h) this.setTop(i - Math.floor(h / 3));
  }

  private scrollTo(top: number): void {
    this.setTop(top);
    this.paint();
  }

  private handle(key: Exclude<Key, { kind: 'reply' }>): void {
    // Keys after `e` in the same input chunk must not act (or paint) while the editor starts.
    if (this.suspended) return;
    if (key.kind === 'wheel') return this.onWheel(key);
    if (key.kind === 'mouse') return this.onMouse(key);
    if (key.kind === 'paste') return this.onPaste(key.text);
    if (this.commandRun) {
      if (key.name === 'escape' || (key.ctrl && key.name === 'c')) this.commandRun.stop();
      return;
    }
    if (key.ctrl && key.name === 'c') return this.quit();
    switch (this.mode) {
      case 'help': this.mode = 'normal'; return this.paint();
      case 'command': return this.commandKey(key);
      case 'output': this.output = null; this.mode = 'normal'; return this.paint();
      case 'search': return this.searchKey(key);
      case 'outline': return this.outlineKey(key);
      case 'hints': return this.hintKey(key);
      case 'finder': return this.finderKey(key);
      case 'normal': break;
    }
    const remapped = key.alt || key.ctrl ? undefined : this.opts.keys?.get(key.name);
    if (remapped !== undefined) key = { ...key, name: remapped };
    const digit = /^[0-9]$/.test(key.name) && !key.alt && !key.ctrl;
    if (this.numberTyped && !digit) {
      // A partly typed number: Esc cancels only the number; any other key cancels it and then acts.
      this.numberTyped = '';
      // `e` while typing a number only cancels it: the editor never starts from a half-typed number.
      if (key.name === 'escape' || key.name === 'e') return this.paint();
    }
    if (digit) return this.numberKey(key.name);
    // Alt and Ctrl plus a letter are not the plain letter (Ctrl-Q must not quit, Ctrl-F not open hints).
    if (key.alt || key.ctrl) return;
    if (this.explorer) {
      if (key.name === 'tab') return this.toggleFocus();
      if (key.name === 't') return this.toggleExplorer();
      if (key.name === '<') return this.resizeExplorer(-1);
      if (key.name === '>') return this.resizeExplorer(1);
      if (key.name === 'D') { void this.toggleChanges(); return; }
      if (key.name === 's' || (key.name === '/' && this.explorerFocused)) return this.openGrep();
      if (key.name === 'd') { void this.toggleHeadMarks(); return; }
      // `o` opens a file while the explorer has the keys; with the document's keys it is the outline.
      if (key.name === 'p' || (key.name === 'o' && this.explorerFocused)) return this.openFinder('file');
      // The explorer's own keys; any other key (q, ?, e, w ...) acts on the document as usual.
      if (this.explorerFocused && this.explorerKey(key.name)) return;
    }
    const h = this.bodyHeight;
    switch (key.name) {
      case 'q': return this.quit();
      case 'escape':
        // The content search goes first: its list was narrowed last, and the document's search with it.
        if (this.explorer?.grepQuery != null) return this.endGrep();
        if (this.selection || this.search) { this.clearSelection(); this.clearSearch(); return this.paint(); }
        // Leaving `d` / `D` comes before the markers: in `d` they are the mode's own, and go with it.
        if (this.explorer?.showingChanges) return this.showEveryFile();
        if (this.changes) { this.clearChanges(); return this.paint(); }
        // Esc only dismisses; with nothing left to dismiss it says how to quit instead.
        return this.notify(ESC_HINT);
      case 'j': case 'down': return this.scrollTo(this.top + 1);
      case 'k': case 'up': return this.scrollTo(this.top - 1);
      case 'J': return this.scrollTo(this.top + Math.floor(h / 2));
      case 'K': return this.scrollTo(this.top - Math.floor(h / 2));
      case ' ': case 'pgdn': return this.scrollTo(this.top + h);
      case 'b': case 'pgup': return this.scrollTo(this.top - h);
      case 'g': case 'home': return this.scrollTo(0);
      case 'G': case 'end': return this.scrollTo(this.maxTop);
      case '?': this.setMode('help'); return this.paint();
      case 'F': return this.toggleFollow();
      case 'z': return this.toggleJump();
      case 'D': return this.notify('D lists changed files when browsing a folder (scribe DIR)');
      case 'd': return this.notify('d marks changes against git when browsing a folder (scribe DIR)');
      case 's': return this.notify('s searches file contents when browsing a folder (scribe DIR)');
      case 'c': return this.copyAll();
      case '}': return this.stepChange(1);
      case '{': return this.stepChange(-1);
      case 'r': void this.reload(); return;
      case 'e': void this.edit(); return;
      case 'm': return this.toggleMeta();
      case '!': this.setMode('command'); this.commandText = ''; this.commandMatches = []; return this.paint();
      case '/': this.searchTarget = 'document'; this.setMode('search'); this.prompt = ''; return this.paint();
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

  // ---- browse mode: the explorer ----

  /** Tab: move the keys between the explorer and the document, showing the explorer if `t` hid it. */
  private toggleFocus(): void {
    if (!this.explorerShown) { this.explorerShown = true; this.focus = 'explorer'; return this.refresh(); }
    if (!this.explorerCols) return this.notify('the window is too narrow for the explorer');
    this.focus = this.focus === 'explorer' ? 'viewer' : 'explorer';
    this.paint();
  }

  /** `t`: hide or show the explorer; showing it gives it the keys. */
  private toggleExplorer(): void {
    this.explorerShown = !this.explorerShown;
    this.focus = this.explorerShown ? 'explorer' : 'viewer';
    if (this.explorerShown && !this.explorerCols) this.notify('the window is too narrow for the explorer');
    this.clearSelection();
    this.refresh(); // the document's pane changed width
  }

  /** A key for the explorer: true when it took it. */
  private explorerKey(name: string): boolean {
    if (name === 'r') {
      // `r` reads the folders again, and the file in the viewer too.
      this.refreshExplorer();
      return false;
    }
    if (name === 'l') { this.openFinder('folder'); return true; }
    if (name === 'h') { this.cdUp(); return true; }
    const action = this.explorer!.key(name, this.explorerHeight);
    if (!action) return false;
    this.explorerAction(action);
    return true;
  }

  private explorerAction(action: ExplorerAction): void {
    if (action.focusViewer) this.focus = 'viewer';
    if (action.step) this.stepChange(action.step);
    // Always asked for, even when it is the file shown: a load of another file may be in flight,
    // and asking again is what cancels it (the caller skips a file already shown).
    if (action.preview) this.opts.select?.(action.preview);
    this.paint();
  }

  // ---- browse mode: content search ----

  /** `/` in the explorer, or `s`: the content search prompt, the explorer shown. */
  private openGrep(): void {
    if (!this.explorerShown) this.toggleExplorer();
    this.searchTarget = 'grep';
    this.setMode('search');
    this.prompt = '';
    this.paint();
  }

  /**
   * The content search prompt changed: search once typing pauses, if enough is typed. Too little
   * typed lists every file again, so the list never shows a text the prompt no longer holds.
   */
  private scheduleGrep(): void {
    this.cancelGrepTimer();
    const text = this.prompt;
    if ([...text].length < GREP_MIN_CHARS) {
      const explorer = this.explorer!;
      if (explorer.grepQuery === null) return;
      explorer.clearGrep();
      if (this.path) explorer.select(this.path, this.explorerHeight);
      return;
    }
    this.grepTimer = setTimeout(() => {
      this.grepTimer = null;
      void this.runGrep(text);
    }, GREP_DEBOUNCE_MS);
  }

  private cancelGrepTimer(): void {
    if (this.grepTimer) clearTimeout(this.grepTimer);
    this.grepTimer = null;
  }

  /**
   * List only the files containing `text`, and search the document for it too, so the file shown
   * opens at its first match and `n` / `N` step through it. The file shown stays if it matches,
   * else the first match is shown.
   */
  private async runGrep(text: string): Promise<void> {
    const explorer = this.explorer!;
    this.paint(); // the note under the header says a search runs
    let result: 'shown' | 'superseded' | 'not-git';
    try {
      result = await explorer.grep(text);
    } catch (err) {
      return this.notify(`cannot search the files: ${(err as Error).message}`, 4000);
    }
    if (result === 'superseded' || this.closed) return;
    if (result === 'not-git') return this.notify('not in a git repository: content search needs git', 3000);
    this.setMatches(text, true);
    if (this.path && explorer.select(this.path, this.explorerHeight)) {
      this.revealFirstMatch();
      return this.paint();
    }
    // The file shown opens at its first match when it has loaded (`open`).
    const first = explorer.firstFile();
    if (first) {
      explorer.select(first, this.explorerHeight);
      this.opts.select?.(first);
    }
    this.paint();
  }

  /** Esc: end the content search, the document's with it kept (a second Esc ends that). */
  private endGrep(): void {
    const explorer = this.explorer!;
    this.cancelGrepTimer();
    explorer.clearGrep();
    if (this.path) explorer.select(this.path, this.explorerHeight);
    this.notify(explorer.showingChanges ? 'showing every changed file' : 'showing every file');
  }

  /** The document search's first match, scrolled into view (a content search's file opening). */
  private revealFirstMatch(): void {
    const s = this.search;
    if (!s || !s.matches.length) return;
    s.current = 0;
    this.revealLine(s.matches[0]!.line);
  }

  // ---- browse mode: find a file by name ----

  /**
   * `o` (explorer) or `p`: the find-a-file box over the window; `l` (explorer): the same box listing
   * folders, to browse one. The files are listed in the background.
   */
  private openFinder(kind: FinderKind): void {
    const finder = new Finder(kind);
    this.finder = finder;
    this.setMode('finder');
    this.paint();
    void this.listForFinder(finder);
  }

  /**
   * Browse `root` instead, opened at its README (or first file), as `scribe DIR` opens. The file
   * is shown even with the explorer hidden: what is shown decides where the next command runs.
   */
  private reroot(root: string): void {
    const explorer = this.explorer!;
    this.metaCache.clear();
    if (root !== explorer.tree.root) this.previousRoot = explorer.tree.root;
    explorer.setRoot(root);
    const first = explorer.initialFile();
    if (first) {
      explorer.select(first, this.explorerHeight);
      if (first !== this.path) this.opts.select?.(first);
    }
    void this.loadIgnored();
    if (explorer.showingChanges) void this.listChanges();
    if (explorer.grepQuery !== null) void this.runGrep(explorer.grepQuery);
  }

  /** `D`: show only the files that differ from HEAD in the explorer, or every file again. */
  private async toggleChanges(): Promise<void> {
    const explorer = this.explorer!;
    // From `d`: keep the list, drop the markers against HEAD.
    if (this.headMarks) {
      this.stopHeadMarks();
      return this.notify('changed files, each shown whole: no diff against HEAD');
    }
    if (explorer.showingChanges) return this.showEveryFile();
    if (!this.explorerShown) this.toggleExplorer();
    this.paint();
    await this.listChanges();
  }

  /** Leave `d` / `D`: every file listed again, markers as usual, the cursor on the file shown. */
  private showEveryFile(): void {
    this.stopHeadMarks();
    this.explorer!.hideChanges();
    if (this.path) this.explorer!.select(this.path, this.explorerHeight);
    const grep = this.explorer!.grepQuery;
    this.notify(grep === null ? 'showing every file' : `showing every file containing "${oneLine(grep)}"`);
  }

  /**
   * List the changed files again (`D`, `r`, another folder browsed). The cursor goes to the file
   * shown, or, when that one has no changes, to the first changed file, which is shown.
   */
  private async listChanges(): Promise<void> {
    const explorer = this.explorer!;
    let result: 'shown' | 'superseded' | 'not-git';
    try {
      result = await explorer.showChanges();
    } catch (err) {
      this.stopHeadMarks();
      return this.notify(`cannot list the changed files: ${(err as Error).message}`, 4000);
    }
    if (result === 'superseded') return;
    if (result === 'not-git') {
      this.stopHeadMarks();
      return this.notify('not in a git repository: no changes to show', 3000);
    }
    if (this.path && explorer.select(this.path, this.explorerHeight)) {
      // The file shown stays: what it differs from HEAD by may have changed.
      if (this.headMarks) void this.loadBase();
      return this.paint();
    }
    const first = explorer.firstFile();
    if (first) {
      explorer.select(first, this.explorerHeight);
      this.opts.select?.(first);
    } else if (this.headMarks) {
      // Nothing differs from HEAD any more (a commit): the markers against the old HEAD go.
      void this.loadBase();
    }
    this.paint();
  }

  /** `--diff`: start in `d`, as if it were pressed as soon as the first screen is up. Browse mode only. */
  startInDiff(): Promise<void> {
    if (!this.explorer) throw new Error('--diff needs a folder');
    return this.toggleHeadMarks();
  }

  /**
   * `d`: list only the changed files, as `D` does, and mark everything the file shown differs from
   * HEAD by; again: every file, markers as usual (the last change only).
   */
  private async toggleHeadMarks(): Promise<void> {
    const explorer = this.explorer!;
    if (this.headMarks) return this.showEveryFile();
    this.headMarks = true;
    explorer.marked = true;
    // Markdown is shown as its source in `d`: highlighted as markdown once the grammar is in.
    this.opts.languages?.(['markdown']);
    // Already listing the changes (`D`): mark the file shown; else listing them marks it.
    if (explorer.showingChanges) {
      this.paint();
      return this.loadBase();
    }
    if (!this.explorerShown) this.toggleExplorer();
    this.paint();
    await this.listChanges();
  }

  /** Leave `d`: markers go back to showing the last change only (none until the next one). */
  private stopHeadMarks(): void {
    if (!this.headMarks) return this.paint();
    this.headMarks = false;
    this.explorer!.marked = false;
    this.base = null;
    this.baseGen++;
    if (this.changes) this.clearChanges();
    this.noMarks = 'unchanged';
    this.guarded(() => this.relayout());
    this.paint();
  }

  /**
   * `d`: read the file shown as HEAD has it, then mark everything it differs from it by. A file
   * HEAD does not have is all new; one git does not list as changed, a notice, or a deleted one
   * (shown from HEAD already) has nothing to mark.
   */
  private async loadBase(): Promise<void> {
    const gen = ++this.baseGen;
    this.base = null;
    const path = this.path;
    if (!this.headMarks || path === null) return;
    const change = this.explorer!.changeOf(path);
    let base = this.source;
    if (change && this.shownText) {
      if (change.headPath === undefined) base = '';
      else {
        try {
          base = await headSource(this.explorer!.tree.root, change.headPath);
        } catch (err) {
          if (gen === this.baseGen) this.notify(`cannot read ${oneLine(basename(path))} from HEAD: ${(err as Error).message}`, 4000);
          return;
        }
      }
    }
    if (gen !== this.baseGen || this.path !== path || this.closed) return;
    // A binary file is shown as a notice: there is nothing to line up against.
    if (base.slice(0, 8000).includes('\0')) base = this.source;
    this.base = base;
    const hunks = diffLines(base, this.source).hunks;
    this.changes = hunks.length ? hunks : null;
    this.marks = null;
    this.changeCurrent = -1;
    this.noMarks = hunks.length ? 'nothing-shown' : 'same-as-head';
    this.guarded(() => this.relayout());
    this.paint();
  }

  /** `h` in the explorer: browse the folder above the browsed one, as `cd ..` at `!` does. */
  private cdUp(): void {
    const root = this.explorer!.tree.root;
    const parent = dirname(root);
    if (parent === root) return this.notify('already at the top folder');
    this.reroot(parent);
    this.notify(`browsing ${oneLine(basename(parent) || parent)}/`, 2000, 'folder');
  }

  /**
   * `m`: show or hide the explorer's info strip; with the explorer hidden (or the window too
   * narrow for it), say it in one line instead.
   */
  private toggleMeta(): void {
    if (!this.explorerCols) { void this.showMeta(); return; }
    this.metaShown = !this.metaShown;
    if (this.metaShown && !this.stripRows) {
      this.metaShown = false;
      return this.notify('the window is too short for the info strip');
    }
    // The tree got shorter or taller: keep the cursor in view.
    const row = this.explorer!.current;
    if (row) this.explorer!.select(row.path, this.explorerHeight);
    this.paint();
  }

  /**
   * The info strip's rows, each `width` cells: a rule, then the details of the row under the
   * cursor. Drawing a row not looked up yet starts the lookup; it is drawn again when it lands.
   */
  private metaStrip(width: number): string[] {
    const line = (text: string, style: Style): string => {
      const fitted = fitText(oneLine(text), width - 1);
      return renderSegments([seg(` ${fitted}${' '.repeat(Math.max(0, width - 1 - textWidth(fitted)))}`, style)]);
    };
    const out = [renderSegments([seg('─'.repeat(width), theme.explorerBorder)])];
    const row = this.explorer!.current;
    let texts: string[] = ['nothing here'];
    if (row) {
      const entry = this.metaCache.get(row.path);
      if (entry === undefined) {
        this.metaCache.set(row.path, null);
        void this.loadMeta(row.path);
      }
      if (!entry) texts = ['…'];
      else if ('error' in entry) texts = [entry.error];
      else texts = metaRows(entry.meta, new Date());
    }
    texts.forEach((text, i) => out.push(line(text, i === 0 ? theme.explorerHeader : {})));
    while (out.length < META_ROWS + 1) out.push(' '.repeat(width));
    return out;
  }

  /** Look `path` up for the strip; drawn if the cursor is still on it. */
  private async loadMeta(path: string): Promise<void> {
    let entry: { meta: Meta } | { error: string };
    try {
      entry = { meta: await readMeta(path) };
    } catch (err) {
      entry = { error: `cannot read: ${(err as NodeJS.ErrnoException).code ?? (err as Error).message}` };
    }
    // Forgotten meanwhile (the folders were read again): the next frame looks it up afresh.
    if (this.metaCache.get(path) !== null) return;
    // Browsing a large tree visits many rows: keep the cache from growing without end.
    if (this.metaCache.size > 1000) this.metaCache.clear();
    this.metaCache.set(path, entry);
    if (this.stripRows && this.explorer?.current?.path === path) this.paint();
  }

  /** `m`: a line as `ls -la` gives it, about the row under the explorer's cursor (with the keys), else the file shown. */
  private async showMeta(): Promise<void> {
    const row = this.explorerFocused ? this.explorer!.current : undefined;
    const path = row ? row.path : this.path === null ? null : resolvePath(this.path);
    if (!path) return this.notify(this.fromStdin ? 'stdin is not a file' : 'no file here');
    let line: string;
    try {
      line = metaLine(await readMeta(path), new Date());
    } catch (err) {
      return this.notify(`cannot read ${oneLine(basename(path))}: ${(err as Error).message}`, 4000);
    }
    this.notify(line, 8000);
  }

  /** Read the explorer's folders again, and ask git again what it ignores. */
  private refreshExplorer(): void {
    if (!this.explorer) return;
    this.metaCache.clear();
    this.explorer.refresh(this.explorerHeight);
    void this.loadIgnored();
    if (this.explorer.showingChanges) void this.listChanges();
    if (this.explorer.grepQuery !== null) void this.runGrep(this.explorer.grepQuery);
  }

  /** Grey what git ignores in the explorer, once git has said what that is. */
  private async loadIgnored(): Promise<void> {
    try {
      if (await this.explorer!.loadIgnored()) this.paint();
    } catch (err) {
      this.notify(`cannot ask git what it ignores: ${(err as Error).message}`, 4000);
    }
  }

  private async listForFinder(finder: Finder): Promise<void> {
    try {
      const list = await this.explorer!.files();
      if (this.finder !== finder) return;
      finder.setList(finder.kind === 'folder' ? folderList(list) : list);
    } catch (err) {
      if (this.finder !== finder) return;
      finder.error = `cannot list the files: ${(err as Error).message}`;
    }
    this.paint();
  }

  private closeFinder(): void {
    this.finder = null;
    this.mode = 'normal';
  }

  /** Typing narrows the list; arrows (and Ctrl-N / Ctrl-P) move; Enter opens; Esc closes. */
  private finderKey(key: Key & { kind: 'key' }): void {
    const finder = this.finder;
    if (!finder) { this.mode = 'normal'; return this.paint(); }
    const page = Math.max(1, this.finderRows() - 1);
    if (key.ctrl) {
      if (key.name === 'u') finder.setQuery('');
      else if (key.name === 'n') finder.move(1);
      else if (key.name === 'p') finder.move(-1);
      else return;
      return this.paint();
    }
    switch (key.name) {
      case 'escape': this.closeFinder(); return this.paint();
      case 'enter': return this.pickFound(finder);
      case 'down': finder.move(1); return this.paint();
      case 'up': finder.move(-1); return this.paint();
      case 'pgdn': finder.move(page); return this.paint();
      case 'pgup': finder.move(-page); return this.paint();
      case 'backspace': finder.setQuery([...finder.query].slice(0, -1).join('')); return this.paint();
    }
    if (key.alt || key.name.length !== 1) return;
    finder.setQuery(finder.query + key.name);
    this.paint();
  }

  /**
   * Enter: show the selected file, reveal it in the explorer, and give the keys to the viewer; or,
   * in the cd box, browse the selected folder (`cd -` comes back).
   */
  private pickFound(finder: Finder): void {
    const rel = finder.selected();
    if (!rel) return;
    this.closeFinder();
    const explorer = this.explorer!;
    const path = join(explorer.tree.root, rel);
    if (finder.kind === 'folder') {
      this.reroot(path);
      return this.notify(`browsing ${oneLine(basename(path))}/`, 2000, 'folder');
    }
    // A file with no changes, picked while only changed files are listed: list every file.
    if (explorer.showingChanges && !explorer.changeOf(path)) this.showEveryFile();
    // A file made after its folder was read is not in the tree yet: read the folders again, or
    // the cursor would stay on another file (and `e` would come back to that one).
    if (!explorer.select(path, this.explorerHeight)) {
      this.refreshExplorer();
      explorer.select(path, this.explorerHeight);
    }
    this.explorerAction({ preview: path, focusViewer: true });
  }

  /** Rows of matches the box shows. */
  private finderRows(): number {
    return Math.max(1, Math.min(20, this.bodyHeight - 4));
  }

  /** Browse mode: if the explorer's cursor is on a file other than the one shown, show it. */
  private syncExplorer(): void {
    const row = this.explorerCols ? this.explorer?.current : undefined;
    if (row?.kind === 'file' && row.path !== this.path) this.opts.select?.(row.path);
  }

  private async reload(): Promise<void> {
    if (!this.opts.reload) return this.notify(this.fromStdin ? 'nothing to reload: the text came from stdin' : 'nothing to reload');
    const path = this.path;
    try {
      const r = await this.opts.reload();
      // Browse mode: another file may have been opened meanwhile; its content is not this one's.
      if (!r || this.closed || this.suspended || this.path !== path) return;
      const { tree, source } = r;
      this.applyContent(tree, source, 'reloaded', 'reloaded');
    } catch (err) {
      this.notify(`reload failed: ${(err as Error).message}`);
    }
  }

  // ---- editing hand-off ----

  /** The line `e` opens at: the last click if that line is still on screen, else the top line. */
  private editLine(): number {
    const end = Math.min(this.lines.length, this.top + this.bodyHeight);
    if (this.clickSource !== null) {
      const exact = exactLines(this.lines);
      for (let i = this.top; i < end; i++) if (this.editLineOf(i, exact) === this.clickSource) return this.clickSource;
    }
    // A screen of removed rows at the end has no current line below it: the line they followed.
    return anchorAt(this.lines, this.top)?.line ?? this.removedAt?.get(this.top) ?? 1;
  }

  /** The line `e` opens at for row `i`: its source line, or for a removed row the line it sat above. */
  private editLineOf(i: number, exact: readonly (number | null)[]): number | null {
    return exact[i] ?? this.removedAt?.get(i) ?? null;
  }

  /**
   * `e`: hand the terminal to the editor, then take it back, re-read the file and keep the
   * reading position. Every exit path ends with the viewer drawn and reading keys again.
   */
  private async edit(): Promise<void> {
    if (this.suspended || this.closed || !this.running) return;
    if (this.path === null) return this.notify(this.fromStdin ? 'no file to edit: the text came from stdin' : 'no file to edit: pick one in the explorer');
    // Shown as HEAD has it: the editor would make a new file, hidden behind HEAD's copy.
    if (this.explorer?.changeOf(this.path)?.kind === 'D') return this.notify('deleted in the work tree: shown from HEAD, read-only');
    this.suspended = true; // synchronously: the rest of this input chunk is dropped
    const line = this.editLine();
    const path = this.path;
    const cmd = editorCommand(process.env, resolvePath(path), line);
    let before: string | null = null;
    let exit: ChildExit = { code: null, signal: null, error: null };
    let source: string | null = null;
    let handed = false;
    /** Not a regular file (browse mode can show a FIFO or a device): not edited, and never read, which could block for good. */
    let refused = false;
    try {
      try {
        const r = await readRegular(path);
        if (r.kind === 'text') before = r.source; else refused = true;
      } catch { /* compared as changed if it appears */ }
      if (!refused) {
        const back = await this.withTerminal(async () => {
          const childExit = await runInTerminal(cmd.file, cmd.argv);
          let after: string | null = null;
          try {
            const r = await readRegular(path);
            if (r.kind === 'text') after = r.source;
          } catch { /* reported as a missing file below */ }
          return { childExit, after };
        });
        if (!back) return;
        handed = true;
        exit = back.childExit;
        source = back.after;
      }
    } catch (err) {
      exit = { code: null, signal: null, error: (err as Error).message };
    } finally {
      if (!this.closed) this.suspended = false;
    }
    if (this.quitWhenBack) return this.quit();
    if (this.closed) return;
    if (refused) return this.notify('not a regular file: nothing to edit');
    const changed = source !== null && source !== before;
    let parseError = '';
    let hunks: Hunk[] | null = null;
    if (source !== null && this.opts.edited) {
      // Diffed against what was on screen (saves seen by the watcher meanwhile were not shown), so
      // the changes are marked. Coming back never jumps: the reader returns to where they were.
      try {
        const tree = this.opts.edited(source);
        if (tree) hunks = this.takeContent(tree, source);
      } catch (err) { parseError = (err as Error).message; }
    }
    if (!hunks) {
      if (changed) this.clickSource = null;
      this.clearSelection();
      this.guarded(() => this.relayout()); // keeps the content at the top (or the end in follow mode), as for a file change
    }
    // A file the explorer's cursor reached while the editor ran was not shown: show it now.
    this.syncExplorer();
    if (parseError) return this.notify(`could not show the edited file, keeping last render: ${parseError}`, 4000);
    const outcome = editOutcome(cmd, exit, changed, handed && source === null);
    if (hunks?.length) return this.notifyChange(outcome, outcome, hunks, 4000);
    this.notify(outcome, 4000);
  }

  /**
   * `!`: hand the terminal to $SHELL in the folder under the explorer's cursor (else the shown
   * file's), then take it back, read the folders again and reload the file, as `r` does.
   */
  private async shell(): Promise<void> {
    if (this.suspended || this.closed || !this.running) return;
    this.suspended = true; // synchronously: the rest of this input chunk is dropped
    const cmd = shellCommand(process.env);
    const { folder } = this.commandPlace();
    let exit: ChildExit = { code: null, signal: null, error: null };
    try {
      // Checked first: spawn blames the shell ("spawn zsh ENOENT") for a missing folder.
      const st = await stat(folder);
      if (!st.isDirectory()) throw new Error(`not a folder: ${folder}`);
      const back = await this.withTerminal(() => {
        // A folder name can hold control characters: none reaches the terminal raw.
        process.stdout.write(`scribe: ${cmd.name} in ${sanitise(folder)}; type exit to come back\n`);
        return runInTerminal(cmd.file, [], folder);
      });
      if (!back) return;
      exit = back;
    } catch (err) {
      exit = { code: null, signal: null, error: (err as Error).message };
    } finally {
      if (!this.closed) this.suspended = false;
    }
    if (this.quitWhenBack) return this.quit();
    if (this.closed) return;
    const outcome = shellOutcome(cmd, exit);
    if (outcome) return this.notify(outcome, 4000);
    // Files may have been added, moved or deleted, and the watcher was ignored meanwhile.
    this.refreshExplorer();
    // The cursor may have moved off a deleted file onto another: show that one.
    this.syncExplorer();
    await this.reloadIfChanged();
  }

  /**
   * Where `!` runs: the folder under the explorer's cursor (else the shown file's), and the path
   * `$f` names (the row under the cursor, else the shown file, else nothing).
   */
  private commandPlace(): { folder: string; target: string } {
    const row = this.explorerFocused ? this.explorer!.current : undefined;
    let shown = this.path === null ? null : resolvePath(this.path);
    // Browsing: a file from outside the browsed folder (shown before a `cd`, or through a link)
    // does not decide where commands run; the browsed folder does.
    const root = this.explorer?.tree.root;
    const outside = shown && root ? relative(root, shown) : '';
    if (outside === '..' || outside.startsWith('..' + sep)) shown = null;
    const folder = shellFolder({
      cursor: row ?? null,
      shown,
      root: this.explorer?.tree.root ?? null,
      cwd: process.cwd(),
    });
    return { folder, target: row?.path ?? shown ?? '' };
  }

  /** A key at the `!` prompt: Enter runs the command, or opens $SHELL when nothing was typed. */
  private commandKey(key: Key & { kind: 'key' }): void {
    this.commandMatches = [];
    if (key.name === 'tab') { void this.completeCommand(); return; }
    if (key.name === 'escape') { this.mode = 'normal'; return this.paint(); }
    if (key.name === 'enter') {
      this.mode = 'normal';
      const text = this.commandText.trim();
      if (!text) { void this.shell(); return; }
      void this.runCommandLine(text);
      return;
    }
    if (key.name === 'backspace') { this.commandText = [...this.commandText].slice(0, -1).join(''); return this.paint(); }
    if (key.ctrl) {
      if (key.name === 'u') { this.commandText = ''; this.paint(); }
      return;
    }
    if (key.alt || key.name.length !== 1) return;
    this.commandText += key.name;
    this.paint();
  }

  /** Tab: complete the last word, a command from $PATH or a file in the folder the command runs in. */
  private async completeCommand(): Promise<void> {
    const line = this.commandText;
    const word = lastWord(line);
    if (!word) return;
    let candidates: Candidate[];
    try {
      if (word.command && !word.value.includes('/')) {
        this.commands ??= commandCandidates(process.env.PATH);
        candidates = await this.commands;
      } else {
        candidates = await fileCandidates(word, this.commandPlace().folder, process.env.HOME);
      }
    } catch (err) {
      this.commands = null;
      if (this.mode !== 'command' || this.commandRun || this.commandText !== line) return;
      this.commandMatches = [`cannot complete: ${(err as Error).message}`];
      return this.paint();
    }
    // Typed on (or left the prompt) while the folder was read: that wins.
    if (this.mode !== 'command' || this.commandRun || this.commandText !== line) return;
    const done = completeLine(line, word, candidates);
    this.commandText = done.line;
    this.commandMatches = done.matches;
    this.paint();
  }

  /**
   * Run a `!` command while scribe stays on screen. Then read the folders again and reload the
   * file if it changed, and show the output: one line in the status bar, more in a panel.
   */
  private async runCommandLine(text: string): Promise<void> {
    const { folder, target } = this.commandPlace();
    try {
      const st = await stat(folder);
      if (!st.isDirectory()) return this.notify(`not a folder: ${folder}`, 4000);
    } catch (err) {
      return this.notify(`cannot run here: ${(err as Error).message}`, 4000);
    }
    if (this.closed) return;
    const run = runCommand(text, folder, target, this.previousRoot);
    this.commandRun = run;
    this.setMode('command');
    this.paint();
    let result: Awaited<RunningCommand['done']>;
    try {
      result = await run.done;
    } catch (err) {
      this.commandRun = null;
      this.mode = 'normal';
      return this.notify(`the command ran, but its folder could not be read: ${(err as Error).message}`, 4000);
    }
    const { exit, output, folder: ended } = result;
    this.commandRun = null;
    if (this.closed) return;
    this.mode = 'normal';
    // A command stopped with Esc still runs its EXIT trap: where it was stopped is no `cd`.
    let moved = false;
    let note = '';
    try {
      moved = ended !== null && exit.signal === null && await changedFolder(folder, ended);
    } catch (err) {
      note = `cannot follow the cd: ${(err as Error).message}`;
    }
    if (this.closed) return;
    // A `cd`: browse where the shell ended up (the browsed folder too, from one of its folders:
    // `cd ..` there starts it afresh). Else files may have been added, moved or deleted.
    // The explorer and the file first, then the result.
    if (moved && ended !== null && this.explorer) {
      this.reroot(ended);
      note = `browsing ${oneLine(basename(ended) || ended)}/`;
    } else {
      if (moved) note = 'cd is followed only when browsing a folder';
      this.refreshExplorer();
      this.syncExplorer();
    }
    await this.reloadIfChanged();
    if (this.closed) return;
    const lines = outputLines(output);
    const ran = commandStatus(exit, lines);
    const status = note ? `${ran} · ${note}` : ran;
    if (lines.length > 1) {
      this.output = { title: `$ ${sanitise(text)}  (${status}; any key closes)`, lines };
      this.setMode('output');
    }
    this.notify(status, 4000);
  }

  /** Back from the shell: reload the shown file only if it changed, and say so if it is gone. */
  private async reloadIfChanged(): Promise<void> {
    const path = this.path;
    if (path === null || !this.opts.reload) return this.paint();
    let r: Awaited<ReturnType<typeof readRegular>>;
    try {
      r = await readRegular(path);
    } catch (err) {
      return this.notify(readProblem(err as NodeJS.ErrnoException));
    }
    if (this.closed || this.path !== path) return;
    if (r.kind === 'text' && r.source === this.source) return this.paint();
    return this.reload();
  }

  /**
   * Hand the terminal to a child for `run` (the editor, the shell), and take it back after. Null
   * when scribe closed while waiting for the probe, before anything was handed over.
   */
  private async withTerminal<T>(run: () => Promise<T>): Promise<T | null> {
    // Probe replies typed into the child would be garbage: let the probe finish (or time out) first.
    await Promise.race([this.probe.done, new Promise(r => setTimeout(r, 600))]);
    if (this.closed) return null;
    this.handOver();
    try {
      await new Promise(r => setImmediate(r)); // stdin.pause() stops reading one tick later
      return await run();
    } finally {
      if (!this.closed) this.takeBack();
    }
  }

  /** Give the terminal to a child: normal screen, cursor, no mouse, cooked mode, stdin not read. */
  private handOver(): void {
    if (this.escTimer) { clearTimeout(this.escTimer); this.escTimer = null; }
    this.decoder.flush(); // a half-received sequence is dropped, not replayed later
    this.clearSelection();
    this.detachInput();
    this.screen.leave(this.diagrams ? deleteAllSequence : '');
  }

  /** Take the terminal back: alternate screen, mouse (unless --no-mouse), raw mode, input. */
  private takeBack(): void {
    this.screen.enter();
    this.attachInput();
    // The images were deleted on the way out (and the editor may have cleared them): send them again.
    this.diagrams?.forgetTransmissions();
  }

  // ---- mouse: wheel and selection ----

  private onWheel(key: Key & { kind: 'wheel' }): void {
    if (this.mode === 'help' || this.mode === 'outline' || this.mode === 'finder' || this.mode === 'output') return;
    if (key.x - 1 < this.paneLeft) {
      // Over the explorer: scroll its list.
      if (key.dir === 'up' || key.dir === 'down') { this.explorer!.wheel(key.dir === 'down' ? 3 : -3, this.explorerHeight); this.paint(); }
      return;
    }
    const hinting = this.mode === 'hints';
    if (hinting) this.mode = 'normal'; // the numbered links would scroll away
    if (key.dir === 'left' || key.dir === 'right') {
      const i = this.top + key.y - 1;
      const line = this.lines[i];
      if (!this.wrap && line && line.scrollFrom !== undefined) this.hscrollBlock(line, key.dir === 'right' ? WHEEL_HSTEP : -WHEEL_HSTEP);
      if (hinting) this.paint(); // the labels go now, not on the next frame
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
    if (key.button !== 0) return;
    const row = key.y - 1;
    // Columns of the document's pane: the explorer (browse mode) is to its left.
    const col = key.x - 1 - this.paneLeft;
    // A release always ends a drag, in any mode. (Entering another mode already cancelled it.)
    if (key.action === 'release') return this.release();
    if (this.mode !== 'normal') return;
    if (key.action === 'press' && col < 0 && !this.dragging) {
      // The status bar, or the info strip under the tree.
      if (row >= this.explorerHeight) return;
      this.focus = 'explorer';
      this.clearSelection();
      return this.explorerAction(this.explorer!.click(row, key.x - 1, this.explorerCols, this.explorerHeight));
    }
    this.lastPointer = { row, col };
    if (key.action === 'press') {
      if (row >= this.bodyHeight) return; // the status bar
      if (this.explorer) this.focus = 'viewer';
      const pos = this.posAt(row, col, false);
      if (!pos) { this.clearSelection(); return this.paint(); }
      const now = Date.now();
      const c = this.lastClick;
      const repeat = now - c.time < MULTI_CLICK_MS && c.line === pos.line && Math.abs(c.col - pos.col) <= 1;
      const count = repeat ? (c.count % 3) + 1 : 1;
      this.lastClick = { time: now, line: pos.line, col: pos.col, count };
      this.clickSource = this.editLineOf(pos.line, exactLines(this.lines));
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
  }

  private release(): void {
    if (!this.dragging) return;
    this.dragging = false;
    this.stopEdgeScroll();
    if (this.dragged && this.selection && this.mode === 'normal') {
      this.copySelection();
    } else {
      this.clearSelection(); // a plain click: clear, copy nothing
      this.paint();
    }
  }

  /**
   * Switch modes. Any mode other than normal ends a drag in progress: the auto-scroll stops, the
   * selection is cleared and nothing is copied (the release that follows finds no drag).
   */
  private setMode(mode: Mode): void {
    if (mode !== 'normal' && this.dragging) this.clearSelection();
    this.mode = mode;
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
      if (this.closed || !this.dragging || this.mode !== 'normal') return this.stopEdgeScroll();
      const was = this.top;
      this.setTop(this.top + dir);
      if (this.top === was) return;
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
    this.copy(selectionText(this.lines, this.selection, MARGIN));
  }

  /**
   * `c`: copy the whole file, as it is on disk (the markdown source, not the rendered text). A
   * notice (a binary, a large file not yet shown) has no text to copy.
   */
  private copyAll(): void {
    if (!this.source) return this.notify('nothing to copy');
    this.copy(this.source, 'the whole file, ');
  }

  /** Put `text` on the clipboard (OSC 52, plus a clipboard tool) and say how much. */
  private copy(text: string, what = ''): void {
    if (text) {
      this.screen.write(osc52(text));
      void copyWithTool(text).then(problem => { if (problem) this.notify(`${copiedMessage(text)} by OSC 52 only: ${problem}`, 4000); });
    }
    this.notify(text && what ? `copied ${what}${copiedMessage(text).replace(/^copied /, '')}` : copiedMessage(text));
  }

  // ---- search ----

  /** Pasted text goes into the search prompt (its first line) and nowhere else: it is never keystrokes. */
  private onPaste(text: string): void {
    const line = sanitise(text.split('\n')[0]!.replace(/\t/g, ' '));
    if (this.mode === 'finder' && this.finder) {
      this.finder.setQuery(this.finder.query + line);
      return this.paint();
    }
    if (this.mode === 'command' && !this.commandRun) {
      this.commandMatches = [];
      this.commandText += line;
      return this.paint();
    }
    if (this.mode !== 'search') return;
    this.prompt += line;
    if (this.searchTarget === 'grep') this.scheduleGrep();
    this.paint();
  }

  private searchKey(key: Key & { kind: 'key' }): void {
    const grep = this.searchTarget === 'grep';
    // Esc closes the prompt: in a content search the files found so far stay listed (Esc again ends it).
    if (key.name === 'escape') { this.cancelGrepTimer(); this.mode = 'normal'; return this.paint(); }
    if (key.name === 'enter') {
      this.mode = 'normal';
      const q = this.prompt;
      if (grep) return this.submitGrep(q);
      if (!q) { this.clearSearch(); return this.paint(); }
      this.setMatches(q, true);
      if (!this.search!.matches.length) {
        this.clearSearch();
        return this.notify(matchStatus(q, 0, 0));
      }
      return this.reveal();
    }
    if (key.name === 'backspace') {
      this.prompt = [...this.prompt].slice(0, -1).join('');
      if (grep) this.scheduleGrep();
      return this.paint();
    }
    if (key.ctrl) {
      if (key.name === 'u') {
        this.prompt = '';
        if (grep) this.scheduleGrep();
        this.paint();
      }
      return;
    }
    if (key.alt || key.name.length !== 1) return;
    this.prompt += key.name;
    if (grep) this.scheduleGrep();
    this.paint();
  }

  /** Enter on the content search prompt: search now, however short the text; nothing typed ends the search. */
  private submitGrep(text: string): void {
    this.cancelGrepTimer();
    if (!text) {
      if (this.explorer!.grepQuery !== null) return this.endGrep();
      return this.paint();
    }
    void this.runGrep(text);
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
    // A partly typed number is kept only while the labels keep their width.
    if (labelWidth(matches.length) !== labelWidth(this.search?.matches.length ?? 0) || this.numberTyped.length >= labelWidth(matches.length)) {
      this.numberTyped = '';
    }
    this.search = { query, matches, byLine, current };
  }

  private clearSearch(): void {
    this.search = null;
    this.numberTyped = '';
  }

  /** A digit in normal mode: type a search-result number; the jump happens on its last digit. */
  private numberKey(d: string): void {
    const s = this.search;
    if (!s || !s.matches.length) return;
    const r = feedDigit(this.numberTyped, d, s.matches.length);
    switch (r.kind) {
      case 'ignored': this.numberTyped = ''; return this.notify('use n / N to step');
      case 'pending': this.numberTyped = r.typed; return this.paint();
      case 'missing': this.numberTyped = ''; return this.notify(missingMessage(r.typed, s.matches.length));
      case 'jump': this.numberTyped = ''; s.current = r.index; return this.reveal();
    }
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
    this.revealLine(m.line);
    const line = this.lines[m.line]!;
    if (!this.wrap && line.scrollFrom !== undefined) {
      const from = line.scrollFrom;
      const off = this.offsetOf(line);
      const avail = scrollWidth(from, this.paneCols, MARGIN);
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
    this.setMode('outline');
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
    this.hintsFor = this.viewKey();
    this.setMode('hints');
    this.paint();
  }

  /** What the hint numbers depend on: the top row, the layout, and the sideways offsets. */
  private viewKey(): string {
    return `${this.top}|${this.layoutGen}|${this.wrap}|${[...this.hoff].join(';')}`;
  }

  /**
   * Hint mode only: if the view changed since the links were numbered (follow mode moved the top,
   * a re-layout, a sideways scroll), number the links now on screen, or close hint mode when there
   * are none. A partly typed number is dropped if the numbers changed. Called before every frame
   * and before a typed number is resolved, so a number never opens a link that is not on screen.
   */
  private syncHints(): void {
    if (this.mode !== 'hints') return;
    const key = this.viewKey();
    if (key === this.hintsFor) return;
    const was = this.hints.map(h => `${h.label}${h.url}`).join('\n');
    this.hints = this.hintsOnScreen();
    this.hintsFor = key;
    if (!this.hints.length) { this.mode = 'normal'; this.hintTyped = ''; return; }
    if (this.hints.map(h => `${h.label}${h.url}`).join('\n') !== was || this.hintTyped.length >= this.hints[0]!.label.length) this.hintTyped = '';
  }

  private hintsOnScreen(): Hint[] {
    return assignHints(this.lines, this.top, this.bodyHeight, (i, start) => this.cellVisible(this.lines[i]!, start));
  }

  private hintKey(key: Key & { kind: 'key' }): void {
    this.syncHints();
    if (this.mode !== 'hints') return this.paint();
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
    // Text from stdin has no folder of its own: its relative links resolve from the working folder.
    const docPath = this.path ?? (this.fromStdin ? resolvePath('stdin') : null);
    if (docPath === null) return;
    const t = resolveTarget(url, docPath);
    if (t.kind === 'anchor') {
      const hs = headings(this.lines);
      const h = hs[anchorIds(hs).indexOf(t.id.toLowerCase())];
      if (!h) return this.notify(`no heading for #${t.id}`);
      return this.scrollTo(h.line);
    }
    if (t.kind === 'refused') return this.notify(`not opened (${t.reason}): ${t.target}`, 4000);
    this.notify(`opening ${describeTarget(t.target)}`);
    openExternal(t.target).catch((err: Error) => this.notify(`could not open link: ${err.message}`));
  }

  // ---- no-wrap mode ----

  private toggleWrap(): void {
    this.wrap = !this.wrap;
    this.clearSelection();
    if (!this.guarded(() => this.relayout())) return;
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
      const o = rowOverflow(l, this.paneCols, MARGIN);
      this.blockOverflow.set(l.block, Math.max(o, this.blockOverflow.get(l.block) ?? 0));
    }
  }

  private offsetOf(line: Line): number {
    const max = this.blockOverflow.get(line.block) ?? 0;
    return Math.min(max, this.hoff.get(this.blockKey(line)) ?? 0);
  }

  private cellVisible(line: Line, col: number): boolean {
    if (this.wrap || line.scrollFrom === undefined || col < line.scrollFrom) return col < this.paneCols;
    const off = this.offsetOf(line);
    const avail = scrollWidth(line.scrollFrom, this.paneCols, MARGIN);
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

  notify(text: string | ((width: number) => string), ms = 2000, about: NoteAbout = 'file'): void {
    if (this.closed) return;
    this.message = { text, until: Date.now() + ms, about };
    if (this.messageTimer) clearTimeout(this.messageTimer);
    this.messageTimer = setTimeout(() => { this.message = null; this.paint(); }, ms);
    this.messageTimer.unref?.();
    this.paint();
  }

  paint(): void {
    // The suspended check comes before `pendingSequences()`, which marks images as sent.
    if (this.closed || !this.running || this.suspended) return;
    this.syncHints();
    const h = this.bodyHeight;
    const cols = this.paneCols;
    const body: string[] = [];
    for (let r = 0; r < h; r++) {
      const i = this.top + r;
      const line = this.lines[i];
      if (!line) break;
      // Layout never goes below 14 cells; a narrower pane would autowrap and shift every row.
      const row = this.row(line, i);
      body.push(line.width > cols ? truncateCells(row, cols) : row);
    }
    if (this.mode === 'outline') this.overlayOutline(body);
    // The help sits in the document's pane, leaving the explorer in view, unless it is too wide for it.
    const help = this.mode === 'help' ? this.helpRows() : null;
    const helpInPane = help !== null && this.helpWidth(help) + 2 <= this.paneCols;
    if (help && helpInPane) this.drawBox(body, help);
    const side = this.explorerCols;
    if (side) {
      // The explorer, its border, then the document's row (which starts with its own styles).
      const explorerFocused = this.focus === 'explorer';
      const rows = this.explorer!.render(side, this.explorerHeight, explorerFocused, this.path, this.changeCount());
      if (this.stripRows) rows.push(...this.metaStrip(side));
      const border = renderSegments([seg('│', explorerFocused ? theme.explorerBorder : theme.explorerBorderViewer)]);
      // Darker than the document, when the terminal said what its background is.
      const background = sidebarBackground(this.probe.result.bg);
      const sideRows = background ? rows.map(row => onBackground(row, background)) : rows;
      for (let r = 0; r < h; r++) body[r] = sideRows[r] + RESET + border + (body[r] ?? '');
    }
    if (help && !helpInPane) this.drawBox(body, help, this.screen.cols);
    if (this.mode === 'output') this.overlayOutput(body);
    if (this.mode === 'finder') this.overlayFinder(body);
    this.screen.frame(body, this.statusBar(), this.diagrams?.pendingSequences() ?? '');
  }

  /** The document's name in the status bar: browse mode names it from the folder down. */
  private shownName(): string {
    const root = this.explorer?.tree.root;
    if (this.fromStdin) return 'stdin';
    if (this.path === null) return `${basename(root ?? '')}/`;
    if (root) return relative(root, this.path);
    return basename(this.path);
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
    // Layering, bottom to top: match, current match, selection, then numbers, which sit in the
    // cells just before their match and never on one (a number inside the selection takes the
    // selected label style). Link-hint mode hides the numbers: one set at a time.
    let labels: { start: number; label: string }[] = [];
    let selected: [number, number] | null = null;
    if (s && this.mode !== 'hints') {
      const onLine = (s.byLine.get(i) ?? []).map(mi => ({ index: mi, start: s.matches[mi]!.start, end: s.matches[mi]!.end }));
      labels = placeLabels(onLine, s.matches.length, (a, b) => {
        for (let c = a; c < b; c++) if (!this.cellVisible(line, c)) return false;
        return true;
      });
      if (labels.length && this.selection) selected = lineRange(this.selection, i);
    }
    const scrolls = !this.wrap && line.scrollFrom !== undefined;
    const mark = this.marks?.rows.get(i);
    const current = this.marks?.targets[this.changeCurrent];
    const onCurrent = current !== undefined && i >= current.first && i <= current.last;
    // Under the selection and search marks, so those stay readable during the flash.
    if (onCurrent && line.width > 0) marks.unshift({ start: 0, end: line.width, style: currentChangeStyle(this.probe.result.bg) });
    if (this.flashTimer && this.flashMarks?.rows.get(i) === 'change' && line.width > 0) marks.unshift({ start: 0, end: line.width, style: theme.changeFlash });
    return renderRow(line, {
      gutter: mark ? { glyph: markGlyph(mark), style: gutterStyle(mark, onCurrent) } : null,
      marks,
      hints,
      hintStyle: theme.hint,
      labels,
      labelStyle: theme.matchLabel,
      labelSelectedStyle: theme.matchLabelSelected,
      selected,
      ...(scrolls ? { hscroll: { offset: this.offsetOf(line), cols: this.paneCols, margin: MARGIN, markStyle: theme.scrollMark } } : {}),
    });
  }

  /** The help's rows: each group's heading, then its keys, the key column as wide as the widest key. */
  private helpRows(): Segment[][] {
    const groups = this.explorer ? [EXPLORER_HELP, ...HELP] : HELP;
    const keyW = Math.max(...groups.flatMap(g => g.keys.map(([k]) => textWidth(k))));
    const rows: Segment[][] = [];
    for (const group of groups) {
      rows.push([seg(` ${group.title}`, theme.helpHeading)]);
      for (const [k, d] of group.keys) {
        const pad = ' '.repeat(keyW - textWidth(k));
        rows.push([seg(`  ${k}${pad}   ${d}  `, theme.helpBox)]);
      }
    }
    return rows;
  }

  /** The widest of the help's rows, in cells. */
  private helpWidth(rows: Segment[][]): number {
    return Math.max(...rows.map(r => r.reduce((w, s) => w + textWidth(s.text), 0)));
  }

  /** The output of a `!` command, over the whole window: its last lines when they do not all fit. */
  private overlayOutput(body: string[]): void {
    const { title, lines } = this.output!;
    const room = Math.max(1, this.bodyHeight - 3); // the frame and the title take three rows
    const shown = lines.length > room ? lines.slice(lines.length - room + 1) : lines;
    const rows: Segment[][] = [[seg(` ${title} `, theme.statusKey)]];
    if (shown.length < lines.length) rows.push([seg(` … ${lines.length - shown.length} earlier lines`, theme.helpBox)]);
    for (const line of shown) rows.push([seg(` ${line} `, PLAIN)]);
    this.drawBox(body, rows, this.screen.cols);
  }

  /** The find-a-file box, over the whole window: long paths need the width. */
  private overlayFinder(body: string[]): void {
    const finder = this.finder!;
    const inner = Math.min(this.screen.cols - 2, 100);
    const visible = this.finderRows();
    finder.keepVisible(visible);
    const line = (text: string, style = theme.helpBox): Segment[] => {
      const fitted = fitText(text, inner);
      return [seg(fitted + ' '.repeat(Math.max(0, inner - textWidth(fitted))), style)];
    };
    const list = finder.list;
    const folders = finder.kind === 'folder';
    const noun = folders ? 'folders' : 'files';
    let count = `listing ${noun}…`;
    if (finder.error) count = 'failed';
    else if (list) {
      // The limit counts files: a cut-short list may leave folders out, not stop at a folder count.
      let limit = '';
      if (list.partial) limit = folders ? ', some left out' : `, stopped at ${list.paths.length.toLocaleString('en')}`;
      count = `${finder.matches.length.toLocaleString('en')} of ${list.paths.length.toLocaleString('en')} ${noun}${limit}`;
    }
    // The query is typed text: nothing in it reaches the terminal raw. The plain cell is the cursor.
    // Keep the end of a long query (where the typing happens) on screen, as the search prompt does.
    const label = folders ? ' cd: ' : ' find: ';
    const prompt = `${label}${fitTail(oneLine(finder.query), Math.max(1, inner - textWidth(label) - 1 - 1 - textWidth(count) - 2))}`;
    const gap = Math.max(1, inner - textWidth(prompt) - 1 - textWidth(count) - 1);
    const rows: Segment[][] = [[seg(prompt, theme.helpBox), seg(' ', PLAIN), seg(' '.repeat(gap) + count + ' ', theme.helpBox)]];
    for (let k = 0; k < visible; k++) {
      if (k === 0 && finder.error) { rows.push(line(` ${oneLine(finder.error)}`)); continue; }
      const m = finder.matches[finder.scroll + k];
      if (!list || m === undefined) { rows.push(line('')); continue; }
      const style = finder.scroll + k === finder.sel ? theme.outlineSelected : theme.helpBox;
      rows.push(line(` ${oneLine(list.paths[m]!)}`, style));
    }
    rows.push(line(folders ? ' ↑/↓ move  Enter browse it  Esc close' : ' ↑/↓ move  Enter open  Esc close'));
    this.drawBox(body, rows, this.screen.cols);
  }

  private overlayOutline(body: string[]): void {
    const o = this.outline!;
    const cols = this.paneCols;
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

  /** Draw a framed box of pre-styled rows in the middle of the body (the document's pane, or `cols` from the left edge). */
  private drawBox(body: string[], rows: Segment[][], cols = this.paneCols): void {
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
      const label = this.searchTarget === 'grep' ? 'grep: ' : '/';
      const text = label + fitTail(this.prompt, cols - label.length - 1);
      const segs = [seg(text, theme.statusKey), seg(' ', PLAIN), seg(' '.repeat(Math.max(0, cols - textWidth(text) - 1)), theme.statusBar)];
      return truncateCells(renderSegments(segs), cols);
    }
    if (this.mode === 'command') {
      // While it runs, the command and how to stop it; while typing, the plain cell is the cursor.
      const running = this.commandRun !== null;
      const text = running ? `$ ${fitText(oneLine(this.commandText), cols - 25)}` : '$ ' + fitTail(oneLine(this.commandText), cols - 3);
      const matches = this.commandMatches.map(oneLine).join('  ');
      const hint = running ? '  running, Esc stops' : matches ? `  ${fitText(matches, Math.max(0, cols - textWidth(text) - 3))}` : '';
      const segs = [seg(text, theme.statusKey), seg(running ? '' : ' ', PLAIN), seg(hint, theme.statusBar)];
      const used = textWidth(text) + (running ? 0 : 1) + textWidth(hint);
      segs.push(seg(' '.repeat(Math.max(0, cols - used)), theme.statusBar));
      return truncateCells(renderSegments(segs), cols);
    }
    const pct = this.maxTop === 0 ? 100 : Math.round((this.top / this.maxTop) * 100);
    // A file name may contain anything, ESC included. Browse mode names it from the folder down.
    const name = ` ${oneLine(this.shownName())} `;
    const follow = this.follow === 'on' ? ' FOLLOW ' : this.follow === 'paused' ? ' follow paused ' : '';
    const jump = this.jump ? ' JUMP ' : '';
    const nowrap = this.wrap ? '' : ' NOWRAP ';
    const s = this.search;
    const tooMany = s ? numberingStatus(s.matches.length) : '';
    const found = s ? ` /${fitText(s.query, 20)} ${s.matches.length ? matchStatus(s.query, s.matches.length, s.current) : 'no matches'}${tooMany ? `, ${tooMany}` : ''} ` : '';
    const right = ` ${pct}%  ?:help  q:quit `;
    const fixed = textWidth(name) + textWidth(follow) + textWidth(jump) + textWidth(nowrap) + textWidth(found) + textWidth(right);
    const live = this.message && this.message.until > Date.now() ? this.message.text : '';
    let msgText = typeof live === 'function' ? live(Math.max(0, cols - fixed - 2)) : live;
    if (this.mode === 'hints') msgText = hintPrompt(hintCount(this.hints), this.hintTyped);
    else if (this.numberTyped && this.search) msgText = typingPrompt(this.numberTyped, this.search.matches.length);
    // Messages quote link targets and anchors from the document: nothing in them may reach the terminal raw.
    msgText = oneLine(msgText);
    const msg = msgText ? ` ${msgText} ` : '';
    const left: Segment[] = [seg(name, theme.statusKey), seg(follow, theme.statusKey), seg(jump, theme.statusKey), seg(nowrap, theme.statusKey), seg(found, theme.statusKey), seg(msg, theme.statusBar)];
    const used = fixed + textWidth(msg);
    const gap = Math.max(0, cols - used);
    const segs = [...left, seg(' '.repeat(gap), theme.statusBar), seg(right, theme.statusBar)];
    // Never exceed the width, or the terminal scrolls. Cut by cells, never inside a character.
    if (used > cols) return truncateCells(renderSegments([...left, seg(right, theme.statusBar)]), cols);
    return renderSegments(segs);
  }
}
