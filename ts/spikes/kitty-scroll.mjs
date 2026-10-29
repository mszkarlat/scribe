#!/usr/bin/env node
// Spike A: does an image placed with Kitty Unicode placeholders scroll with text,
// in bare Ghostty and inside a herdr pane (kitty_graphics = true)?
//
//   node spikes/kitty-scroll.mjs        (after `npm run build`)
//
// Draws an 80-line document with a rendered PNG in the middle; j/k/space/b scroll, q quits.
// Prints what the terminal answered to the graphics and cell-size queries on exit.
import { Resvg } from '@resvg/resvg-js';
import { DIACRITICS } from '../dist/src/term/diacritics.js';

const IMAGE_ID = 42;
const out = process.stdout;
const cols = out.columns || 80;
const rows = out.rows || 24;

// --- 1. a PNG to show ---------------------------------------------------------------------
const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="600" height="300" viewBox="0 0 600 300">
  <rect width="600" height="300" rx="16" fill="#1e2430"/>
  <rect x="40" y="40" width="200" height="90" rx="10" fill="#3b82f6"/>
  <rect x="360" y="40" width="200" height="90" rx="10" fill="#22c55e"/>
  <rect x="200" y="180" width="200" height="90" rx="10" fill="#f59e0b"/>
  <path d="M240 85 L360 85" stroke="#e5e7eb" stroke-width="4"/>
  <path d="M140 130 L300 180" stroke="#e5e7eb" stroke-width="4"/>
  <path d="M460 130 L300 180" stroke="#e5e7eb" stroke-width="4"/>
  <text x="140" y="92" font-family="Helvetica" font-size="26" fill="white" text-anchor="middle">scribe</text>
  <text x="460" y="92" font-family="Helvetica" font-size="26" fill="white" text-anchor="middle">kitty</text>
  <text x="300" y="232" font-family="Helvetica" font-size="26" fill="white" text-anchor="middle">placeholder</text>
</svg>`;
const png = new Resvg(svg, { font: { loadSystemFonts: false, fontFiles: ['/System/Library/Fonts/Helvetica.ttc'], defaultFontFamily: 'Helvetica' } }).render().asPng();

// --- 2. terminal queries (graphics support, cell size) ------------------------------------
const answers = { graphics: 'no reply', cellSize: 'no reply' };
async function query() {
  process.stdin.setRawMode(true); process.stdin.resume();
  let buf = '';
  const onData = (d) => { buf += d.toString('latin1'); };
  process.stdin.on('data', onData);
  out.write('\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\' + '\x1b[16t');
  await new Promise(r => setTimeout(r, 400));
  process.stdin.off('data', onData);
  const g = /\x1b_Gi=31;([^\x1b]*)\x1b\\/.exec(buf); if (g) answers.graphics = g[1];
  const c = /\x1b\[6;(\d+);(\d+)t/.exec(buf); if (c) answers.cellSize = `${c[2]}x${c[1]} px`;
  return c ? { w: Number(c[2]), h: Number(c[1]) } : { w: 8, h: 16 };
}

// --- 3. transmit with U=1 and build placeholder rows --------------------------------------
function transmit(cells) {
  const b64 = png.toString('base64');
  const chunks = [];
  for (let i = 0; i < b64.length; i += 4096) chunks.push(b64.slice(i, i + 4096));
  chunks.forEach((chunk, i) => {
    const more = i < chunks.length - 1 ? 1 : 0;
    const head = i === 0 ? `a=T,U=1,q=2,f=100,i=${IMAGE_ID},c=${cells.c},r=${cells.r},m=${more}` : `m=${more}`;
    out.write(`\x1b_G${head};${chunk}\x1b\\`);
  });
}
const PLACEHOLDER = String.fromCodePoint(0x10eeee);
const dia = (n) => String.fromCodePoint(DIACRITICS[n]);
function placeholderRow(row, c) {
  let s = `\x1b[38;5;${IMAGE_ID}m`;
  for (let col = 0; col < c; col++) s += PLACEHOLDER + dia(row) + dia(col);
  return s + '\x1b[39m';
}

// --- 4. a scrolling document ----------------------------------------------------------------
async function main() {
  out.write('\x1b[?1049h\x1b[?25l');
  const cell = await query();
  const c = Math.min(60, cols - 4);
  const r = Math.max(1, Math.ceil((c * cell.w * (300 / 600)) / cell.h));
  transmit({ c, r });
  const doc = [];
  for (let i = 1; i <= 12; i++) doc.push(`  line ${i}: text above the image. Scroll with j/k, space/b; q quits.`);
  doc.push('  ┌ image starts ┐');
  for (let row = 0; row < r; row++) doc.push('  ' + placeholderRow(row, c));
  doc.push('  └ image ends ┘');
  for (let i = 1; i <= 60; i++) doc.push(`  line ${i}: text below the image.`);

  let top = 0;
  const h = rows - 1;
  const paint = () => {
    let buf = '\x1b[?2026h\x1b[H';
    for (let i = 0; i < h; i++) buf += (doc[top + i] ?? '') + '\x1b[K\r\n';
    buf += `\x1b[7m spike A  top=${top}  image ${c}x${r} cells  graphics=${answers.graphics}  cell=${answers.cellSize}  q:quit \x1b[0m\x1b[K\x1b[?2026l`;
    out.write(buf);
  };
  paint();
  await new Promise(resolve => {
    process.stdin.on('data', (d) => {
      const k = d.toString();
      if (k === 'q' || k === '\x03') return resolve();
      if (k === 'j' || k === '\x1b[B') top++;
      if (k === 'k' || k === '\x1b[A') top--;
      if (k === ' ') top += h;
      if (k === 'b') top -= h;
      top = Math.max(0, Math.min(doc.length - h, top));
      paint();
    });
  });
  out.write(`\x1b_Ga=d,d=I,i=${IMAGE_ID}\x1b\\`);
  out.write('\x1b[0m\x1b[?25h\x1b[?1049l');
  process.stdin.setRawMode(false); process.stdin.pause();
  console.log(`graphics query: ${answers.graphics}\ncell size: ${answers.cellSize}\nTERM=${process.env.TERM} TERM_PROGRAM=${process.env.TERM_PROGRAM}`);
}
main();
