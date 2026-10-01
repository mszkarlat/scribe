// Smart-case substring search over the visible text of the laid-out lines.
import type { Line } from '../layout/index.js';
import { parseCells } from '../style/cells.js';
import { isPlaceholderRow } from './select.js';

export interface Match { line: number; start: number; end: number }

/** Smart case: a query with an upper-case letter matches case-sensitively, otherwise it ignores case. */
export function isCaseSensitive(query: string): boolean {
  return /\p{Lu}/u.test(query);
}

/** Lower-case without changing the string's length, so indices still line up with the original. */
function fold(s: string): string {
  let out = '';
  for (const ch of s) {
    const lc = ch.toLowerCase();
    out += lc.length === ch.length ? lc : ch;
  }
  return out;
}

/** Every non-overlapping occurrence of `query`, as cell ranges, in document order. */
export function findMatches(lines: readonly Line[], query: string): Match[] {
  if (!query) return [];
  const sensitive = isCaseSensitive(query);
  const needle = sensitive ? query : fold(query);
  const out: Match[] = [];
  lines.forEach((line, li) => {
    if (!line.text || isPlaceholderRow(line)) return;
    const cells = parseCells(line.text);
    let plain = '';
    const startCol: number[] = [];
    const endCol: number[] = [];
    cells.forEach((c, col) => {
      if (c.w === 0) return;
      for (let k = 0; k < c.g.length; k++) { startCol.push(col); endCol.push(col + c.w); }
      plain += c.g;
    });
    const hay = sensitive ? plain : fold(plain);
    let from = 0;
    for (;;) {
      const i = hay.indexOf(needle, from);
      if (i < 0) break;
      out.push({ line: li, start: startCol[i]!, end: endCol[i + needle.length - 1]! });
      from = i + needle.length;
    }
  });
  return out;
}

/** Index of the first match at or after line `top`, wrapping to 0; -1 when there are none. */
export function firstFrom(matches: readonly Match[], top: number): number {
  if (!matches.length) return -1;
  const i = matches.findIndex(m => m.line >= top);
  return i < 0 ? 0 : i;
}

/** "3/17", or a message for no matches. */
export function matchStatus(query: string, matches: number, current: number): string {
  if (matches === 0) return `no matches for "${query}"`;
  return `${current + 1}/${matches}`;
}
