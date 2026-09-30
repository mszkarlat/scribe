// Rendered diagrams, keyed by content hash: in memory for this run, on disk across runs.
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { join } from 'node:path';

export interface Rendered { png: Buffer; cols: number; rows: number; width: number; height: number }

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
      const m = JSON.parse(readFileSync(meta, 'utf8')) as Omit<Rendered, 'png'>;
      const r: Rendered = { ...m, png: readFileSync(png) };
      this.memory.set(key, r);
      return r;
    } catch {
      return undefined;
    }
  }

  set(key: string, r: Rendered): void {
    this.memory.set(key, r);
    if (!this.disk) return;
    try {
      mkdirSync(this.dir, { recursive: true });
      writeFileSync(join(this.dir, `${key}.png`), r.png);
      const { png: _png, ...meta } = r;
      writeFileSync(join(this.dir, `${key}.json`), JSON.stringify(meta));
    } catch {
      // A cache write failure is never an error for the reader.
    }
  }
}
