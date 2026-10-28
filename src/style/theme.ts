// Theme built from the terminal's own 16-colour palette, so it matches any Ghostty theme. The one
// exception is the explorer's background: the terminal's own background (from the probe), darkened.
import type { Style } from './text.js';

// Palette indices: 0 black 1 red 2 green 3 yellow 4 blue 5 magenta 6 cyan 7 white, +8 = bright.
export const C = {
  black: 0, red: 1, green: 2, yellow: 3, blue: 4, magenta: 5, cyan: 6, white: 7,
  brightBlack: 8, brightRed: 9, brightGreen: 10, brightYellow: 11, brightBlue: 12,
  brightMagenta: 13, brightCyan: 14, brightWhite: 15,
} as const;

export interface Theme {
  heading: Style[];        // index 0 = h1 … 5 = h6
  headingMarker: Style;
  h1Rule: Style;
  emphasis: Style;
  strong: Style;
  strike: Style;
  inlineCode: Style;
  link: Style;
  url: Style;
  image: Style;
  html: Style;
  quoteBar: Style;
  alert: Record<string, Style>;
  bullet: Style;
  taskDone: Style;
  taskOpen: Style;
  rule: Style;
  codeFrame: Style;
  codeLabel: Style;
  codeContinuation: Style;
  tableBorder: Style;
  tableHeader: Style;
  frontMatter: Style;
  frontMatterLabel: Style;
  footnoteRef: Style;
  footnoteLabel: Style;
  statusBar: Style;
  statusKey: Style;
  helpBox: Style;
  helpHeading: Style;
  selection: Style;
  searchMatch: Style;
  searchCurrent: Style;
  hint: Style;
  matchLabel: Style;
  matchLabelSelected: Style;
  scrollMark: Style;
  outlineSelected: Style;
  changeMark: Style;
  changeFlash: Style;
  deleteMark: Style;
  removedLine: Style;
  explorerHeader: Style;
  explorerDir: Style;
  explorerHidden: Style;
  explorerIgnored: Style;
  explorerError: Style;
  explorerNote: Style;
  explorerStatus: Record<'M' | 'A' | 'D' | 'R', Style>;
  explorerShown: Style;
  explorerCursor: Style;
  explorerBorder: Style;
  explorerBorderViewer: Style;
}

