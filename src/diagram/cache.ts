// Rendered diagrams, keyed by content hash: in memory for this run, on disk across runs.
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, renameSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { join } from 'node:path';
import { MAX_CELLS } from './kitty.js';

export interface Rendered { png: Buffer; cols: number; rows: number; width: number; height: number }

/** Part of every cache key: bump it when the translator, the SVG pass, the theme or the font choice changes. */
export const CACHE_VERSION = 2;
/** Images kept in memory per run; older ones are read back from disk if asked for again. */
const MEMORY_ENTRIES = 64;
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
  constructor(private readonly dir: string = cacheDir(), private readonly disk = true) {}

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
      if (data.length < 8 || !data.subarray(0, 4).equals(PNG_SIGNATURE)) return undefined;
      const r: Rendered = { cols: m.cols, rows: m.rows, width: m.width!, height: m.height!, png: data };
      this.remember(key, r);
      return r;
    } catch {
      return undefined;
    }
  }

  set(key: string, r: Rendered): void {
    this.remember(key, r);
    if (!this.disk) return;
    try {
      mkdirSync(this.dir, { recursive: true });
      // Written whole or not at all (two readers of one document may render the same key at once).
      const { png: _png, ...meta } = r;
      this.writeAtomic(`${key}.png`, r.png);
      this.writeAtomic(`${key}.json`, JSON.stringify(meta));
    } catch {
      // A cache write failure is never an error for the reader.
    }
  }

  private remember(key: string, r: Rendered): void {
    this.memory.set(key, r);
    if (this.memory.size > MEMORY_ENTRIES) this.memory.delete(this.memory.keys().next().value!);
  }

  private writeAtomic(name: string, data: Buffer | string): void {
    const tmp = join(this.dir, `${name}.${process.pid}.tmp`);
    writeFileSync(tmp, data);
    renameSync(tmp, join(this.dir, name));
  }
}
