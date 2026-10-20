// Every file under the browsed folder, for the find-a-file box (`p`). In a git work tree git
// lists them, skipping what `.gitignore` ignores (node_modules, build output, caches); elsewhere
// the folders are walked, skipping `.git` and `node_modules`. Either way at most `limit` files.
import { spawn } from 'node:child_process';
import { readdir } from 'node:fs/promises';
import { join } from 'node:path';

export interface FileList {
  /** Paths relative to the browsed folder, `/`-separated. */
  paths: string[];
  from: 'git' | 'walk';
  /** The limit was reached: there are more files than listed. */
  partial: boolean;
}

/** Most files listed: a bound on memory and time for a huge folder (a home folder, a monorepo). */
export const FILE_LIMIT = 50_000;

/** Folders never walked outside a git repo: too large to be worth a search. */
const SKIPPED = new Set(['.git', 'node_modules']);

/** Aborting `signal` stops the listing (git is killed, the walk ends) and rejects. */
export async function listFiles(root: string, signal: AbortSignal, limit = FILE_LIMIT): Promise<FileList> {
  const fromGit = await gitFiles(root, limit, signal);
  // None from git: the folder may be one git ignores (a package under node_modules), so walk it.
  if (fromGit && fromGit.paths.length) return fromGit;
  return walkFiles(root, limit, signal);
}

/**
 * Tracked and untracked files that are not ignored, as git lists them; null when `root` is not
 * in a git work tree (or git is not installed, or refuses a repo owned by someone else).
 */
export async function gitFiles(root: string, limit: number, signal?: AbortSignal): Promise<FileList | null> {
  // The repo is only being browsed: nothing in its config may run a program (core.fsmonitor can).
  const args = ['-c', 'core.fsmonitor=false', 'ls-files', '-z', '--cached', '--others', '--exclude-standard'];
  const child = spawn('git', args, { cwd: root, stdio: ['ignore', 'pipe', 'pipe'], ...(signal ? { signal } : {}) });
  const paths: string[] = [];
  let partial = false;
  let rest = '';
  let stderr = '';
  child.stdout.setEncoding('utf8');
  child.stderr.setEncoding('utf8');
  child.stdout.on('data', (chunk: string) => {
    if (partial) return;
    const parts = (rest + chunk).split('\0');
    rest = parts.pop()!;
    for (const p of parts) {
      // A file in a merge conflict is listed once per stage, one after another.
      if (p === paths[paths.length - 1]) continue;
      if (paths.length >= limit) {
        partial = true;
        child.kill();
        return;
      }
      paths.push(p);
    }
  });
  child.stderr.on('data', (chunk: string) => { stderr += chunk; });
  const result = await new Promise<{ code: number | null } | { missing: true }>((resolve, reject) => {
    child.on('error', err => {
      if ((err as NodeJS.ErrnoException).code === 'ENOENT') resolve({ missing: true });
      else reject(err);
    });
    child.on('close', code => resolve({ code }));
  });
  if ('missing' in result) return null;
  if (partial) return { paths, from: 'git', partial: true };
  // 128: not a git work tree (or one git will not read).
  if (result.code === 128) return null;
  if (result.code !== 0) throw new Error(`git ls-files failed: ${stderr.trim() || `exit ${result.code}`}`);
  return { paths, from: 'git', partial: false };
}

/** Breadth first, so a limit reached leaves out the deepest files rather than whole top folders. */
export async function walkFiles(root: string, limit: number, signal?: AbortSignal): Promise<FileList> {
  const paths: string[] = [];
  const queue: string[] = [''];
  for (let q = 0; q < queue.length; q++) {
    signal?.throwIfAborted();
    const rel = queue[q]!;
    let entries;
    try {
      entries = await readdir(join(root, rel), { withFileTypes: true });
    } catch (err) {
      // An unreadable folder, or one gone since its parent was read, has no files to find (the
      // explorer shows why when it is opened). Anything else is a fault and is reported.
      const code = (err as NodeJS.ErrnoException).code;
      if (code === 'EACCES' || code === 'EPERM' || code === 'ENOENT' || code === 'ENOTDIR') continue;
      throw err;
    }
    entries.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
    for (const e of entries) {
      const path = rel ? `${rel}/${e.name}` : e.name;
      // Symlinked folders are not followed: a link back up would loop.
      if (e.isDirectory()) {
        if (!SKIPPED.has(e.name)) queue.push(path);
        continue;
      }
      if (paths.length >= limit) return { paths, from: 'walk', partial: true };
      paths.push(path);
    }
  }
  return { paths, from: 'walk', partial: false };
}
