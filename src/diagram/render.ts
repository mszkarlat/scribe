// Mermaid source → PNG sized for a terminal pane. Pure function; runs in the worker.
import { renderMermaidSVG } from 'beautiful-mermaid';
import { detectDiagram } from './detect.js';
import { c4ToFlowchart, parseC4 } from './c4.js';
import { inlineSvgVariables, svgSize } from './svg.js';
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

/** Mermaid text that beautiful-mermaid can draw (C4 translated to a flowchart). */
export function drawableSource(source: string, colors?: { bg: string; fg: string }): string {
  const d = detectDiagram(source);
  if (d.type === 'c4') return c4ToFlowchart(parseC4(source), colors);
  return source;
}

export function renderDiagram(req: RenderRequest): Rendered {
  const svg = inlineSvgVariables(renderMermaidSVG(drawableSource(req.source, req.colors), { ...req.colors, font: fontFamily() }));
  const natural = svgSize(svg);
  // Natural size in CSS px maps to cells at 1 px per px; shrink to the pane if wider.
  const cols = Math.max(1, Math.min(req.maxCols, Math.ceil(natural.width / req.cellW)));
  const boxW = cols * req.cellW;
  const rows = Math.min(MAX_CELLS, Math.max(1, Math.ceil((natural.height * (boxW / natural.width)) / req.cellH)));
  // Render at 2× the cell box for crisp text on high-density displays.
  const r = rasterise(svg, boxW * 2);
  return { png: r.png, cols, rows, width: r.width, height: r.height };
}
