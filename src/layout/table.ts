// GFM tables with box-drawing borders, content-derived column widths and cell wrapping.
import type { Table } from 'mdast';
import { padRight, seg, segmentsWidth, textWidth, type Segment, PLAIN, merge } from '../style/text.js';
import { theme } from '../style/theme.js';
import { renderInline, type InlineContext } from './inline.js';
import { wrapSegments } from './wrap.js';

const MIN_COL = 3;

/** With `wrap` off the table keeps its natural column widths, however wide (the viewer clips it). */
export function renderTable(table: Table, width: number, ctx: InlineContext, wrap = true): Segment[][] {
  const rows = table.children;
  if (!rows.length) return [];
  const cols = Math.max(...rows.map(r => r.children.length));
  const align = table.align ?? [];
  const cells: Segment[][][] = rows.map((r, ri) =>
    Array.from({ length: cols }, (_, ci) => {
      const cell = r.children[ci];
      const style = ri === 0 ? theme.tableHeader : PLAIN;
      return cell ? renderInline(cell.children, style, ctx) : [];
    }),
  );

  // Natural widths, then shrink the widest columns until the table fits.
  const natural = Array.from({ length: cols }, (_, ci) => Math.max(1, ...cells.map(r => segmentsWidth(r[ci]!))));
  const chrome = cols + 1 + 2 * cols; // borders + one space padding each side
  const available = width - chrome;
  const widths = natural.slice();
  if (wrap && available < cols * MIN_COL) return renderStacked(cells, width, ctx);
  // Floor per column: its longest word, so words stay whole for as long as possible.
  const minWord = Array.from({ length: cols }, (_, ci) =>
    Math.max(MIN_COL, ...cells.map(r => Math.max(0, ...r[ci]!.flatMap(s => s.text.split(' ')).map(w => textWidth(w))))));
  let total = widths.reduce((a, b) => a + b, 0);
  const shrink = (floor: (ci: number) => number): void => {
    while (total > available) {
      let idx = -1;
      for (let i = 0; i < cols; i++) if (widths[i]! > floor(i) && (idx < 0 || widths[i]! > widths[idx]!)) idx = i;
      if (idx < 0) break;
      widths[idx]!--; total--;
    }
  };
  if (wrap) {
    shrink(ci => minWord[ci]!);
    shrink(() => MIN_COL);
  }

  const border = theme.tableBorder;
  const hline = (l: string, m: string, r: string) => [seg(l + widths.map(w => '─'.repeat(w + 2)).join(m) + r, border)];
  const out: Segment[][] = [];
  out.push(hline('┌', '┬', '┐'));
  cells.forEach((row, ri) => {
    const wrapped = row.map((c, ci) => (c.length ? wrapSegments(c, widths[ci]!) : [[]]));
    const height = Math.max(...wrapped.map(w => w.length));
    for (let li = 0; li < height; li++) {
      const line: Segment[] = [seg('│', border)];
      for (let ci = 0; ci < cols; ci++) {
        const piece = wrapped[ci]![li] ?? [];
        line.push(seg(' ', PLAIN), ...alignCell(piece, widths[ci]!, align[ci] ?? null), seg(' ', PLAIN), seg('│', border));
      }
      out.push(line);
    }
    if (ri === 0 && rows.length > 1) out.push(hline('├', '┼', '┤'));
  });
  out.push(hline('└', '┴', '┘'));
  return out;
}

function alignCell(segs: Segment[], width: number, align: 'left' | 'right' | 'center' | null): Segment[] {
  const w = segmentsWidth(segs);
  if (w >= width) return segs;
  const pad = width - w;
  if (align === 'right') return [seg(' '.repeat(pad), PLAIN), ...segs];
  if (align === 'center') {
    const left = Math.floor(pad / 2);
    return [seg(' '.repeat(left), PLAIN), ...segs, seg(' '.repeat(pad - left), PLAIN)];
  }
  return padRight(segs, width);
}

/** Fallback for panes too narrow for a bordered table: "header: value" lines per row. */
function renderStacked(cells: Segment[][][], width: number, _ctx: InlineContext): Segment[][] {
  const out: Segment[][] = [];
  const header = cells[0]!;
  cells.slice(1).forEach((row, ri) => {
    if (ri > 0) out.push([]);
    row.forEach((cell, ci) => {
      const label = header[ci]?.length ? [...header[ci]!.map(s => seg(s.text, merge(s.style, theme.tableHeader))), seg(': ', theme.tableBorder)] : [];
      out.push(...wrapSegments([...label, ...cell], width));
    });
  });
  if (cells.length === 1) header.forEach(cell => out.push(...wrapSegments(cell, width)));
  return out;
}
