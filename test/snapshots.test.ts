import { describe, expect, it } from 'vitest';
import { fixtureFiles, readFixture, render } from './helpers.js';

describe('snapshots', () => {
  for (const name of fixtureFiles()) {
    for (const width of [40, 80, 120]) {
      it(`${name} @${width}`, async () => {
        const lines = await render(readFixture(name), width, false);
        expect(lines.map(l => l.text).join('\n')).toMatchSnapshot();
      });
    }
  }
  it('architecture.md @80 with colour', async () => {
    const lines = await render(readFixture('architecture.md'), 80, true);
    expect(lines.map(l => l.text).join('\n')).toMatchSnapshot();
  });
});
