// Change markers: which rendered rows a set of hunks touches, how to word an update in the status
// bar, and stepping between changes. Pure functions over `Line[]` and `Hunk[]`; the viewer holds
// the state and paints the markers in the first margin cell.
//
// Precision follows the line model (as `e` and the reading anchor do): a code row is matched by
// its exact source line; every other row (paragraph, list item, table, heading, quote, front
// matter, diagram image or listing) by its block's whole source range, so a change anywhere in a
// block marks all of its rows.
import type { Line } from '../layout/index.js';
import type { Hunk } from './diff.js';
import { exactLines } from './anchor.js';
import { groupThousands } from './numbers.js';

/**
 * - `change`: this row shows added or modified source lines.
 * - `above`: lines were deleted just above this row (or a change touched nothing that renders,
 *   such as blank lines or a link definition, just above it).
 * - `below`: the same, just below this row (only at the end of the document).
 * - `added`, `removed`: in `d` on a file shown as code (`removed.ts`), a new or modified line, and
 *   a line HEAD has that the file no longer does, its text shown.
 */
export type MarkKind = 'change' | 'above' | 'below' | 'added' | 'removed';

/** The rows of one hunk: first and last row index (document order). */
export interface Target { first: number; last: number }

export interface ChangeMarks {
  rows: Map<number, MarkKind>;
  /** One per distinct place, sorted by first row: what `{` / `}` and jump mode go to. */
  targets: Target[];
}

interface Row { i: number; s: number; e: number; code: boolean; block: number }

export function changeMarks(lines: readonly Line[], hunks: readonly Hunk[]): ChangeMarks {
  const rows = new Map<number, MarkKind>();
  const exact = exactLines(lines);
  // Sourced rows sorted by their start line (stable: document order within one start).
  const sorted: Row[] = [];
  lines.forEach((l, i) => {
    if (!l.source) return;
    const code = l.kind === 'code' && exact[i] != null;
    const s = code ? exact[i]! : l.source[0];
    const e = code ? exact[i]! : l.source[1];
    sorted.push({ i, s, e, code, block: l.block });
  });
  sorted.sort((p, q) => p.s - q.s || p.i - q.i);
  const firstAtOrAfter = (line: number): number => {
    let lo = 0;
    let hi = sorted.length;
    while (lo < hi) { const mid = (lo + hi) >> 1; if (sorted[mid]!.s < line) lo = mid + 1; else hi = mid; }
    return lo;
  };
  const targets: Target[] = [];
  const mark = (r: Row, kind: MarkKind, t: Target) => {
    if (kind === 'change' || !rows.has(r.i)) rows.set(r.i, kind);
    t.first = Math.min(t.first, r.i);
    t.last = Math.max(t.last, r.i);
  };

  for (const h of hunks) {
    const t: Target = { first: Infinity, last: -Infinity };
    if (h.newCount > 0) {
      const a = h.newStart;
      const b = h.newStart + h.newCount - 1;
      const k = firstAtOrAfter(a);
      // A block that starts above the hunk and reaches into it.
      for (let q = k - 1; q >= 0 && sorted[q]!.e >= a; q--) mark(sorted[q]!, 'change', t);
      for (let q = k; q < sorted.length && sorted[q]!.s <= b; q++) mark(sorted[q]!, 'change', t);
    }
    if (t.first === Infinity && sorted.length) {
      // Nothing rendered from these lines: mark the point where they were (or are).
      const p = h.newStart;
      const k = firstAtOrAfter(p);
      const before = sorted[k - 1];
      if (before && !before.code && before.e >= p) {
        // Inside a block (a line removed from a paragraph): the block changed.
        for (let q = k - 1; q >= 0 && sorted[q]!.block === before.block; q--) mark(sorted[q]!, 'change', t);
      } else if (k < sorted.length) {
        mark(sorted[k]!, 'above', t);
      } else {
        const last = sorted.reduce((m, r) => (r.i > m.i ? r : m), sorted[0]!);
        mark(last, 'below', t);
      }
    }
    if (t.first !== Infinity) targets.push(t);
  }
  // Two hunks in one block are one place to go to.
  targets.sort((p, q) => p.first - q.first || p.last - q.last);
  const out: Target[] = [];
  for (const t of targets) {
    const prev = out[out.length - 1];
    if (prev && t.first <= prev.last) prev.last = Math.max(prev.last, t.last);
    else out.push({ ...t });
  }
  return { rows, targets: out };
}

export interface ChangeSummary {
  /** New lines added or modified. */
  changed: number;
  /** Old lines removed without a replacement. */
  removed: number;
}

export function summarize(hunks: readonly Hunk[]): ChangeSummary {
  let changed = 0;
  let removed = 0;
  for (const h of hunks) {
    changed += h.newCount;
    removed += Math.max(0, h.oldCount - h.newCount);
  }
  return { changed, removed };
}

