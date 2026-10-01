// Cell-accurate edits of pre-rendered ANSI lines: restyle a cell range, cut a cell range, overwrite
// cells. Used for the selection overlay, search highlights, link hints and horizontal clipping.
//
// A line is parsed into one entry per terminal column. A wide character fills its first column;
// the second holds a filler, so column arithmetic stays simple. Each column remembers the SGR state
// that was active when it was drawn, and an optional overlay SGR applied on top of it.
import { graphemes, sgr, type Style } from './text.js';

export interface Cell {
  /** The grapheme, '' for the filler half of a wide character. */
  g: string;
  /** 2 for a wide character's first column, 1 for a normal one, 0 for a filler. */
  w: number;
  /** SGR sequences active when the cell was drawn ('' for plain). */
  sgr: string;
  /** Extra SGR applied on top (overlays). */
  over: string;
}

const RESET = '\x1b[0m';
// eslint-disable-next-line no-control-regex
const ESCAPE = /\x1b\[([0-9;?]*)([A-Za-z])/g;

export function parseCells(text: string): Cell[] {
  const cells: Cell[] = [];
  let active = '';
  let last = 0;
  const pushText = (s: string) => {
    for (const { g, w } of graphemes(s)) {
      if (w <= 0) {
        // A zero-width cluster on its own (rare): attach it to the previous cell.
        const prev = cells[cells.length - 1];
        if (prev) prev.g += g;
        continue;
      }
      cells.push({ g, w, sgr: active, over: '' });
      for (let i = 1; i < w; i++) cells.push({ g: '', w: 0, sgr: active, over: '' });
    }
  };
  for (const m of text.matchAll(ESCAPE)) {
    pushText(text.slice(last, m.index));
    last = m.index + m[0].length;
    if (m[2] !== 'm') continue; // only SGR carries state
    const params = m[1] ?? '';
    if (params === '' || params === '0') active = '';
    else active += m[0];
  }
  pushText(text.slice(last));
  return cells;
}

export function renderCells(cells: readonly Cell[]): string {
  let out = '';
  let key = '';
  for (const c of cells) {
    if (c.w === 0) continue;
    const k = c.sgr + c.over;
    if (k !== key) {
      if (key) out += RESET;
      out += k;
      key = k;
    }
    out += c.g;
  }
  if (key) out += RESET;
  return out;
}

/** Widen [start, end) so it never splits a wide character. */
function snap(cells: readonly Cell[], start: number, end: number): [number, number] {
  let s = Math.max(0, start);
  let e = Math.min(cells.length, end);
  while (s > 0 && cells[s]?.w === 0) s--;
  while (e < cells.length && cells[e]?.w === 0) e++;
  return [s, e];
}

/** Apply an overlay style to cells [start, end) of a parsed line (in place). */
export function overlayCells(cells: Cell[], start: number, end: number, style: Style): void {
  const [s, e] = snap(cells, start, end);
  const seq = sgr(style);
  for (let i = s; i < e; i++) cells[i]!.over = seq;
}

/** Overwrite cells from `start` with `text` (narrow characters only) in `style`. */
export function writeCells(cells: Cell[], start: number, text: string, style: Style): void {
  const seq = sgr(style);
  const chars = [...text];
  // Clear any wide character the write would split.
  const [s, e] = snap(cells, start, start + chars.length);
  for (let i = s; i < e; i++) {
    const c = cells[i]!;
    if (c.w !== 1) { c.g = ' '; c.w = 1; }
  }
  chars.forEach((ch, i) => {
    const c = cells[start + i];
    if (c) { c.g = ch; c.w = 1; c.over = seq; }
  });
}

/**
 * Cut cells [start, end). A wide character split by either edge becomes a space in its style, so the
 * result is exactly `end - start` cells wide (or less if the line is shorter).
 */
export function sliceParsed(cells: readonly Cell[], start: number, end: number): Cell[] {
  const s = Math.max(0, start);
  const e = Math.min(cells.length, end);
  const out: Cell[] = [];
  for (let i = s; i < e; i++) {
    const c = cells[i]!;
    if (c.w === 0 && i === s) out.push({ ...c, g: ' ', w: 1 });
    else if (c.w === 2 && i + 1 >= e) out.push({ ...c, g: ' ', w: 1 });
    else out.push(c);
  }
  return out;
}

/** Restyle the cells [start, end) of an ANSI string; existing styles stay underneath. */
export function styleCells(text: string, start: number, end: number, style: Style): string {
  if (end <= start) return text;
  const cells = parseCells(text);
  overlayCells(cells, start, end, style);
  return renderCells(cells);
}

/** The cells [start, end) of an ANSI string, styles kept, wide characters never split. */
export function sliceCells(text: string, start: number, end: number): string {
  return renderCells(sliceParsed(parseCells(text), start, end));
}

/** The plain text of cells [start, end) (no ANSI). */
export function cellText(text: string, start: number, end: number): string {
  let out = '';
  for (const c of sliceParsed(parseCells(text), start, end)) if (c.w > 0) out += c.g;
  return out;
}

/** Cut an ANSI string to at most `width` cells. */
export function truncateCells(text: string, width: number): string {
  return sliceCells(text, 0, width);
}
