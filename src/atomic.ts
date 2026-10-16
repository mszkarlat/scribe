// Private files written whole or not at all: the state file and the diagram cache.
import { randomBytes } from 'node:crypto';
import { mkdirSync, renameSync, rmSync, writeFileSync } from 'node:fs';

/** Create `dir` (and parents) readable by this user only. An existing directory keeps its mode. */
export function ensureDir(dir: string): void {
  mkdirSync(dir, { recursive: true, mode: 0o700 });
}

/**
 * Write `data` to `path` through a temporary file in the same directory and a rename, so a reader
 * (or a second scribe) never sees a partial file. The temporary name is random and the file is
 * created exclusively (`wx`), so a symlink planted at a predictable name in a directory someone
 * else controls is never followed. Mode 0600: the state file lists every document ever read.
 */
export function writeFileAtomic(path: string, data: Buffer | string): void {
  const tmp = `${path}.${randomBytes(6).toString('hex')}.tmp`;
  try {
    writeFileSync(tmp, data, { flag: 'wx', mode: 0o600 });
    renameSync(tmp, path);
  } catch (err) {
    rmSync(tmp, { force: true });
    throw err;
  }
}
