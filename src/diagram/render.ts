// Mermaid source → PNG sized for a terminal pane. Pure function; runs in the worker.
import { renderMermaidSVG } from 'beautiful-mermaid';
import { detectDiagram } from './detect.js';
import { c4ToFlowchart, parseC4 } from './c4.js';
import { fitViewBoxAspect, inlineSvgVariables, svgSize } from './svg.js';
import { fontFamily, rasterise } from './raster.js';
import type { Rendered } from './cache.js';
import { MAX_CELLS } from './kitty.js';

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

/** Mermaid text that beautiful-mermaid can draw (C4 translated to a flowchart). */
function drawableSource(source: string, colors?: { bg: string; fg: string }): string {
  const d = detectDiagram(source);
  if (d.type === 'c4') return c4ToFlowchart(parseC4(source), colors);
  return source;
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
  const aspect = boxW / (rows * req.cellH);
  const r = rasterise(svg, Math.min(boxW * 2, Math.sqrt(MAX_PIXELS * aspect)));
  return { png: r.png, cols, rows, width: r.width, height: r.height };
}
