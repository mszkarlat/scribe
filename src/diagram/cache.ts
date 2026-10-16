// Rendered diagrams, keyed by content hash: in memory for this run, on disk across runs.
import { createHash } from 'node:crypto';
import { existsSync, readdirSync, readFileSync, rmSync, statSync, utimesSync } from 'node:fs';
import { homedir } from 'node:os';
import { join } from 'node:path';
import { MAX_CELLS, MAX_PNG_BYTES } from './kitty.js';
import { ensureDir, writeFileAtomic } from '../atomic.js';

export interface Rendered { png: Buffer; cols: number; rows: number; width: number; height: number }

/** Part of every cache key: bump it when the translator, the SVG pass, the theme or the font choice changes. */
export const CACHE_VERSION = 3;
/** Images kept in memory per run; older ones are read back from disk if asked for again. */
const MEMORY_ENTRIES = 64;
/** The disk cache is pruned to this many images and this many bytes, least recently used first. */
const DISK_ENTRIES = 256;
const DISK_BYTES = 200 * 1024 * 1024;
const PNG_SIGNATURE = Buffer.from([0x89, 0x50, 0x4e, 0x47]);

/** A cell count the placeholder table can address; anything else in a cache file is damage. */
const validCells = (n: unknown): n is number => Number.isInteger(n) && (n as number) >= 1 && (n as number) <= MAX_CELLS;

export function cacheDir(): string {
  const base = process.env['XDG_CACHE_HOME'] || join(homedir(), '.cache');
  return join(base, 'scribe');
}

export function cacheKey(parts: unknown): string {
  return createHash('sha1').update(JSON.stringify(parts)).digest('hex');
}

export class DiagramCache {
  private memory = new Map<string, Rendered>();
  constructor(
    private readonly dir: string = cacheDir(),
    private readonly disk = true,
    private readonly limits = { entries: DISK_ENTRIES, bytes: DISK_BYTES },
  ) {}

  get(key: string): Rendered | undefined {
    const hit = this.memory.get(key);
    if (hit) return hit;
    if (!this.disk) return undefined;
    try {
      const meta = join(this.dir, `${key}.json`);
      const png = join(this.dir, `${key}.png`);
      if (!existsSync(meta) || !existsSync(png)) return undefined;
      const m = JSON.parse(readFileSync(meta, 'utf8')) as Partial<Omit<Rendered, 'png'>>;
      const data = readFileSync(png);
      // A damaged or tampered file must read as a miss, never as a layout that throws.
      if (!validCells(m.cols) || !validCells(m.rows) || !Number.isFinite(m.width) || !Number.isFinite(m.height)) return undefined;
      if (data.length < 8 || data.length > MAX_PNG_BYTES || !data.subarray(0, 4).equals(PNG_SIGNATURE)) return undefined;
      const r: Rendered = { cols: m.cols, rows: m.rows, width: m.width!, height: m.height!, png: data };
      this.remember(key, r);
      try { const now = new Date(); utimesSync(png, now, now); } catch { /* read-only cache: pruned by write time instead */ }
      return r;
    } catch {
      return undefined;
    }
  }

  set(key: string, r: Rendered): void {
    this.remember(key, r);
    if (!this.disk) return;
    try {
      ensureDir(this.dir);
      // Written whole or not at all (two readers of one document may render the same key at once).
      const { png: _png, ...meta } = r;
      writeFileAtomic(join(this.dir, `${key}.png`), r.png);
      writeFileAtomic(join(this.dir, `${key}.json`), JSON.stringify(meta));
      this.prune();
    } catch {
      // A cache write failure is never an error for the reader.
    }
  }

  /**
   * Keep the disk cache bounded: every width, theme and edit of a diagram adds an image, and
   * nothing else removes one. Leftovers go too: a temporary file from a process killed mid-write,
   * and a `.json` whose image is gone. Another scribe may be pruning at the same time, so a file
   * that has gone between the listing and its stat is skipped, not an error.
   */
  private prune(): void {
    const files: { n: string; used: number; size: number }[] = [];
    const jsons: string[] = [];
    const stale = Date.now() - 60_000;
    for (const n of readdirSync(this.dir)) {
      try {
        const st = statSync(join(this.dir, n));
        if (n.endsWith('.png')) files.push({ n, used: st.mtimeMs, size: st.size });
        else if (n.endsWith('.json')) jsons.push(n);
        else if (n.endsWith('.tmp') && st.mtimeMs < stale) rmSync(join(this.dir, n), { force: true });
      } catch { /* pruned by another process */ }
    }
    const pngs = new Set(files.map(f => f.n));
    for (const j of jsons) if (!pngs.has(j.replace(/\.json$/, '.png'))) rmSync(join(this.dir, j), { force: true });
    let count = files.length;
    let bytes = files.reduce((sum, f) => sum + f.size, 0);
    if (count <= this.limits.entries && bytes <= this.limits.bytes) return;
    files.sort((a, b) => a.used - b.used);
    for (const f of files) {
      if (count <= this.limits.entries && bytes <= this.limits.bytes) break;
      rmSync(join(this.dir, f.n), { force: true });
      rmSync(join(this.dir, f.n.replace(/\.png$/, '.json')), { force: true });
      count--; bytes -= f.size;
    }
  }

  private remember(key: string, r: Rendered): void {
    this.memory.set(key, r);
    if (this.memory.size > MEMORY_ENTRIES) this.memory.delete(this.memory.keys().next().value!);
  }
}
