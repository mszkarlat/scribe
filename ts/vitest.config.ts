import { defineConfig } from 'vitest/config';
// The 150,000-line layout test takes about 4 s on a laptop; the default 5 s timeout fails on a loaded machine.
export default defineConfig({ test: { include: ['test/**/*.test.ts'], testTimeout: 30_000 } });
