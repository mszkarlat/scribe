// The document's headings, from the line model, for the outline overlay and `[` / `]`.
import type { Line } from '../layout/index.js';

export interface Heading { line: number; level: number; text: string }

export function headings(lines: readonly Line[]): Heading[] {
  const out: Heading[] = [];
  lines.forEach((l, i) => { if (l.heading) out.push({ line: i, ...l.heading }); });
  return out;
}

/** The section the reader is in: the last heading at or above line `top`, or -1 before the first. */
export function currentHeading(hs: readonly Heading[], top: number): number {
  let cur = -1;
  for (let i = 0; i < hs.length && hs[i]!.line <= top; i++) cur = i;
  return cur;
}

/** The nearest heading above line `top` (strictly), or null. */
export function prevHeading(hs: readonly Heading[], top: number): Heading | null {
  for (let i = hs.length - 1; i >= 0; i--) if (hs[i]!.line < top) return hs[i]!;
  return null;
}

/** The nearest heading below line `top` (strictly), or null. */
export function nextHeading(hs: readonly Heading[], top: number): Heading | null {
  return hs.find(h => h.line > top) ?? null;
}

/** GitHub-style anchor slug: lower case, punctuation dropped, spaces to hyphens. */
export function slug(text: string): string {
  return text.toLowerCase().trim().replace(/[^\p{L}\p{N}\s_-]/gu, '').replace(/\s/g, '-');
}

/** The anchor id of each heading as GitHub makes them: the slug, with `-1`, `-2`… on repeats. */
export function anchorIds(hs: readonly Heading[]): string[] {
  const seen = new Map<string, number>();
  return hs.map(h => {
    const s = slug(h.text);
    const n = seen.get(s) ?? 0;
    seen.set(s, n + 1);
    return n ? `${s}-${n}` : s;
  });
}

/** "3 headings", "1 heading", "no headings". */
export function headingCount(n: number): string {
  return n === 0 ? 'no headings' : `${n} heading${n === 1 ? '' : 's'}`;
}
