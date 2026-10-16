// The reading anchor: what is at the top of the screen, precisely enough to put the same content
// back at the top after a re-layout (resize, file change, `w`, a diagram arriving, the highlight
// pass) and across runs (the remembered position).
//
// - Code: the exact source line (`exactLines`, which editor.ts also uses), plus the row within that line's
//   soft-wrap continuation rows.
// - Any other block (paragraph, list item, table, diagram, heading): the block's first source line
//   plus the row offset inside the block. When the block's height changed (a resize re-wraps a
//   paragraph), the offset is scaled proportionally and clamped to the new height.
import type { Line } from '../layout/index.js';

export interface Anchor {
  /** Exact source line (1-based) of the first row at or below the top that has one. */
  line: number;
  /** Offset of that row inside its group: the block's rows, or one code line's wrapped rows. */
  row: number;
  /** How many rows the group had. */
  rows: number;
  /** Rows without a source (blank separators) between the top and that row. */
  lead?: number;
}

/**
 * The exact source line of every row, in one pass: code rows count logical code lines within their
 * block (soft-wrap continuations count as their line), the top border maps to the opening fence
 * and the bottom border to the closing one, and every other row to its block's first line (a
 * wrapped paragraph or table row does not record which source line each screen row came from).
 * Null for rows with no source (blank separators, the footnote rule).
 */
export function exactLines(lines: readonly Line[]): (number | null)[] {
  const out: (number | null)[] = new Array(lines.length).fill(null);
  let i = 0;
  while (i < lines.length) {
    const l = lines[i]!;
    let last = i;
    while (last + 1 < lines.length && lines[last + 1]!.block === l.block) last++;
    for (let k = i; k <= last; k++) {
      const s = lines[k]!.source;
      if (!s) continue;
      if (lines[k]!.kind !== 'code') { out[k] = s[0]; continue; }
      // A code block: count its logical lines once, then number the rows.
      let total = 0;
      for (let q = i; q <= last; q++) if (lines[q]!.code && !lines[q]!.code!.cont) total++;
      const [start, end] = s;
      const offset = end - start + 1 - total >= 1 ? 1 : 0;
      let before = 0;
      for (let q = i; q <= last; q++) {
        const row = lines[q]!;
        if (!row.source) continue;
        if (row.code && !row.code.cont) before++;
        out[q] = row.code ? Math.min(end, start + offset + Math.max(0, before - 1)) : q === i ? start : end;
      }
      break;
    }
    i = last + 1;
  }
  return out;
}

/** Rows [first, last] of the group row `i` belongs to (see `Anchor.row`). */
function groupOf(lines: readonly Line[], i: number): [number, number] {
  const l = lines[i]!;
  let first = i;
  let last = i;
  if (l.kind === 'code') {
    if (!l.code) return [i, i]; // a frame border
    while (first > 0 && lines[first]!.code?.cont && lines[first - 1]!.block === l.block) first--;
    while (last + 1 < lines.length && lines[last + 1]!.block === l.block && lines[last + 1]!.code?.cont) last++;
    return [first, last];
  }
  while (first > 0 && lines[first - 1]!.block === l.block) first--;
  while (last + 1 < lines.length && lines[last + 1]!.block === l.block) last++;
  return [first, last];
}

/** The anchor for a screen whose top row is `top`; null when no row from there on has a source. */
export function anchorAt(lines: readonly Line[], top: number): Anchor | null {
  const exact = exactLines(lines);
  for (let i = Math.max(0, top); i < lines.length; i++) {
    const line = exact[i];
    if (line === null || line === undefined) continue;
    const [first, last] = groupOf(lines, i);
    return { line, row: i - first, rows: last - first + 1, lead: i - Math.max(0, top) };
  }
  return null;
}

/**
 * The top row that puts `a` back at the top of `lines` (not clamped to the last screen; the
 * caller does that). Falls back to the first row at or after the anchored line when that exact
 * line is gone, and to the last row when the anchor is past the end.
 */
export function topFor(lines: readonly Line[], a: Anchor): number {
  const exact = exactLines(lines);
  const at = exact.indexOf(a.line);
  if (at >= 0) {
    const [first, last] = groupOf(lines, at);
    const rows = last - first + 1;
    const offset = rows === a.rows ? a.row : Math.round((a.row * rows) / Math.max(1, a.rows));
    return Math.max(0, first + Math.min(rows - 1, Math.max(0, offset)) - (a.lead ?? 0));
  }
  for (let i = 0; i < lines.length; i++) {
    const e = exact[i];
    if (e === null || e === undefined) continue;
    const s = lines[i]!.source!;
    if (e >= a.line || (lines[i]!.kind !== 'code' && s[0] <= a.line && a.line <= s[1])) return i;
  }
  return Math.max(0, lines.length - 1);
}
