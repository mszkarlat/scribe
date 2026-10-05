// One body row of the frame: a pre-rendered line plus overlays (search matches, selection, link
// hints, search-result numbers, a change marker in the first margin cell) and, in no-wrap mode,
// horizontal clipping with "content continues" marks.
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
  /**
   * Search-result numbers, written after the marks at `start` (the caller places them in the cells
   * just before their match, so the match stays readable). A label cell inside
   * `selected` uses `labelSelectedStyle`, so selected text never looks unselected under a label.
   */
  labels?: readonly { start: number; label: string }[];
  labelStyle?: Style;
  labelSelectedStyle?: Style;
  selected?: readonly [number, number] | null;
  /**
   * A change marker drawn in column 0 (the first margin cell, always blank in the layout). It is
   * written after the marks and before hints and search numbers, so a number that reaches into
   * the margin covers it. Also drawn on image placeholder rows, whose margin holds no image cells.
   */
  gutter?: { glyph: string; style: Style } | null;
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

/** The marker in place of the first cell, which the layout always leaves as a plain space. */
function withGutter(text: string, g: { glyph: string; style: Style }): string {
  const cell = `${sgr(g.style)}${g.glyph}\x1b[0m`;
  if (text === '') return cell;
  if (text.startsWith(' ')) return cell + text.slice(1);
  const cells = parseCells(text);
  writeCells(cells, 0, g.glyph, g.style);
  return renderCells(cells);
}

export function renderRow(line: Line, o: RowOptions = {}): string {
  const scroll = line.scrollFrom !== undefined && o.hscroll ? o.hscroll : null;
  const marks = o.marks ?? [];
  const hints = o.hints ?? [];
  const labels = o.labels ?? [];
  const gutter = o.gutter ?? null;
  // Image placeholder rows: any overlay would break the colour that carries the image id.
  if (isPlaceholderRow(line)) return gutter ? withGutter(line.text, gutter) : line.text;
  if (!scroll && !marks.length && !hints.length && !labels.length) return gutter ? withGutter(line.text, gutter) : line.text;
  const cells = parseCells(line.text);
  for (const m of marks) overlayCells(cells, m.start, m.end, m.style);
  if (gutter) {
    if (!cells.length) cells.push({ g: ' ', w: 1, sgr: '', over: '' });
    writeCells(cells, 0, gutter.glyph, gutter.style);
  }
  for (const h of hints) writeCells(cells, h.start, h.label, o.hintStyle ?? { inverse: true });
  const sel = o.selected;
  for (const l of labels) {
    [...l.label].forEach((ch, k) => {
      const col = l.start + k;
      const inSel = !!sel && col >= sel[0] && col < sel[1];
      writeCells(cells, col, ch, inSel ? (o.labelSelectedStyle ?? { inverse: true }) : (o.labelStyle ?? { inverse: true }));
    });
  }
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
