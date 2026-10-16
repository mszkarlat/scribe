import { afterEach, describe, expect, it } from 'vitest';
import { mkdtempSync, writeFileSync, renameSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { watchFile, type Watcher } from '../src/watch.js';

const dirs: string[] = [];
const watchers: Watcher[] = [];
afterEach(async () => {
  for (const w of watchers.splice(0)) await w.close();
  for (const d of dirs.splice(0)) rmSync(d, { recursive: true, force: true });
});

function setup(initial: string) {
  const dir = mkdtempSync(join(tmpdir(), 'scribe-watch-'));
  dirs.push(dir);
  const file = join(dir, 'doc.md');
  writeFileSync(file, initial);
  const changes: string[] = [];
  let resolveNext: ((s: string) => void) | null = null;
  const w = watchFile(file, { onChange: s => { changes.push(s); resolveNext?.(s); resolveNext = null; } });
  w.prime(initial);
  watchers.push(w);
  const next = (ms = 2000) => new Promise<string>((resolve, reject) => {
    resolveNext = resolve;
    setTimeout(() => reject(new Error(`no change within ${ms} ms`)), ms).unref();
  });
  return { file, dir, changes, next };
}

const settle = (ms: number) => new Promise(r => setTimeout(r, ms));

describe('watchFile', () => {
  it('reports the new contents after an in-place write', async () => {
    const { file, next } = setup('# one\n');
    await settle(200); // chokidar needs a moment to start watching
    const p = next();
    writeFileSync(file, '# two\n');
    expect(await p).toBe('# two\n');
  });

  it('copes with editors that write a temp file and rename it over the original', async () => {
    const { file, dir, next } = setup('# one\n');
    await settle(200);
    const p = next();
    const tmp = join(dir, 'doc.md.tmp');
    writeFileSync(tmp, '# renamed\n');
    renameSync(tmp, file);
    expect(await p).toBe('# renamed\n');
  });

  it('skips the empty moment of a truncate-then-write editor', async () => {
    const { file, next, changes } = setup('# one\n');
    await settle(200);
    const p = next();
    writeFileSync(file, '');
    await settle(100); // past the 50 ms debounce (so the empty read happens) and within the 150 ms retry
    writeFileSync(file, '# filled\n');
    expect(await p).toBe('# filled\n');
    expect(changes).not.toContain('');
  });

  // Review fix (2026-10-16): a write before chokidar was ready was never reported.
  it('reports a write made before watching had begun', async () => {
    const { file, next } = setup('# one\n');
    const p = next();
    writeFileSync(file, '# two\n'); // synchronously: the watcher cannot be ready yet
    expect(await p).toBe('# two\n');
  });

  it('ignores a write that leaves the contents unchanged', async () => {
    const { file, changes } = setup('# one\n');
    await settle(200);
    writeFileSync(file, '# one\n');
    await settle(300);
    expect(changes).toEqual([]);
  });
});
