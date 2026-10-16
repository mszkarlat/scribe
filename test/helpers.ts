import { readFileSync, readdirSync } from 'node:fs';
import { join } from 'node:path';
import { parseMarkdown, fenceLanguages } from '../src/document.js';
import { Highlighter } from '../src/highlight.js';
import { layout, type Line } from '../src/layout/index.js';
import type { Segment } from '../src/style/text.js';

const FIXTURES = join(import.meta.dirname, 'fixtures');

/** Timing budgets are multiplied by $PERF_SLACK (CI sets 4): a loaded machine is several times slower than a laptop. */
export const budget = (ms: number): number => ms * (Number(process.env['PERF_SLACK']) || 1);
export const fixtureFiles = (): string[] => readdirSync(FIXTURES).filter(f => f.endsWith('.md')).sort();
export const readFixture = (name: string): string => readFileSync(join(FIXTURES, name), 'utf8');

const hl = new Highlighter();

export async function render(source: string, width: number, color = false): Promise<Line[]> {
  const tree = parseMarkdown(source);
  await hl.ensure(fenceLanguages(tree).map(l => hl.resolve(l)).filter((x): x is string => !!x));
  return layout(tree, { width, color, highlight: hl.highlight });
}

export interface SpecExample { section: string; markdown: string }
export const commonmark = (): SpecExample[] => JSON.parse(readFileSync(join(FIXTURES, 'commonmark-spec.json'), 'utf8'));
export const gfm = (): SpecExample[] => JSON.parse(readFileSync(join(FIXTURES, 'gfm-spec.json'), 'utf8'));

/** Strip ANSI escape sequences, for comparing rendered text. */
export function stripAnsi(s: string): string {
  // eslint-disable-next-line no-control-regex
  return s.replace(/\x1b\[[0-9;?]*[A-Za-z]/g, '');
}

/** The text of segments, styles dropped. */
export function segmentsText(segs: readonly Segment[]): string {
  return segs.map(s => s.text).join('');
}
