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

export function renderCode(value: string, lang: string | null, width: number, highlight: HighlightFn | undefined): Segment[][] {
  const source = sanitise(value).split('\n').map(l => expandTabs(l));
  const code = source.join('\n');
  let lines: Segment[][] | null = null;
  if (lang && highlight) lines = highlight(code, lang);
  if (!lines) lines = source.map(l => [seg(l, PLAIN)]);
  if (value === '') lines = [];
  return frameLines(lines, lang ? lang.trim() : '', width);
}

/** Put pre-styled lines in a rounded frame with a label; long lines wrap with a continuation marker. */
export function frameLines(lines: Segment[][], label: string, width: number): Segment[][] {
  const inner = width - 4;
  if (inner < 4) {
    // Too narrow for a frame: plain wrapped text.
    return lines.flatMap(l => splitLine(l, Math.max(1, width), Math.max(1, width)));
  }

  const frame = theme.codeFrame;
  const out: Segment[][] = [];
  if (label && textWidth(label) + 4 <= inner) {
    out.push([seg('╭─ ', frame), seg(label, theme.codeLabel), seg(' ' + '─'.repeat(inner - textWidth(label) - 1) + '╮', frame)]);
  } else {
    out.push([seg('╭' + '─'.repeat(inner + 2) + '╮', frame)]);
  }
  const contW = textWidth(CONTINUATION);
  for (const l of lines) {
    const pieces = splitLine(l, inner, inner - contW);
    pieces.forEach((p, i) => {
      if (i === 0) out.push([seg('│ ', frame), ...padRight(p, inner), seg(' │', frame)]);
      else out.push([seg('│ ', frame), seg(CONTINUATION, theme.codeContinuation), ...padRight(p, inner - contW), seg(' │', frame)]);
    });
  }
  out.push([seg('╰' + '─'.repeat(inner + 2) + '╯', frame)]);
  return out;
}
