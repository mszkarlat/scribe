// SVG → PNG with resvg. Fonts: a known sans-serif from the system, falling back to a full scan.
import { existsSync } from 'node:fs';
import { Resvg } from '@resvg/resvg-js';

const FONT_CANDIDATES = [
  ['/System/Library/Fonts/Helvetica.ttc', 'Helvetica'],
  ['/System/Library/Fonts/SFNS.ttf', 'SF Pro'],
  ['/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf', 'DejaVu Sans'],
  ['/usr/share/fonts/TTF/DejaVuSans.ttf', 'DejaVu Sans'],
  ['/usr/share/fonts/noto/NotoSans-Regular.ttf', 'Noto Sans'],
  ['C:\\Windows\\Fonts\\arial.ttf', 'Arial'],
] as const;

let fontConfig: { loadSystemFonts: boolean; fontFiles?: string[]; defaultFontFamily: string } | null = null;

export function fontOptions() {
  if (fontConfig) return fontConfig;
  const found = FONT_CANDIDATES.find(([file]) => existsSync(file));
  fontConfig = found
    ? { loadSystemFonts: false, fontFiles: [found[0]], defaultFontFamily: found[1] }
    : { loadSystemFonts: true, defaultFontFamily: 'sans-serif' };
  return fontConfig;
}

/** The font family name the SVG should ask for, so resvg does not fall back to a serif. */
export function fontFamily(): string {
  return fontOptions().defaultFontFamily;
}

export interface Raster { png: Buffer; width: number; height: number }

export function rasterise(svg: string, widthPx: number): Raster {
  const r = new Resvg(svg, { fitTo: { mode: 'width', value: Math.max(1, Math.round(widthPx)) }, font: fontOptions() });
  const img = r.render();
  return { png: Buffer.from(img.asPng()), width: img.width, height: img.height };
}
