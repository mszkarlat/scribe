// Remembered reading positions per file, under $XDG_STATE_HOME/scribe/: the exact source line at
// the top (see nav/anchor.ts) and, inside a block, the row offset and the block's height then.
// Every error is swallowed: a state file must never stop the reader from opening or quitting.
import { mkdirSync, readFileSync, renameSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { join, resolve } from 'node:path';

const MAX_ENTRIES = 500;

interface Entry { line: number; row?: number; rows?: number; at: number }
interface StateFile { version: 1; files: Record<string, Entry> }

/** A remembered position: source line, plus the row inside its block (of `rows`). */
export interface SavedPosition { line: number; row: number; rows: number }

const isPlainObject = (v: unknown): v is Record<string, unknown> =>
  typeof v === 'object' && v !== null && !Array.isArray(v) && [Object.prototype, null].includes(Object.getPrototypeOf(v));

export function stateDir(env: NodeJS.ProcessEnv = process.env): string {
  const base = env['XDG_STATE_HOME'] || join(homedir(), '.local', 'state');
  return join(base, 'scribe');
}

function read(dir: string): StateFile {
  try {
    const data = JSON.parse(readFileSync(join(dir, 'positions.json'), 'utf8')) as unknown;
    // Anything but a plain object (an array, null, a string) is treated as empty and overwritten:
    // entries set on an array would be dropped by JSON.stringify, and nothing would ever be saved.
    if (isPlainObject(data) && isPlainObject(data['files'])) return { version: 1, files: data['files'] as StateFile['files'] };
  } catch { /* missing or corrupt: start empty */ }
  return { version: 1, files: {} };
}

/** The remembered position for `file`, or null. Entries from before rows were stored read as row 0. */
export function loadSavedPosition(file: string, dir = stateDir()): SavedPosition | null {
  const entry = read(dir).files[resolve(file)];
  if (!isPlainObject(entry) || !Number.isInteger(entry.line) || entry.line < 1) return null;
  const rows = Number.isInteger(entry.rows) && entry.rows! >= 1 ? entry.rows! : 1;
  const row = Number.isInteger(entry.row) && entry.row! >= 0 && entry.row! < rows ? entry.row! : 0;
  return { line: entry.line, row, rows: row ? rows : 1 };
}

/** The remembered top source line for `file`, or null. */
export function loadPosition(file: string, dir = stateDir()): number | null {
  return loadSavedPosition(file, dir)?.line ?? null;
}

/**
 * Remember a position for `file`: a source line, or a line plus the row inside its block. Null
 * (the very top) forgets it, as does line 1 with no row. Written atomically; never throws.
 */
export function savePosition(file: string, pos: number | SavedPosition | null, dir = stateDir()): void {
  try {
    const state = read(dir);
    const key = resolve(file);
    const p = typeof pos === 'number' ? { line: pos, row: 0, rows: 1 } : pos;
    if (p === null || (p.line <= 1 && !p.row)) delete state.files[key];
    else state.files[key] = p.row > 0 ? { line: p.line, row: p.row, rows: p.rows, at: Date.now() } : { line: p.line, at: Date.now() };
    const keys = Object.keys(state.files);
    if (keys.length > MAX_ENTRIES) {
      // A damaged entry (null, or without `at`) sorts oldest, so it is pruned first instead of throwing.
      const at = (k: string) => { const e: unknown = state.files[k]; return isPlainObject(e) && typeof e['at'] === 'number' ? e['at'] : 0; };
      keys.sort((a, b) => at(b) - at(a));
      for (const k of keys.slice(MAX_ENTRIES)) delete state.files[k];
    }
    mkdirSync(dir, { recursive: true });
    const path = join(dir, 'positions.json');
    const tmp = `${path}.${process.pid}.tmp`;
    writeFileSync(tmp, JSON.stringify(state));
    renameSync(tmp, path);
  } catch { /* read-only home, full disk: forget it */ }
}
