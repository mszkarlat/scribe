// One body row of the frame: a pre-rendered line plus overlays (search matches, selection, link
// hints) and, in no-wrap mode, horizontal clipping with "content continues" marks.
import type { Line } from '../layout/index.js';
import { overlayCells, parseCells, renderCells, sliceParsed, writeCells, type Cell } from '../style/cells.js';
import { sgr, type Style } from '../style/text.js';
import { isPlaceholderRow } from './select.js';

export interface Mark { start: number; end: number; style: Style }

export interface RowOptions {
  /** Restyled cell ranges, applied in order (later wins). Document columns. */
  marks?: readonly Mark[];
  /** Labels written over the start of a link. Document columns. */
  hints?: readonly { start: number; label: string }[];
  hintStyle?: Style;
  /** No-wrap mode: this row's block is scrolled `offset` cells; the pane is `cols` wide. */
  hscroll?: { offset: number; cols: number; margin: number; markStyle: Style };
}

/** Visible width of the scrolling part of a row. */
export function scrollWidth(from: number, cols: number, margin: number): number {
  return Math.max(0, cols - margin - from);
}

/** How far a row can scroll: its width past the visible area (0 if it fits). */
export function rowOverflow(line: Line, cols: number, margin: number): number {
  if (line.scrollFrom === undefined) return 0;
  return Math.max(0, line.width - line.scrollFrom - scrollWidth(line.scrollFrom, cols, margin));
}

export function renderRow(line: Line, o: RowOptions = {}): string {
  const scroll = line.scrollFrom !== undefined && o.hscroll ? o.hscroll : null;
  const marks = o.marks ?? [];
  const hints = o.hints ?? [];
  // Image placeholder rows: any overlay would break the colour that carries the image id.
  if (isPlaceholderRow(line)) return line.text;
  if (!scroll && !marks.length && !hints.length) return line.text;
  const cells = parseCells(line.text);
  for (const m of marks) overlayCells(cells, m.start, m.end, m.style);
  for (const h of hints) writeCells(cells, h.start, h.label, o.hintStyle ?? { inverse: true });
  if (!scroll) return renderCells(cells);

  const from = line.scrollFrom!;
  const avail = scrollWidth(from, scroll.cols, scroll.margin);
  const left = sliceParsed(cells, 0, Math.min(from, scroll.cols));
  const mid = sliceParsed(cells, from + scroll.offset, from + scroll.offset + avail);
  const out: Cell[] = [...left, ...mid];
  const mark = sgr(scroll.markStyle);
  const markCell = (g: string): Cell => ({ g, w: 1, sgr: '', over: mark });
  if (scroll.offset > 0 && cells.length > from && scroll.margin >= 1 && out.length >= scroll.margin) {
    out[scroll.margin - 1] = markCell('‹');
  }
  if (cells.length > from + scroll.offset + avail && avail > 0) {
    let w = 0; for (const c of out) w += c.w;
    while (w < from + avail) { out.push({ g: ' ', w: 1, sgr: '', over: '' }); w++; }
    if (w < scroll.cols) out.push(markCell('›'));
  }
  return renderCells(out);
}
