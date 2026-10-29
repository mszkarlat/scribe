// Styled text primitives: segments, ANSI rendering, and width measurement.
import stringWidth from 'string-width';

/** ANSI 16-colour index: 0-7 normal, 8-15 bright. The theme never uses 24-bit colour. */
export type Color = number;

export interface Style {
  fg?: Color;
  bg?: Color;
  bold?: boolean;
  dim?: boolean;
  italic?: boolean;
  underline?: boolean;
  strike?: boolean;
  inverse?: boolean;
  /** Raw SGR foreground parameters (e.g. '38;5;42'), used to carry a Kitty image id. */
  fgSgr?: string;
  /** Raw SGR background parameters (e.g. '48;2;40;41;52'): a tint of the terminal's own background. */
  bgSgr?: string;
  /**
   * Link target. Not drawn: it rides on the style so it survives wrapping and truncation (which
   * rebuild segments from text and style), and layout turns it into per-line link cell ranges.
   */
  href?: string;
}

export interface Segment {
  text: string;
  style: Style;
}

export const PLAIN: Style = {};

export function seg(text: string, style: Style = PLAIN): Segment {
  return { text, style };
}

/** Merge two styles; `b` wins on conflicts. */
export function merge(a: Style, b: Style): Style {
  if (a === PLAIN) return b;
  if (b === PLAIN) return a;
  return { ...a, ...b };
}

function sameStyle(a: Style, b: Style): boolean {
  return (
    a.fg === b.fg && a.bg === b.bg && !!a.bold === !!b.bold && !!a.dim === !!b.dim &&
    !!a.italic === !!b.italic && !!a.underline === !!b.underline && !!a.strike === !!b.strike &&
    !!a.inverse === !!b.inverse && a.fgSgr === b.fgSgr && a.bgSgr === b.bgSgr
  );
}

function isPlain(s: Style): boolean {
  return s.fg === undefined && s.bg === undefined && s.fgSgr === undefined && s.bgSgr === undefined && !s.bold && !s.dim && !s.italic && !s.underline && !s.strike && !s.inverse;
}

/** SGR opening sequence for a style, or '' for plain. */
export function sgr(s: Style): string {
  const codes: number[] = [];
  if (s.bold) codes.push(1);
  if (s.dim) codes.push(2);
  if (s.italic) codes.push(3);
  if (s.underline) codes.push(4);
  if (s.inverse) codes.push(7);
  if (s.strike) codes.push(9);
  if (s.fg !== undefined && s.fg >= 0) codes.push(s.fg < 8 ? 30 + s.fg : 90 + (s.fg - 8));
  if (s.bg !== undefined && s.bg >= 0) codes.push(s.bg < 8 ? 40 + s.bg : 100 + (s.bg - 8));
  const params = codes.map(String);
  if (s.fgSgr) params.push(s.fgSgr);
  if (s.bgSgr) params.push(s.bgSgr);
  return params.length ? `\x1b[${params.join(';')}m` : '';
}

export const RESET = '\x1b[0m';

/**
 * A rendered row drawn on background `bgSgr`: set at its start and again after every reset inside
 * it (each styled run ends with one, and unstyled text has no sequence of its own), reset at its end.
 * A run with its own background (a search match) keeps it.
 */
export function onBackground(row: string, bgSgr: string): string {
  return bgSgr + row.replaceAll(RESET, RESET + bgSgr) + RESET;
}

/**
 * Render segments to one ANSI string. Every styled run is closed with a full reset,
 * so a rendered line never leaks style into the next one.
 */
export function renderSegments(segs: readonly Segment[], color = true): string {
  let out = '';
  let open = false;
  let current: Style = PLAIN;
  for (const s of segs) {
    if (!s.text) continue;
    if (!color) { out += s.text; continue; }
    const plain = isPlain(s.style);
    if (plain) {
      if (open) { out += RESET; open = false; current = PLAIN; }
      out += s.text;
    } else {
      if (!open || !sameStyle(current, s.style)) {
        if (open) out += RESET;
        out += sgr(s.style);
        open = true;
        current = s.style;
      }
      out += s.text;
    }
  }
  if (open) out += RESET;
  return out;
}

export function segmentsWidth(segs: readonly Segment[]): number {
  let w = 0;
  for (const s of segs) w += textWidth(s.text);
  return w;
}

const ASCII_PRINTABLE = /^[\x20-\x7e]*$/;

/** Display width of a string in terminal cells (wide-character aware). */
export function textWidth(s: string): number {
  if (ASCII_PRINTABLE.test(s)) return s.length;
  if (s.length > MEMO_MAX_CHARS) return stringWidth(s);
  // Frame and border pieces (`│ `, `╭─…╮`, `↳ `) are measured several times per row and were the
  // top self-time of every layout profile; a short non-ASCII string is measured once.
  let w = widthMemo.get(s);
  if (w === undefined) {
    w = stringWidth(s);
    if (widthMemo.size >= MEMO_ENTRIES) widthMemo.clear();
    widthMemo.set(s, w);
  }
  return w;
}

const MEMO_MAX_CHARS = 256;
const MEMO_ENTRIES = 4096;
const widthMemo = new Map<string, number>();

let segmenter: Intl.Segmenter | undefined;

