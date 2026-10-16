// Width-aware wrapping of styled segments.
import { pushAll, seg, segmentsWidth, splitByWidth, textWidth, type Segment, type Style } from '../style/text.js';

interface Atom { text: string; style: Style; width: number; space: boolean }

function atomise(segs: readonly Segment[]): Atom[] {
  const atoms: Atom[] = [];
  for (const s of segs) {
    if (!s.text) continue;
    const parts = s.text.split(/( +)/);
    for (const p of parts) {
      if (!p) continue;
      const space = p[0] === ' ';
      atoms.push({ text: p, style: s.style, width: space ? p.length : textWidth(p), space });
    }
  }
  return atoms;
}

/**
 * Word-wrap one paragraph of segments to `width` columns. Explicit '\n' in a segment
 * forces a line break. Leading spaces of wrapped lines are dropped.
 */
export function wrapSegments(segs: readonly Segment[], width: number): Segment[][] {
  width = Math.max(1, width);
  const out: Segment[][] = [];
  // Split on hard breaks first.
  const paragraphs: Segment[][] = [[]];
  for (const s of segs) {
    const pieces = s.text.split('\n');
    pieces.forEach((p, i) => {
      if (i > 0) paragraphs.push([]);
      if (p) paragraphs[paragraphs.length - 1]!.push(seg(p, s.style));
    });
  }
  for (const para of paragraphs) pushAll(out, wrapParagraph(para, width));
  return out;
}

function wrapParagraph(segs: Segment[], width: number): Segment[][] {
  const atoms = atomise(segs);
  const lines: Segment[][] = [];
  let line: Segment[] = [];
  let lineW = 0;
  let i = 0;
  while (i < atoms.length) {
    // gather: optional spaces, then a word (consecutive non-space atoms)
    let spaceW = 0;
    const spaces: Atom[] = [];
    while (i < atoms.length && atoms[i]!.space) { spaces.push(atoms[i]!); spaceW += atoms[i]!.width; i++; }
    const word: Atom[] = [];
    let wordW = 0;
    while (i < atoms.length && !atoms[i]!.space) { word.push(atoms[i]!); wordW += atoms[i]!.width; i++; }
    if (!word.length) break; // trailing spaces: drop
    if (lineW === 0) {
      if (wordW > width) {
        const parts = splitByWidth(word, width);
        const last = parts.pop()!;
        pushAll(lines, parts);
        line = last; lineW = segmentsWidth(last);
      } else {
        line.push(...word.map(a => seg(a.text, a.style))); lineW = wordW;
      }
    } else if (lineW + spaceW + wordW <= width) {
      for (const a of spaces) line.push(seg(a.text, a.style));
      for (const a of word) line.push(seg(a.text, a.style));
      lineW += spaceW + wordW;
    } else {
      lines.push(line);
      line = []; lineW = 0;
      if (wordW > width) {
        const parts = splitByWidth(word, width);
        const last = parts.pop()!;
        pushAll(lines, parts);
        line = last; lineW = segmentsWidth(last);
      } else {
        line.push(...word.map(a => seg(a.text, a.style))); lineW = wordW;
      }
    }
  }
  if (line.length || !lines.length) lines.push(line);
  return lines;
}

/** Break segments purely by width, preserving every character (for code and verbatim text). */
export function hardWrap(segs: readonly Segment[], width: number): Segment[][] {
  return splitByWidth(segs, width);
}
