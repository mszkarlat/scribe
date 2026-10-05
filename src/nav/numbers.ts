// Numbered search results: every match carries its document-order number, drawn in the cells just
// before the match (the match itself stays fully readable), and typing that number jumps to it. Pure pieces: label width, placement on one line,
// digit input, and the wording of the status messages.

/** More matches than this get no numbers: four-key labels would be slower than `n` and noisier. */
export const MAX_NUMBERED = 999;

/** Digits per label for `count` matches: 1 up to 9, 2 up to 99, 3 up to 999; 0 when unnumbered. */
export function labelWidth(count: number): number {
  if (count <= 0 || count > MAX_NUMBERED) return 0;
  return String(count).length;
}

/** The label of match `index` (0-based) among `count`: zero-padded to the common width. */
export function matchLabel(index: number, count: number): string {
  return String(index + 1).padStart(labelWidth(count), '0');
}

/** One match on a line: its document-order index and its cell range. */
export interface LineMatch { index: number; start: number; end: number }
export interface Placed { index: number; start: number; label: string }

/**
 * Which labels to draw on one line. A label ends where its match starts: it takes the cells just
 * left of the match (usually the space before the word; a wider label also covers the tail of the
 * preceding text, or the left margin for a match at the start of the content). The match itself is
 * never covered. A label is skipped (its number stays valid to type) when:
 * - it would start left of column 0;
 * - any of its cells would be off screen (`visible`, for no-wrap clipping: a half-shown number
 *   would read as a different one);
 * - it would cover any cell of any match on the line, or a label already placed. Matches are walked
 *   in document order, so the earlier match wins a conflict (with adjacent matches, the second
 *   match's label would sit on the first match, so it is skipped).
 */
export function placeLabels(matches: readonly LineMatch[], count: number,
  visible: (start: number, end: number) => boolean = () => true): Placed[] {
  const w = labelWidth(count);
  if (w === 0) return [];
  const out: Placed[] = [];
  const sorted = [...matches].sort((a, b) => a.index - b.index);
  for (const m of sorted) {
    const s = m.start - w;
    const e = m.start;
    if (s < 0) continue;
    if (!visible(s, e)) continue;
    const hitsMatch = matches.some(o => o.start < e && s < o.end);
    const hitsLabel = out.some(p => p.start < e && s < p.start + w);
    if (hitsMatch || hitsLabel) continue;
    out.push({ index: m.index, start: s, label: matchLabel(m.index, count) });
  }
  return out;
}

export type DigitResult =
  | { kind: 'pending'; typed: string }
  | { kind: 'jump'; index: number }
  | { kind: 'missing'; typed: string }
  | { kind: 'ignored' };

/**
 * Feed one digit to a partly typed label. The number is complete when it has the label width:
 * no Enter, no timeout. `ignored` when nothing is numbered (0 or too many matches).
 */
export function feedDigit(typed: string, digit: string, count: number): DigitResult {
  const w = labelWidth(count);
  if (w === 0 || !/^[0-9]$/.test(digit)) return { kind: 'ignored' };
  const next = typed.length >= w ? digit : typed + digit;
  if (next.length < w) return { kind: 'pending', typed: next };
  const n = Number(next);
  if (n < 1 || n > count) return { kind: 'missing', typed: next };
  return { kind: 'jump', index: n - 1 };
}

/** 2431 → "2,431", independent of the locale. */
export function groupThousands(n: number): string {
  return String(n).replace(/\B(?=(\d{3})+(?!\d))/g, ',');
}

/** "" while numbers are shown; the reason when there are too many. */
export function numberingStatus(count: number): string {
  return count > MAX_NUMBERED ? `${groupThousands(count)} matches, too many to number` : '';
}

/** A complete number with no such match. */
export function missingMessage(typed: string, count: number): string {
  return count === 1 ? `no match ${typed}, there is only 1` : `no match ${typed}, there are ${groupThousands(count)}`;
}

/** Status while a label is partly typed. */
export function typingPrompt(typed: string, count: number): string {
  const w = labelWidth(count);
  return `go to match ${typed}${'_'.repeat(Math.max(0, w - typed.length))}  Esc cancels the number`;
}
