// Mermaid source → PNG sized for a terminal pane. Pure function; runs in the worker.
import { renderMermaidSVG } from 'beautiful-mermaid';
import { detectDiagram } from './detect.js';
import { c4ToFlowchart, parseC4 } from './c4.js';
import { fitViewBoxAspect, inlineSvgVariables, svgSize } from './svg.js';
import { fontFamily, rasterise } from './raster.js';
import type { Rendered } from './cache.js';
import { MAX_CELLS, MAX_PNG_BYTES } from './kitty.js';

export interface RenderRequest {
  source: string;
  colors: { bg: string; fg: string };
  /** Pane content width in cells and the terminal's cell size in px. */
  maxCols: number;
  cellW: number;
  cellH: number;
}

/** The most pixels one raster may have (RGBA, so 16 M px is 64 MB): a HiDPI cell size and a tall diagram would otherwise ask for 500 MB. */
const MAX_PIXELS = 16_000_000;
/**
 * resvg reads `<image href="/abs/path">` (and `<feImage>`) from disk. beautiful-mermaid escapes
 * label text and emitted neither for any input tried; this keeps a future version of it from
 * changing that quietly.
 */
const stripImages = (svg: string): string => svg.replace(/<\/?(?:[\w-]+:)?(?:image|feImage)\b[^>]*>/g, '');

/** Mermaid text that beautiful-mermaid can draw (C4 translated to a flowchart). */
function drawableSource(source: string, colors?: { bg: string; fg: string }): string {
  const d = detectDiagram(source);
  if (d.type === 'c4') return c4ToFlowchart(parseC4(source), colors);
  return source;
}

/** Raster width for a cell box `boxW` px wide: twice the box, within the pixel budget for a drawing of this size. */
export function rasterWidth(boxW: number, fitted: { width: number; height: number }): number {
  return Math.min(boxW * 2, Math.sqrt((MAX_PIXELS * fitted.width) / fitted.height));
}

export function renderDiagram(req: RenderRequest): Rendered {
  let svg = inlineSvgVariables(renderMermaidSVG(drawableSource(req.source, req.colors), { ...req.colors, font: fontFamily() }));
  const natural = svgSize(svg);
  // Natural size in CSS px maps to cells at 1 px per px; shrink to the pane if wider.
  let cols = Math.max(1, Math.min(req.maxCols, Math.ceil(natural.width / req.cellW)));
  let rows = Math.max(1, Math.ceil((natural.height * ((cols * req.cellW) / natural.width)) / req.cellH));
  if (rows > MAX_CELLS) {
    // Taller than the placeholder table allows: keep the aspect ratio by narrowing instead.
    rows = MAX_CELLS;
    cols = Math.max(1, Math.floor((rows * req.cellH * natural.width) / natural.height / req.cellW));
  }
  const boxW = cols * req.cellW;
  // The terminal stretches the image to the cell box, so pad the drawing to the box's aspect ratio.
  svg = fitViewBoxAspect(svg, boxW / (rows * req.cellH));
  // Render at 2× the cell box for crisp text on high-density displays, within the pixel budget.
  // The raster has the fitted drawing's aspect, not the box's: `fitViewBoxAspect` only ever adds
  // height, so a drawing thinner than one column (`cols` floored at 1) stays thinner than its box
  // and the terminal stretches it sideways a little; a sequence diagram with 100k messages asked
  // for 45 M px when the budget was computed from the box.
  const r = rasterise(stripImages(svg), rasterWidth(boxW, svgSize(svg)));
  if (r.png.length > MAX_PNG_BYTES) throw new Error(`image too large to show (${(r.png.length / 1e6).toFixed(0)} MB)`);
  return { png: r.png, cols, rows, width: r.width, height: r.height };
}
