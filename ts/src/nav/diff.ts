// Line diff between the last rendered source and the new one, for change markers and jump-to-change.
//
// Lines are interned to integers, the common prefix and suffix are trimmed, and the middle goes
// through Myers' O(ND) algorithm, which yields the shortest edit script and therefore separate
// hunks for separate edits. Myers' cost grows with the number of differences, so it runs under a
// work budget; past it (a rewrite of most of a large file) the trimmed middle is reported as one
// hunk, which is still correct, only coarse.

/** One changed region. Starts are 1-based line numbers; a count of 0 is a pure insertion or deletion. */
export interface Hunk {
  /** First old line replaced or deleted; for a pure insertion, the old line the new lines go before. */
  oldStart: number;
  oldCount: number;
  /** First new line added or modified; for a pure deletion, the new line just after the removed lines (may be one past the end). */
  newStart: number;
  newCount: number;
}

export interface Diff {
  hunks: Hunk[];
  /** False when the work budget ran out and the middle was reported as one hunk. */
  exact: boolean;
}

/** Work (diagonal steps plus snake steps) Myers may spend before falling back. */
const WORK_BUDGET = 4_000_000;
/** Largest edit distance followed; bounds the trace memory to about D² integers. */
const MAX_D = 1500;

/** Lines as the parser sees them: CR LF and lone CR are newlines; a final newline ends the last line. */
export function splitLines(source: string): string[] {
  const s = source.replace(/\r\n?/g, '\n');
  if (s === '') return [];
  const lines = s.split('\n');
  if (lines[lines.length - 1] === '') lines.pop();
  return lines;
}

export function diffLines(oldSource: string, newSource: string, budget = WORK_BUDGET): Diff {
  return diffArrays(splitLines(oldSource), splitLines(newSource), budget);
}

export function diffArrays(a: readonly string[], b: readonly string[], budget = WORK_BUDGET): Diff {
  let pre = 0;
  while (pre < a.length && pre < b.length && a[pre] === b[pre]) pre++;
  let suf = 0;
  while (suf < a.length - pre && suf < b.length - pre && a[a.length - 1 - suf] === b[b.length - 1 - suf]) suf++;
  const n = a.length - pre - suf;
  const m = b.length - pre - suf;
  if (n === 0 && m === 0) return { hunks: [], exact: true };
  const whole = (): Hunk[] => [{ oldStart: pre + 1, oldCount: n, newStart: pre + 1, newCount: m }];
  if (n === 0 || m === 0) return { hunks: whole(), exact: true };

  // Intern the middle lines so comparisons are integer compares.
  const ids = new Map<string, number>();
  const intern = (s: string) => { let v = ids.get(s); if (v === undefined) { v = ids.size; ids.set(s, v); } return v; };
  const x = new Int32Array(n);
  const y = new Int32Array(m);
  for (let i = 0; i < n; i++) x[i] = intern(a[pre + i]!);
  for (let j = 0; j < m; j++) y[j] = intern(b[pre + j]!);

  const edits = myers(x, y, budget);
  if (!edits) return { hunks: whole(), exact: false };
  return { hunks: toHunks(edits.deleted, edits.inserted, pre), exact: true };
}

/**
 * Myers' greedy forward algorithm with a saved V array per step for the backtrack. Returns which
 * old lines are deleted and which new lines are inserted; null when the budget runs out.
 */
function myers(a: Int32Array, b: Int32Array, budget: number): { deleted: Uint8Array; inserted: Uint8Array } | null {
  const n = a.length;
  const m = b.length;
  const dMax = Math.min(n + m, MAX_D);
  const off = dMax + 1;
  const v = new Int32Array(2 * dMax + 3);
  const trace: Int32Array[] = [];
  let work = 0;
  for (let d = 0; d <= dMax; d++) {
    trace.push(v.slice(off - d, off + d + 1)); // V after step d-1, index k + d
    for (let k = -d; k <= d; k += 2) {
      let px = k === -d || (k !== d && v[off + k - 1]! < v[off + k + 1]!) ? v[off + k + 1]! : v[off + k - 1]! + 1;
      let py = px - k;
      while (px < n && py < m && a[px] === b[py]) { px++; py++; work++; }
      v[off + k] = px;
      work++;
      if (px >= n && py >= m) return backtrack(trace, d, n, m);
    }
    if (work > budget) return null;
  }
  return null;
}

function backtrack(trace: Int32Array[], dEnd: number, n: number, m: number): { deleted: Uint8Array; inserted: Uint8Array } {
  const deleted = new Uint8Array(n);
  const inserted = new Uint8Array(m);
  let x = n;
  let y = m;
  for (let d = dEnd; d > 0; d--) {
    const vp = trace[d]!;
    const at = (k: number) => vp[k + d]!;
    const k = x - y;
    const prevK = k === -d || (k !== d && at(k - 1) < at(k + 1)) ? k + 1 : k - 1;
    const prevX = at(prevK);
    const prevY = prevX - prevK;
    while (x > prevX && y > prevY) { x--; y--; }
    if (x === prevX) inserted[prevY] = 1; // came down: b[prevY] inserted
    else deleted[prevX] = 1;              // came right: a[prevX] deleted
    x = prevX;
    y = prevY;
  }
  return { deleted, inserted };
}

/** Group the edit marks into hunks: maximal runs between matched line pairs. */
function toHunks(deleted: Uint8Array, inserted: Uint8Array, pre: number): Hunk[] {
  const out: Hunk[] = [];
  let i = 0;
  let j = 0;
  while (i < deleted.length || j < inserted.length) {
    if (i < deleted.length && j < inserted.length && !deleted[i] && !inserted[j]) { i++; j++; continue; }
    const h: Hunk = { oldStart: pre + i + 1, oldCount: 0, newStart: pre + j + 1, newCount: 0 };
    for (;;) {
      if (i < deleted.length && deleted[i]) { i++; h.oldCount++; continue; }
      if (j < inserted.length && inserted[j]) { j++; h.newCount++; continue; }
      break;
    }
    if (!h.oldCount && !h.newCount) break; // cannot happen for a valid edit script; never loop
    out.push(h);
  }
  return out;
}

/**
 * Where an old line is in the new file: shifted by the hunks above it; a line inside a hunk goes to
 * the hunk's new start (its replacement, or the line after a deletion).
 */
export function mapOldLine(hunks: readonly Hunk[], line: number): number {
  let delta = 0;
  for (const h of hunks) {
    if (line < h.oldStart) break;
    if (line < h.oldStart + h.oldCount) return h.newStart;
    delta += h.newCount - h.oldCount;
  }
  return line + delta;
}
