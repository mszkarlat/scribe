// Framed code blocks with a language label and soft-wrapped long lines.
import { expandTabs, maxOf, padRight, sanitise, seg, segmentsWidth, splitByWidth, textWidth, type Segment, PLAIN } from '../style/text.js';
import { theme } from '../style/theme.js';
import type { HighlightFn } from '../highlight.js';

const CONTINUATION = '↳ ';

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
const widest = (lines: readonly Segment[][]): number => maxOf(lines.map(segmentsWidth));

export function renderCode(value: string, lang: string | null, width: number, highlight: HighlightFn | undefined, wrap = true, bare = false): CodeRow[] {
  const source = sanitise(value).split('\n').map(l => expandTabs(l));
  const code = source.join('\n');
  let lines: Segment[][] | null = null;
  if (lang && highlight) lines = highlight(code, lang);
  if (!lines) lines = source.map(l => [seg(l, PLAIN)]);
  if (value === '') lines = [];
  if (bare) return bareLines(lines, width, wrap);
  return frameLines(lines, lang ? lang.trim() : '', width, wrap);
}

/**
 * Pre-styled lines with no frame or label, for a whole file shown as code: long lines wrap with a
 * continuation marker, or, with `wrap` off, keep their natural width (the viewer scrolls them).
 */
function bareLines(lines: Segment[][], width: number, wrap: boolean): CodeRow[] {
  const w = Math.max(1, width);
  const contW = textWidth(CONTINUATION);
  const out: CodeRow[] = [];
  for (const l of lines) {
    const pieces = wrap && w > contW + 4 ? splitByWidth(l, w, w - contW) : [l];
    pieces.forEach((p, i) => {
      const pw = segmentsWidth(p);
      if (i === 0) out.push({ segs: p, code: { start: 0, end: pw, cont: false } });
      else out.push({ segs: [seg(CONTINUATION, theme.codeContinuation), ...p], code: { start: contW, end: contW + pw, cont: true } });
    });
  }
  return out;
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
    return lines.flatMap(l => splitByWidth(l, w).map((segs, i): CodeRow => ({ segs, code: { start: 0, end: segmentsWidth(segs), cont: i > 0 } })));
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
    const pieces = wrap ? splitByWidth(l, inner, inner - contW) : [l];
    pieces.forEach((p, i) => {
      const pw = segmentsWidth(p);
      if (i === 0) out.push({ segs: [seg('│ ', frame), ...padRight(p, inner), seg(' │', frame)], code: { start: 2, end: 2 + pw, cont: false } });
      else out.push({ segs: [seg('│ ', frame), seg(CONTINUATION, theme.codeContinuation), ...padRight(p, inner - contW), seg(' │', frame)], code: { start: 2 + contW, end: 2 + contW + pw, cont: true } });
    });
  }
  out.push({ segs: [seg('╰' + '─'.repeat(inner + 2) + '╯', frame)] });
  return out;
}