export interface Grapheme { g: string; w: number }

/** Split into grapheme clusters, each with its display width. */
export function graphemes(s: string): Grapheme[] {
  if (ASCII_PRINTABLE.test(s)) {
    const out: Grapheme[] = new Array(s.length);
    for (let i = 0; i < s.length; i++) out[i] = { g: s[i]!, w: 1 };
    return out;
  }
  segmenter ??= new Intl.Segmenter(undefined, { granularity: 'grapheme' });
  const out: Grapheme[] = [];
  // Measured through `textWidth`: one non-ASCII character sends the whole line here, and its ASCII
  // letters, measured by `stringWidth` one by one, were most of a large file's layout time.
  for (const { segment } of segmenter.segment(s)) out.push({ g: segment, w: textWidth(segment) });
  return out;
}

/** Pad segments with spaces on the right to `width` cells. */
export function padRight(segs: Segment[], width: number, style: Style = PLAIN): Segment[] {
  const w = segmentsWidth(segs);
  if (w >= width) return segs;
  return [...segs, seg(' '.repeat(width - w), style)];
}

// C0 (except \n and \t), DEL, and the C1 range, which some terminals read as 8-bit CSI/OSC; the
// bidi embedding, override and isolate controls, which reverse displayed text (a URL can be made
// to read as another, "Trojan Source" style) in terminals that apply them; and U+10EEEE, Kitty's
// image placeholder, which would let a document place its own diagrams anywhere on screen.
// eslint-disable-next-line no-control-regex
const CONTROL = /[\x00-\x08\x0b-\x1f\x7f\u0080-\u009f\u202a-\u202e\u2066-\u2069]|\u{10eeee}/gu;

/** Remove characters a document must not be able to send to the terminal (keeps \n and \t). */
export function sanitise(s: string): string {
  CONTROL.lastIndex = 0;
  return CONTROL.test(s) ? s.replace(CONTROL, '') : s;
}

/** `out.push(...items)` without the spread, which overflows the call stack past ~100k items. */
export function pushAll<T>(out: T[], items: readonly T[]): void {
  for (const x of items) out.push(x);
}

/** The largest of `nums`, at least `floor`; `Math.max(...nums)` overflows the stack on long arrays. */
export function maxOf(nums: readonly number[], floor = 0): number {
  let m = floor;
  for (const n of nums) if (n > m) m = n;
  return m;
}

/**
 * Break segments by display width, never inside a grapheme: the first line gets `first` cells,
 * later ones `rest`. Every character is kept, and a grapheme wider than the limit still gets a
 * line of its own. An empty input gives one empty line.
 */
export function splitByWidth(segs: readonly Segment[], first: number, rest = first): Segment[][] {
  const lines: Segment[][] = [];
  let line: Segment[] = [];
  let w = 0;
  let limit = Math.max(1, first);
  for (const s of segs) {
    if (!s.text) continue;
    let cur = '';
    for (const g of graphemes(s.text)) {
      if (w + g.w > limit && w > 0) {
        if (cur) line.push(seg(cur, s.style));
        lines.push(line);
        line = []; w = 0; cur = ''; limit = Math.max(1, rest);
      }
      cur += g.g; w += g.w;
    }
    if (cur) line.push(seg(cur, s.style));
  }
  lines.push(line);
  return lines;
}

/** Cut segments to at most `width` cells (a last-resort guard; layout should never need it). */
export function truncateSegments(segs: readonly Segment[], width: number): Segment[] {
  const out: Segment[] = [];
  let w = 0;
  for (const s of segs) {
    const sw = textWidth(s.text);
    if (w + sw <= width) { out.push(s); w += sw; continue; }
    let cur = '';
    for (const g of graphemes(s.text)) {
      if (w + g.w > width) break;
      cur += g.g; w += g.w;
    }
    if (cur) out.push(seg(cur, s.style));
    break;
  }
  return out;
}

/** Expand tabs to the next multiple of `size`; the column starts over at each line break. */
export function expandTabs(s: string, size = 4): string {
  if (!s.includes('\t')) return s;
  let out = '';
  let col = 0;
  for (const { g, w } of graphemes(s)) {
    if (g === '\t') { const n = size - (col % size); out += ' '.repeat(n); col += n; }
    else if (g === '\n') { out += g; col = 0; }
    else { out += g; col += w; }
  }
  return out;
}

/** Fit plain text into `width` cells, ending with '…' when it had to be cut. */
export function fitText(s: string, width: number): string {
  if (width <= 0) return '';
  if (textWidth(s) <= width) return s;
  let out = '';
  let w = 0;
  for (const g of graphemes(s)) {
    if (w + g.w > width - 1) break;
    out += g.g; w += g.w;
  }
  return out + '…';
}

/** Fit plain text into `width` cells keeping its end, starting with '…' when it had to be cut. */
export function fitTail(s: string, width: number): string {
  if (width <= 0) return '';
  if (textWidth(s) <= width) return s;
  const gs = graphemes(s);
  let out = '';
  let w = 0;
  for (let i = gs.length - 1; i >= 0; i--) {
    if (w + gs[i]!.w > width - 1) break;
    out = gs[i]!.g + out; w += gs[i]!.w;
  }
  return '…' + out;
}