export const theme: Theme = {
  heading: [
    { fg: C.brightMagenta, bold: true },
    { fg: C.brightBlue, bold: true },
    { fg: C.brightCyan, bold: true },
    { fg: C.brightGreen, bold: true },
    { fg: C.brightYellow, bold: true },
    { bold: true },
  ],
  headingMarker: { dim: true },
  h1Rule: { fg: C.brightMagenta, dim: true },
  emphasis: { italic: true },
  strong: { bold: true },
  strike: { strike: true },
  inlineCode: { fg: C.yellow },
  link: { fg: C.brightBlue, underline: true },
  url: { dim: true },
  image: { fg: C.brightMagenta },
  html: { dim: true },
  quoteBar: { fg: C.brightBlack },
  alert: {
    NOTE: { fg: C.brightBlue, bold: true },
    TIP: { fg: C.brightGreen, bold: true },
    IMPORTANT: { fg: C.brightMagenta, bold: true },
    WARNING: { fg: C.brightYellow, bold: true },
    CAUTION: { fg: C.brightRed, bold: true },
  },
  bullet: { fg: C.brightBlack },
  taskDone: { fg: C.brightGreen },
  taskOpen: { fg: C.brightBlack },
  rule: { fg: C.brightBlack },
  codeFrame: { fg: C.brightBlack },
  codeLabel: { fg: C.brightBlack, italic: true },
  codeContinuation: { fg: C.brightBlack },
  tableBorder: { fg: C.brightBlack },
  tableHeader: { bold: true },
  frontMatter: { dim: true },
  frontMatterLabel: { dim: true, italic: true },
  footnoteRef: { fg: C.brightCyan },
  footnoteLabel: { fg: C.brightCyan, bold: true },
  statusBar: { inverse: true },
  statusKey: { inverse: true, bold: true },
  helpBox: { fg: C.brightBlack },
  helpHeading: { bold: true },
  selection: { inverse: true },
  searchMatch: { fg: C.black, bg: C.yellow },
  searchCurrent: { fg: C.black, bg: C.brightGreen, bold: true },
  hint: { fg: C.black, bg: C.brightCyan, bold: true },
  // Search-result numbers: a hue unused by the match (yellow) and current match (bright green).
  matchLabel: { fg: C.black, bg: C.brightMagenta, bold: true },
  // A number inside a selection keeps the selection's inversion; bold and underline keep it legible.
  matchLabelSelected: { inverse: true, bold: true, underline: true },
  scrollMark: { fg: C.brightYellow, bold: true },
  outlineSelected: { inverse: true, bold: true },
  // Change markers in the first margin cell: normal (not bright) green and red, which keep their
  // contrast on light backgrounds as well as dark ones.
  changeMark: { fg: C.green },
  // The brief highlight of the rows a change touched.
  changeFlash: { fg: C.black, bg: C.green },
  deleteMark: { fg: C.red },
  // `d`: the text of lines HEAD has and the file no longer does.
  removedLine: { fg: C.red },
  // Browse mode's explorer: folders in blue, the file in the viewer in bold cyan, the cursor (while
  // the explorer has the focus) inverted, as the outline's selection is.
  explorerHeader: { bold: true },
  explorerDir: { fg: C.brightBlue },
  explorerHidden: { dim: true },
  // What .gitignore ignores: greyed, keeping a folder's colour.
  explorerIgnored: { dim: true },
  explorerError: { dim: true, italic: true },
  // The changed-files banner under the header ("Only showing changed files").
  explorerNote: { italic: true },
  // A changed file's letter: normal colours, as the change markers use, for light backgrounds too.
  explorerStatus: { M: { fg: C.yellow }, A: { fg: C.green }, D: { fg: C.red }, R: { fg: C.blue } },
  explorerShown: { fg: C.brightCyan, bold: true },
  explorerCursor: { inverse: true, bold: true },
  explorerBorder: { fg: C.brightBlack },
  // The divider while the viewer has the keys, so Tab's effect is visible.
  explorerBorderViewer: { fg: C.cyan },
};

/** Colour for a highlighted token class (see highlight.ts). */
export const codeColors = {
  comment: { dim: true } as Style,
  keyword: { fg: C.magenta } as Style,
  string: { fg: C.green } as Style,
  number: { fg: C.yellow } as Style,
  constant: { fg: C.yellow } as Style,
  function: { fg: C.brightBlue } as Style,
  type: { fg: C.cyan } as Style,
  tag: { fg: C.red } as Style,
  attribute: { fg: C.yellow } as Style,
  invalid: { fg: C.brightRed } as Style,
  markupHeading: { fg: C.brightMagenta, bold: true } as Style,
  markupBold: { bold: true } as Style,
  markupItalic: { italic: true } as Style,
  variable: {} as Style,
};

/** How much of the terminal's background the explorer keeps: about tokyonight's bg_dark and catppuccin's mantle. */
const SIDEBAR_SHADE = 0.8;

/**
 * The explorer's background as an SGR sequence: the terminal's background (`#rrggbb`, as the probe
 * reports it) darkened. Null when the terminal did not say, or its background is black already.
 */
export function sidebarBackground(bg: string | null): string | null {
  if (!bg) return null;
  const m = /^#([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})$/i.exec(bg);
  if (!m) throw new Error(`not a #rrggbb colour: ${bg}`);
  const [r, g, b] = [m[1]!, m[2]!, m[3]!].map(hex => Math.round(parseInt(hex, 16) * SIDEBAR_SHADE));
  if (r === 0 && g === 0 && b === 0) return null;
  return `\x1b[48;2;${r};${g};${b}m`;
}
