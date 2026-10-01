// Framed code blocks with a language label and soft-wrapped long lines.
import { expandTabs, padRight, sanitise, seg, textWidth, type Segment, graphemes, PLAIN } from '../style/text.js';
import { theme } from '../style/theme.js';
import type { HighlightFn } from '../highlight.js';

const CONTINUATION = '↳ ';

/** Break one code line by width: the first piece gets `first` columns, later pieces `rest`. */
function splitLine(segs: readonly Segment[], first: number, rest: number): Segment[][] {
  const lines: Segment[][] = [];
  let line: Segment[] = [];
  let w = 0;
  let limit = first;
  for (const s of segs) {
    if (!s.text) continue;
    let cur = '';
    for (const g of graphemes(s.text)) {
      if (w + g.w > limit && w > 0) {
        if (cur) line.push(seg(cur, s.style));
        lines.push(line);
        line = []; w = 0; cur = ''; limit = rest;
      }
      cur += g.g; w += g.w;
    }
    if (cur) line.push(seg(cur, s.style));
  }
  lines.push(line);
  return lines;
}

/**
 * One row of a framed block. `code` is the cell range of the code itself within the row (frame,
 * gutter, continuation marker and right padding excluded, so a space at a wrap point survives), so a selection copies code, not box drawing.
 * Border rows have none. `cont` marks a soft-wrap continuation of the previous row.
 */
export interface CodeRow {
  segs: Segment[];
  code?: { start: number; end: number; cont: boolean };
}

/** Natural width of the widest line. */
function widest(lines: readonly Segment[][]): number {
  let w = 0;
  for (const l of lines) { let lw = 0; for (const s of l) lw += textWidth(s.text); w = Math.max(w, lw); }
  return w;
}

export function renderCode(value: string, lang: string | null, width: number, highlight: HighlightFn | undefined, wrap = true): CodeRow[] {
  const source = sanitise(value).split('\n').map(l => expandTabs(l));
  const code = source.join('\n');
  let lines: Segment[][] | null = null;
  if (lang && highlight) lines = highlight(code, lang);
  if (!lines) lines = source.map(l => [seg(l, PLAIN)]);
  if (value === '') lines = [];
  return frameLines(lines, lang ? lang.trim() : '', width, wrap);
}

/**
 * Put pre-styled lines in a rounded frame with a label. Long lines wrap with a continuation marker,
 * or, with `wrap` off, the frame grows to the widest line (the viewer clips and scrolls it sideways).
 */
export function frameLines(lines: Segment[][], label: string, width: number, wrap = true): CodeRow[] {
  const inner = wrap ? width - 4 : Math.max(width - 4, widest(lines));
  if (inner < 4) {
    // Too narrow for a frame: plain wrapped text.
    const w = Math.max(1, width);
    return lines.flatMap(l => splitLine(l, w, w).map((segs, i): CodeRow => {
      let lw = 0; for (const s of segs) lw += textWidth(s.text);
      return { segs, code: { start: 0, end: lw, cont: i > 0 } };
    }));
  }

  const frame = theme.codeFrame;
  const out: CodeRow[] = [];
  if (label && textWidth(label) + 4 <= inner) {
    out.push({ segs: [seg('╭─ ', frame), seg(label, theme.codeLabel), seg(' ' + '─'.repeat(inner - textWidth(label) - 1) + '╮', frame)] });
  } else {
    out.push({ segs: [seg('╭' + '─'.repeat(inner + 2) + '╮', frame)] });
  }
  const contW = textWidth(CONTINUATION);
  for (const l of lines) {
    const pieces = wrap ? splitLine(l, inner, inner - contW) : [l];
    pieces.forEach((p, i) => {
      const pw = widest([p]);
      if (i === 0) out.push({ segs: [seg('│ ', frame), ...padRight(p, inner), seg(' │', frame)], code: { start: 2, end: 2 + pw, cont: false } });
      else out.push({ segs: [seg('│ ', frame), seg(CONTINUATION, theme.codeContinuation), ...padRight(p, inner - contW), seg(' │', frame)], code: { start: 2 + contW, end: 2 + contW + pw, cont: true } });
    });
  }
  out.push({ segs: [seg('╰' + '─'.repeat(inner + 2) + '╯', frame)] });
  return out;
}