/**
 * "3 lines changed", "1 line changed, 2 removed", "2 lines removed"; '' for nothing. The short
 * form ("3 changed, 2 removed") drops the word "lines" for a narrow status bar.
 */
export function countText(s: ChangeSummary, short = false): string {
  const first = (n: number) => short ? groupThousands(n) : `${groupThousands(n)} ${n === 1 ? 'line' : 'lines'}`;
  if (s.changed && s.removed) return `${first(s.changed)} changed, ${groupThousands(s.removed)} removed`;
  if (s.changed) return `${first(s.changed)} changed`;
  if (s.removed) return `${first(s.removed)} removed`;
  return '';
}

export type Where = '' | 'above' | 'below' | 'above and below';

function visible(t: Target, top: number, height: number): boolean {
  return t.last >= top && t.first < top + height;
}

/** Where the changes are relative to the screen: '' when any of them is on screen. */
export function whereOf(targets: readonly Target[], top: number, height: number): Where {
  if (!targets.length || targets.some(t => visible(t, top, height))) return '';
  const above = targets.some(t => t.last < top);
  const below = targets.some(t => t.first >= top + height);
  return above && below ? 'above and below' : above ? 'above' : 'below';
}

export interface ChangeNote {
  /** What happened: "updated 12:03:07", "reloaded", or the editor outcome. */
  lead: string;
  /** The lead with the least important part dropped ("updated"); same as `lead` if none. */
  short: string;
  /** null: the content was identical. */
  summary: ChangeSummary | null;
  where: Where;
}

/**
 * The status message for a content change, fitted to `width` cells. Dropped first to last:
 * the time ("updated 12:03:07" → "updated"), the word "lines" and the removed count's wording
 * ("3 changed, 2 removed"), the counts ("updated, changes below"), then where; the lead is never
 * dropped, only cut as a last resort.
 */
export function changeStatus(n: ChangeNote, width: number): string {
  const tail = (counts: string) => (counts ? `, ${counts}${n.where ? ` ${n.where}` : ''}` : '');
  const candidates: string[] = [];
  if (!n.summary) {
    candidates.push(`${n.lead}, no changes`, `${n.short}, no changes`, n.short);
  } else {
    const full = countText(n.summary);
    const short = countText(n.summary, true);
    candidates.push(`${n.lead}${tail(full)}`, `${n.short}${tail(full)}`, `${n.short}${tail(short)}`);
    if (n.where && full) candidates.push(`${n.short}, changes ${n.where}`);
    candidates.push(n.short);
  }
  for (const c of candidates) if ([...c].length <= width) return c;
  return [...n.short].slice(0, Math.max(0, width)).join('');
}

/**
 * The change `{` / `}` goes to. With a current change on screen, the next or previous one;
 * otherwise the first one on screen or below (`}`), or the last one on screen or above (`{`).
 * Wraps around at either end.
 */
export function stepTarget(targets: readonly Target[], current: number, top: number, height: number, dir: 1 | -1): { index: number; wrapped: boolean } | null {
  const n = targets.length;
  if (!n) return null;
  const cur = targets[current];
  if (cur && visible(cur, top, height)) {
    const next = current + dir;
    return next < 0 ? { index: n - 1, wrapped: true } : next >= n ? { index: 0, wrapped: true } : { index: next, wrapped: false };
  }
  if (dir > 0) {
    const i = targets.findIndex(t => t.last >= top);
    return i < 0 ? { index: 0, wrapped: true } : { index: i, wrapped: false };
  }
  for (let i = n - 1; i >= 0; i--) if (targets[i]!.first < top + height) return { index: i, wrapped: false };
  return { index: n - 1, wrapped: true };
}

/** Why there is nothing for `{` / `}` to go to. */
export type NoMarks = 'unchanged' | 'cleared' | 'nothing-shown' | 'same-as-head';

export function noMarksMessage(why: NoMarks): string {
  switch (why) {
    case 'unchanged': return 'no changes since the file was opened';
    case 'cleared': return 'change marks cleared; the next change marks again';
    case 'nothing-shown': return 'the last change left nothing on screen to mark';
    case 'same-as-head': return 'no changes against HEAD';
  }
}

/** "change 2/5", plus where the step wrapped. */
export function stepMessage(index: number, count: number, wrapped: boolean, dir: 1 | -1): string {
  const base = `change ${index + 1}/${count}`;
  if (!wrapped || count < 2) return base;
  return `${base}, wrapped to the ${dir > 0 ? 'top' : 'bottom'}`;
}

/** Glyph for a marker in the first margin cell. */
export function markGlyph(kind: MarkKind): string {
  switch (kind) {
    case 'change': return '▎';
    case 'above': return '▔';
    case 'below': return '▁';
    case 'added': return '+';
    case 'removed': return '-';
  }
}

/** Green for what the file has, red for what it lost. */
export function markIsAddition(kind: MarkKind): boolean {
  return kind === 'change' || kind === 'added';
}
