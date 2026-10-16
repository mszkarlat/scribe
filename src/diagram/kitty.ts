// Kitty graphics protocol: transmit PNGs and address them with Unicode placeholders.
import { DIACRITICS } from '../term/diacritics.js';

const PLACEHOLDER = String.fromCodePoint(0x10eeee);
const CHUNK = 4096;
/** The largest PNG handed to the terminal: every image a layout shows is transmitted in one frame, as base64. */
export const MAX_PNG_BYTES = 8_000_000;

/** Transmit a PNG as a virtual (U=1) image with `cols`×`rows` cells. Quiet: no terminal replies. */
export function transmitSequence(id: number, png: Buffer, cols: number, rows: number): string {
  const b64 = png.toString('base64');
  let out = '';
  for (let i = 0; i < b64.length; i += CHUNK) {
    const more = i + CHUNK < b64.length ? 1 : 0;
    const head = i === 0 ? `a=T,U=1,q=2,f=100,i=${id},c=${cols},r=${rows},m=${more}` : `m=${more}`;
    out += `\x1b_G${head};${b64.slice(i, i + CHUNK)}\x1b\\`;
  }
  return out;
}

export function deleteSequence(id: number): string {
  return `\x1b_Ga=d,d=I,i=${id},q=2\x1b\\`;
}

export const deleteAllSequence = '\x1b_Ga=d,d=A,q=2\x1b\\';

/** SGR foreground parameters carrying the image id (8-bit for small ids, 24-bit above). */
export function idSgr(id: number): string {
  if (id < 256) return `38;5;${id}`;
  return `38;2;${(id >> 16) & 0xff};${(id >> 8) & 0xff};${id & 0xff}`;
}

/** One row of placeholder cells. Each cell: placeholder + row diacritic + column diacritic. No escapes. */
export function placeholderCells(row: number, cols: number): string {
  const r = String.fromCodePoint(DIACRITICS[row]!);
  let s = '';
  for (let c = 0; c < cols; c++) s += PLACEHOLDER + r + String.fromCodePoint(DIACRITICS[c]!);
  return s;
}

/** The most cells the diacritic table can address in either direction. */
export const MAX_CELLS = DIACRITICS.length;
