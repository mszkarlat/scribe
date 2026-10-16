// Mouse selection held in document coordinates (line index, cell column), and its text.
import type { Line } from '../layout/index.js';
import { parseCells, sliceParsed, type Cell } from '../style/cells.js';
import { graphemes } from '../style/text.js';

export interface Pos { line: number; col: number }
export interface Selection { anchor: Pos; head: Pos }

const PLACEHOLDER = '\u{10EEEE}';

/** Kitty image placeholder rows have no readable text: never copied, searched or highlighted. */
export function isPlaceholderRow(line: Line): boolean {
  return line.kind === 'diagram' && line.text.includes(PLACEHOLDER);
}

/** Start and end of a selection in reading order. */
export function ordered(sel: Selection): [Pos, Pos] {
  const { anchor: a, head: b } = sel;
  return a.line < b.line || (a.line === b.line && a.col <= b.col) ? [a, b] : [b, a];
}

/** The selected cells [start, end) of line `i`, or null. Both end points are inclusive cells. */
export function lineRange(sel: Selection, i: number): [number, number] | null {
  const [a, b] = ordered(sel);
  if (i < a.line || i > b.line) return null;
  const start = i === a.line ? a.col : 0;
  const end = i === b.line ? b.col + 1 : Number.MAX_SAFE_INTEGER;
  return end > start ? [start, end] : null;
}

/** The text of cells [start, end), widened outwards so a wide character the range touches is whole. */
function graphemeText(cells: readonly Cell[], start: number, end: number): string {
  let s = start;
  let e = end;
  while (s > 0 && cells[s]?.w === 0) s--;
  while (e < cells.length && cells[e]?.w === 0) e++;
  let out = '';
  for (const c of sliceParsed(cells, s, e)) if (c.w > 0) out += c.g;
  return out;
}

/**
 * The text of a selection: ANSI stripped, the left margin and trailing spaces removed. Inside framed
 * blocks only the code is taken (no `│`, `↳` or borders), and a soft-wrapped code line is re-joined,
 * so a selection inside a block pastes as code. Image placeholder rows are skipped.
 */
export function selectionText(lines: readonly Line[], sel: Selection, margin = 2): string {
  const [a, b] = ordered(sel);
  const parts: string[] = [];
  let prevCodeBlock: number | null = null;
  for (let i = Math.max(0, a.line); i <= Math.min(lines.length - 1, b.line); i++) {
    const line = lines[i]!;
    const r = lineRange(sel, i);
    if (!r || isPlaceholderRow(line)) { prevCodeBlock = null; continue; }
    const framed = line.kind === 'code' || line.kind === 'diagram';
    if (framed && !line.code) { prevCodeBlock = null; continue; } // frame border rows
    let text: string;
    const cells = parseCells(line.text);
    if (line.code) {
      const s = Math.max(r[0], line.code.start);
      const e = Math.min(r[1], line.code.end);
      text = e > s ? graphemeText(cells, s, e) : ''; // trimmed per logical line below
      if (line.code.cont && prevCodeBlock === line.block && parts.length) {
        parts[parts.length - 1] += text;
        continue;
      }
      prevCodeBlock = line.block;
    } else {
      prevCodeBlock = null;
      const s = Math.max(r[0], margin);
      const e = Math.min(r[1], line.width);
      text = e > s ? graphemeText(cells, s, e).trimEnd() : '';
    }
    parts.push(text);
  }
  return parts.map(p => p.trimEnd()).join('\n');
}

/** Characters as a reader counts them: grapheme clusters. */
export function countChars(text: string): number {
  return graphemes(text).length;
}

/** "copied 1 character", "copied 42 characters", or "nothing to copy". */
export function copiedMessage(text: string): string {
  const n = countChars(text);
  if (n === 0) return 'nothing to copy';
  return `copied ${n} character${n === 1 ? '' : 's'}`;
}

const NOT_WORD = /^[\s─-╿▌↳]$/u;

/** The word under cell `col`: [start, end) cells, or null on a space or frame character. */
export function wordAt(text: string, col: number): [number, number] | null {
  const cells = parseCells(text);
  let c = col;
  while (c > 0 && cells[c]?.w === 0) c--;
  const at = cells[c];
  if (!at || NOT_WORD.test(at.g)) return null;
  let s = c;
  while (s > 0) {
    let p = s - 1;
    while (p > 0 && cells[p]!.w === 0) p--;
    if (NOT_WORD.test(cells[p]!.g)) break;
    s = p;
  }
  let e = c + at.w;
  while (e < cells.length && cells[e]!.w > 0 && !NOT_WORD.test(cells[e]!.g)) e += cells[e]!.w;
  return [s, e];
}
