// Removed lines for `d`: the old lines each hunk deleted or replaced, laid out as red code rows and
// put back just above where they were, so a file shown whole as code reads as a diff against HEAD.
// Pure: rows in, rows out.
//
// Removed rows share the code block's id (so no-wrap mode scrolls them with their neighbours) and
// carry its `code` range (so search and copy treat them as code), but have no source line: line
// numbering (`exactLines`), the reading anchor and `e` skip them, and the current lines keep theirs.
import type { Line } from '../layout/index.js';
import { renderCode, type CodeRow } from '../layout/code.js';
import { renderSegments, seg, segmentsWidth } from '../style/text.js';
import { theme } from '../style/theme.js';
import { exactLines } from './anchor.js';
import type { ChangeMarks, MarkKind, Target } from './changes.js';
import type { Hunk } from './diff.js';

export interface RemovedOptions {
  /** The width the layout was given, margins included. */
  width: number;
  wrap: boolean;
  /** Cells each side, as the layout used. */
  margin: number;
}

export interface RemovedView {
  lines: Line[];
  /** Removed row → the current line it sat above (the last line for a deletion at the end): where `e` opens. */
  editAt: Map<number, number>;
  /** `-` on removed rows, `+` on added or modified ones; one target per hunk, removed rows included. */
  marks: ChangeMarks;
}

/**
 * `lines` is the layout of a file shown whole as code (one bare code block), `hunks` turn
 * `oldLines` into it. Each hunk's old lines go just above its new start: above their replacement,
 * or above the line after a pure deletion (after the last row for a deletion at the end).
 */
export function withRemoved(lines: readonly Line[], hunks: readonly Hunk[], oldLines: readonly string[], opts: RemovedOptions): RemovedView {
  const exact = exactLines(lines);
  const firstRow = new Map<number, number>();
  let lastSourced = -1;
  exact.forEach((line, i) => {
    if (line === null) return;
    if (!firstRow.has(line)) firstRow.set(line, i);
    lastSourced = i;
  });
  const end = lastSourced >= 0 ? lastSourced + 1 : lines.length;
  const lastLine = lastSourced >= 0 ? exact[lastSourced]! : 1;
  const codeRow = lines.find(l => l.kind === 'code' && l.code);
  const block = codeRow ? codeRow.block : 0;

  const out: Line[] = [];
  const editAt = new Map<number, number>();
  const removedRanges: { first: number; last: number }[] = [];
  let next = 0;
  for (const h of hunks) {
    const at = firstRow.get(h.newStart) ?? end;
    for (; next < at; next++) out.push(lines[next]!);
    const first = out.length;
    for (const old of oldLines.slice(h.oldStart - 1, h.oldStart - 1 + h.oldCount)) {
      for (const row of removedRows(old, block, opts)) {
        editAt.set(out.length, Math.min(h.newStart, lastLine));
        out.push(row);
      }
    }
    removedRanges.push({ first, last: out.length - 1 });
  }
  for (; next < lines.length; next++) out.push(lines[next]!);

  return { lines: out, editAt, marks: diffMarks(out, hunks, removedRanges) };
}

/** One old line as red code rows: wrapped like the code around it, without syntax colours. */
function removedRows(old: string, block: number, opts: RemovedOptions): Line[] {
  const width = Math.max(10, opts.width - 2 * opts.margin);
  let rows: CodeRow[] = renderCode(old, null, width, undefined, opts.wrap, true);
  // An empty line renders no rows; it still needs one to show it was removed.
  if (!rows.length) rows = [{ segs: [], code: { start: 0, end: 0, cont: false } }];
  const pad = ' '.repeat(opts.margin);
  return rows.map(r => {
    // A continuation row starts with its `↳` marker, which keeps its own style.
    const segs = r.segs.map((s, k) => (r.code?.cont && k === 0 ? s : seg(s.text, theme.removedLine)));
    const total = segmentsWidth(segs);
    const width = segs.length ? opts.margin + total : 0;
    const line: Line = { text: segs.length ? pad + renderSegments(segs) : '', width, source: null, block, kind: 'code' };
    if (r.code) line.code = { start: opts.margin + r.code.start, end: Math.min(width, opts.margin + r.code.end), cont: r.code.cont };
    if (!opts.wrap) line.scrollFrom = opts.margin;
    return line;
  });
}

/** Marks and `{` / `}` targets over the spliced rows: each hunk's removed rows, then its new ones. */
function diffMarks(lines: readonly Line[], hunks: readonly Hunk[], removed: readonly { first: number; last: number }[]): ChangeMarks {
  const exact = exactLines(lines);
  const rowsOf = new Map<number, { first: number; last: number }>();
  exact.forEach((line, i) => {
    if (line === null) return;
    const r = rowsOf.get(line);
    if (r) r.last = i;
    else rowsOf.set(line, { first: i, last: i });
  });

  const rows = new Map<number, MarkKind>();
  const targets: Target[] = [];
  hunks.forEach((h, k) => {
    const t: Target = { first: Infinity, last: -Infinity };
    const gone = removed[k]!;
    for (let i = gone.first; i <= gone.last; i++) {
      rows.set(i, 'removed');
      t.first = Math.min(t.first, i);
      t.last = Math.max(t.last, i);
    }
    for (let line = h.newStart; line < h.newStart + h.newCount; line++) {
      const r = rowsOf.get(line);
      if (!r) continue;
      for (let i = r.first; i <= r.last; i++) rows.set(i, 'added');
      t.first = Math.min(t.first, r.first);
      t.last = Math.max(t.last, r.last);
    }
    if (t.first !== Infinity) targets.push(t);
  });
  return { rows, targets };
}
