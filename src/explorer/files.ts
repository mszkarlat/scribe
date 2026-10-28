// Every file under the browsed folder, for the find-a-file box (`o` / `p`). In a git work tree git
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

/** A submodule's entry in git's index: a folder, not a file. */
const GITLINK_MODE = '160000';

/**
 * Git variables that point git at another repo or index. Inherited from a shell or a git hook
 * (`GIT_DIR` is set while one runs), they would list some other repo's files as this folder's.
 */
const REPO_VARIABLES = ['GIT_DIR', 'GIT_WORK_TREE', 'GIT_INDEX_FILE', 'GIT_OBJECT_DIRECTORY', 'GIT_COMMON_DIR'];

/** The environment git runs in: scribe's, without the variables that point git at another repo. */
export function gitEnv(): NodeJS.ProcessEnv {
  const env = { ...process.env };
  for (const name of REPO_VARIABLES) delete env[name];
  return env;
}

/** Aborting `signal` stops the listing (git is killed, the walk ends) and rejects. */
export async function listFiles(root: string, signal: AbortSignal, limit = FILE_LIMIT): Promise<FileList> {
  const fromGit = await gitFiles(root, limit, signal);
  // None from git: the folder may be one git ignores (a package under node_modules), so walk it.
  if (fromGit && fromGit.paths.length) return fromGit;
  return walkFiles(root, limit, signal);
}

/**
 * Tracked files still on disk and untracked files that are not ignored, as git lists them; null
 * when `root` is not in a git work tree (or git is not installed, or refuses a repo owned by
 * someone else). Submodules and nested repos are left out: they are folders, and git does not
 * list what is inside them.
 */
export async function gitFiles(root: string, limit: number, signal?: AbortSignal): Promise<FileList | null> {
  // `--stage` gives each entry's mode: "100644 <hash> 0\tpath".
  const staged = await runGit(root, ['ls-files', '-z', '--stage'], limit, signal);
  if (!staged) return null;
  const deleted = await runGit(root, ['ls-files', '-z', '--deleted'], limit, signal);
  const others = await runGit(root, ['ls-files', '-z', '--others', '--exclude-standard'], limit, signal);
  if (!deleted || !others) return null;
  const gone = new Set(deleted.entries);

  const paths: string[] = [];
  for (const entry of staged.entries) {
    const tab = entry.indexOf('\t');
    const path = entry.slice(tab + 1);
    if (entry.startsWith(GITLINK_MODE) || gone.has(path)) continue;
    // A file in a merge conflict is listed once per stage, one after another.
    if (path === paths[paths.length - 1]) continue;
    paths.push(path);
  }
  for (const path of others.entries) {
    // A nested repo is listed as its folder, with a trailing slash.
    if (!path.endsWith('/')) paths.push(path);
  }
  const partial = staged.partial || others.partial || paths.length > limit;
  return { paths: paths.slice(0, limit), from: 'git', partial };
}

/**
 * What git ignores under `root`: paths relative to it, `/`-separated, a wholly ignored folder as the
 * folder alone (`node_modules`, not its files), and `.` alone when `root` itself is ignored; null
 * when `root` is not in a git work tree. Past `FILE_LIMIT` entries the rest are left out.
 */
export async function ignoredPaths(root: string, signal?: AbortSignal): Promise<Set<string> | null> {
  // Asked first: inside an ignored folder ls-files lists only `./`, or below one fails outright.
  // check-ignore exits 0 when the path is ignored, 1 when it is not.
  const self = await runGit(root, ['check-ignore', '-q', '.'], 1, signal, [0, 1]);
  if (!self) return null;
  if (self.code === 0) return new Set(['.']);
  const run = await runGit(root, ['ls-files', '-z', '--others', '--ignored', '--exclude-standard', '--directory'], FILE_LIMIT, signal);
  if (!run) return null;
  const paths = new Set<string>();
  for (const entry of run.entries) {
    const path = entry.endsWith('/') ? entry.slice(0, -1) : entry;
    // `./`: the browsed folder (not itself ignored) holds only ignored files, which are listed too.
    if (path !== '.') paths.add(path);
  }
  return paths;
}

/**
 * One `git` run's NUL-separated output, at most `limit` entries, and its exit code (one of
 * `accept`); null when there is no work tree.
 */
export async function runGit(root: string, args: string[], limit: number, signal?: AbortSignal, accept: readonly number[] = [0]): Promise<{ entries: string[]; partial: boolean; code: number } | null> {
  const env = gitEnv();
  // The repo is only being browsed: nothing in its config may run a program (core.fsmonitor can).
  const child = spawn('git', ['-c', 'core.fsmonitor=false', ...args], { cwd: root, env, stdio: ['ignore', 'pipe', 'pipe'], ...(signal ? { signal } : {}) });
  const entries: string[] = [];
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
      if (entries.length >= limit) {
        partial = true;
        child.kill();
        return;
      }
      entries.push(p);
    }
  });
  child.stderr.on('data', (chunk: string) => { stderr += chunk; });
  const result = await new Promise<{ code: number | null; signal: NodeJS.Signals | null } | { missing: true }>((resolve, reject) => {
    child.on('error', err => {
      if ((err as NodeJS.ErrnoException).code === 'ENOENT') resolve({ missing: true });
      else reject(err);
    });
    child.on('close', (code, sig) => resolve({ code, signal: sig }));
  });
  // ENOENT is also what a missing `root` gives: the walk then reports it.
  if ('missing' in result) return null;
  if (partial) return { entries, partial: true, code: 0 };
  // Output that is not NUL-separated (`rev-parse --show-prefix`) arrives as one unterminated entry.
  if (rest !== '' && entries.length < limit) entries.push(rest);
  // 128: not a git work tree (or one git will not read).
  if (result.code === 128) return null;
  if (result.code === null || !accept.includes(result.code)) {
    const how = result.signal ? `killed by ${result.signal}` : `exit ${result.code}`;
    throw new Error(`git ${args[0]} failed: ${stderr.trim() || how}`);
  }
  return { entries, partial: false, code: result.code };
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
      // The browsed folder itself unreadable or gone is a fault, reported in the box.
      if (rel === '') throw err;
      // A folder below it that is unreadable, or gone since its parent was read, has no files to
      // find (the explorer shows why when it is opened). Anything else is a fault too.
      const code = (err as NodeJS.ErrnoException).code;
      if (code === 'EACCES' || code === 'EPERM' || code === 'ENOENT' || code === 'ENOTDIR') continue;
      throw err;
    }
    entries.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
    for (const e of entries) {
      const path = rel ? `${rel}/${e.name}` : e.name;
      if (e.isDirectory()) {
        if (!SKIPPED.has(e.name)) queue.push(path);
        continue;
      }
      // Regular files only: a symlink may point at a folder (and is not followed: it could loop),
      // and a pipe or socket has nothing to read.
      if (!e.isFile()) continue;
      if (paths.length >= limit) return { paths, from: 'walk', partial: true };
      paths.push(path);
    }
  }
  return { paths, from: 'walk', partial: false };
}
