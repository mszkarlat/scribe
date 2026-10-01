// Remembered reading positions: the top source line per file, under $XDG_STATE_HOME/scribe/.
// Every error is swallowed: a state file must never stop the reader from opening or quitting.
import { mkdirSync, readFileSync, renameSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { join, resolve } from 'node:path';

const MAX_ENTRIES = 500;

interface StateFile { version: 1; files: Record<string, { line: number; at: number }> }

export function stateDir(env: NodeJS.ProcessEnv = process.env): string {
  const base = env['XDG_STATE_HOME'] || join(homedir(), '.local', 'state');
  return join(base, 'scribe');
}

function read(dir: string): StateFile {
  try {
    const data = JSON.parse(readFileSync(join(dir, 'positions.json'), 'utf8')) as Partial<StateFile>;
    if (data && typeof data.files === 'object' && data.files) return { version: 1, files: data.files };
  } catch { /* missing or corrupt: start empty */ }
  return { version: 1, files: {} };
}

/** The remembered top source line for `file`, or null. */
export function loadPosition(file: string, dir = stateDir()): number | null {
  const entry = read(dir).files[resolve(file)];
  return entry && Number.isInteger(entry.line) && entry.line > 0 ? entry.line : null;
}

/** Remember `line` for `file` (null or 1 forgets it). Written atomically; never throws. */
export function savePosition(file: string, line: number | null, dir = stateDir()): void {
  try {
    const state = read(dir);
    const key = resolve(file);
    if (line === null || line <= 1) delete state.files[key];
    else state.files[key] = { line, at: Date.now() };
    const keys = Object.keys(state.files);
    if (keys.length > MAX_ENTRIES) {
      keys.sort((a, b) => state.files[b]!.at - state.files[a]!.at);
      for (const k of keys.slice(MAX_ENTRIES)) delete state.files[k];
    }
    mkdirSync(dir, { recursive: true });
    const path = join(dir, 'positions.json');
    const tmp = `${path}.${process.pid}.tmp`;
    writeFileSync(tmp, JSON.stringify(state));
    renameSync(tmp, path);
  } catch { /* read-only home, full disk: forget it */ }
}
