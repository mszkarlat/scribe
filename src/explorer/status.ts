// The files under the browsed folder that differ from git's HEAD, for the changed-files modes
// (`d` / `D`): staged and unstaged changes plus untracked files, as `git status` reports them.
import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { FILE_LIMIT, gitEnv, runGit } from './files.js';

const execFileAsync = promisify(execFile);

/** Largest file read from HEAD; past it the read fails and the caller says so. */
const HEAD_MAX_BYTES = 16 * 1024 * 1024;

/** Against HEAD: modified, added (untracked, staged or copied), deleted, renamed. */
export type ChangeKind = 'M' | 'A' | 'D' | 'R';

export interface ChangedFile {
  /** Relative to the browsed folder, `/`-separated. */
  path: string;
  kind: ChangeKind;
  /** Its path in HEAD, relative to the repo root (for `git show HEAD:<path>`); absent when HEAD has none. */
  headPath?: string;
}

export interface ChangeList {
  /** Sorted by path. */
  files: ChangedFile[];
  /** The listing limit was reached: there are more changes than listed. */
  partial: boolean;
}

/**
 * What differs from HEAD under `root`; null when `root` is not in a git work tree. Submodules are
 * left out, and git takes no optional lock, so listing never writes `.git/index`.
 */
export async function changedFiles(root: string, signal?: AbortSignal, limit = FILE_LIMIT): Promise<ChangeList | null> {
  // Where `root` sits in the repo ("" at the top, "docs/" below it): status paths are repo-relative.
  const prefix = await runGit(root, ['rev-parse', '--show-prefix'], 1, signal);
  if (!prefix) return null;
  const status = await runGit(root, ['--no-optional-locks', 'status', '--porcelain', '-z', '--untracked-files=all', '--ignore-submodules=all', '--', '.'], limit, signal);
  if (!status) return null;
  const files = parseStatus(status.entries, (prefix.entries[0] ?? '').replace(/\n$/, ''));
  return { files, partial: status.partial };
}

/**
 * A file as HEAD has it: `headPath` is relative to the repo root (`ChangedFile.headPath`). Read as
 * a raw blob (`cat-file`: no textconv or filters run). Throws when git fails or the file is larger
 * than 16 MB.
 */
export async function headSource(root: string, headPath: string): Promise<string> {
  const { stdout } = await execFileAsync('git', ['-c', 'core.fsmonitor=false', 'cat-file', 'blob', `HEAD:${headPath}`], {
    cwd: root, env: gitEnv(), encoding: 'utf8', maxBuffer: HEAD_MAX_BYTES,
  });
  return stdout;
}

/**
 * `git status --porcelain -z` entries ("XY path", a rename or copy followed by its old path as its
 * own entry) as changes against HEAD under `prefix`, the browsed folder's repo-relative path with a
 * trailing slash ("" at the top). Changes that leave nothing different from HEAD are dropped.
 */
export function parseStatus(entries: readonly string[], prefix: string): ChangedFile[] {
  const byPath = new Map<string, ChangedFile>();
  for (let i = 0; i < entries.length; i++) {
    const entry = entries[i]!;
    const x = entry[0];
    const y = entry[1];
    const repoPath = entry.slice(3);
    let oldPath: string | undefined;
    // Renamed or copied in the index (x), or in the work tree (y: a moved file added with `git add -N`).
    if (x === 'R' || x === 'C' || y === 'R' || y === 'C') {
      oldPath = entries[i + 1];
      i++;
      // Cut off by the listing limit before its old path.
      if (oldPath === undefined) break;
    }
    const change = classify(`${x}${y}`, repoPath, oldPath);
    if (!change) continue;
    if (!change.repoPath.startsWith(prefix)) continue;
    const path = change.repoPath.slice(prefix.length);
    // A nested repo is listed as its folder, with a trailing slash: not a file.
    if (path === '' || path.endsWith('/')) continue;
    const file: ChangedFile = { path, kind: change.kind };
    if (change.headPath !== undefined) file.headPath = change.headPath;
    const earlier = byPath.get(path);
    // Deleted from the index but still on disk (`git rm --cached`): listed again as untracked.
    if (earlier?.kind === 'D' && file.kind === 'A') {
      byPath.set(path, { path, kind: 'M', headPath: repoPath });
      continue;
    }
    byPath.set(path, file);
  }
  return [...byPath.values()].sort((a, b) => {
    if (a.path < b.path) return -1;
    if (a.path > b.path) return 1;
    return 0;
  });
}

/** One status entry as a change against HEAD at a repo-relative path; null when nothing differs. */
function classify(xy: string, repoPath: string, oldPath: string | undefined): { repoPath: string; kind: ChangeKind; headPath?: string } | null {
  const modified = { repoPath, kind: 'M' as const, headPath: repoPath };
  const added = { repoPath, kind: 'A' as const };
  const deleted = { repoPath, kind: 'D' as const, headPath: repoPath };
  switch (xy) {
    case '??': return added;
    // Merge conflicts, HEAD being "us": HEAD has the file unless we never had it (UA) or deleted it (DU).
    case 'DD': return deleted;
    case 'AA': case 'AU': case 'UD': case 'UU': return modified;
    case 'UA': case 'DU': return added;
  }
  const [x, y] = xy;
  if (oldPath !== undefined) {
    const copied = x === 'C' || y === 'C';
    // Renamed, then deleted on disk: what HEAD had is gone. Copied, then deleted: nothing differs.
    if (y === 'D') return copied ? null : { repoPath: oldPath, kind: 'D', headPath: oldPath };
    // A copy leaves the original in place: the copy is new.
    if (copied) return added;
    return { repoPath, kind: 'R', headPath: oldPath };
  }
  // Added in the index (x) or with `git add -N` (y); then deleted on disk: nothing differs.
  if (x === 'A' || y === 'A') return y === 'D' ? null : added;
  if (x === 'D' || y === 'D') return deleted;
  return modified;
}
