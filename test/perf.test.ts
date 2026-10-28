import { describe, expect, it } from 'vitest';
import { parseCode, parseMarkdown } from '../src/document.js';
import { layout } from '../src/layout/index.js';
import { budget, readFixture, render } from './helpers.js';

// Budgets from PLAN.md section 6 (warm process; module import time is measured by spikes/startup-bench.sh).
describe('performance budget', () => {
  it('parse + layout of the architecture file stays under the 200 ms first-paint budget', async () => {
    const source = readFixture('architecture.md');
    await render(source, 100); // warm up
    const t0 = performance.now();
    layout(parseMarkdown(source), { width: 100 });
    expect(performance.now() - t0).toBeLessThan(budget(200));
  });

  it('full re-layout of a 10,000-line file takes under 500 ms', async () => {
    const one = readFixture('architecture.md');
    const source = Array.from({ length: 28 }, () => one).join('\n\n');
    expect(source.split('\n').length).toBeGreaterThan(10_000);
    const tree = parseMarkdown(source);
    layout(tree, { width: 100 }); // warm up
    const t0 = performance.now();
    layout(tree, { width: 100 });
    expect(performance.now() - t0).toBeLessThan(budget(500));
  });

  it('a 6,000-line file with a non-ASCII character on every line lays out under 400 ms', () => {
    // One `━` or `↳` takes a line off the ASCII fast path: its letters must not each be measured afresh.
    const source = Array.from({ length: 6000 }, (_, i) => `  ━━ line ${i}: some plain words after a rule ↳ more`).join('\n');
    const tree = parseCode(source, '');
    layout(tree, { width: 100 }); // warm up
    const t0 = performance.now();
    layout(tree, { width: 100 });
    expect(performance.now() - t0).toBeLessThan(budget(400)); // 1,400 ms before the width cache was used here
  });
});
