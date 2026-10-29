// Content search in browse mode (`/` in the explorer, `s` anywhere): the files under the browsed
// folder that contain a text, and how many lines of each do. Git lists and searches them, so what
// `.gitignore` ignores and binary files are skipped, as the find-a-file box skips them.
import { FILE_LIMIT, runGit } from './files.js';

export interface GrepHit {
  /** Relative to the browsed folder, `/`-separated. */
  path: string;
  /** Lines in the file that contain the text. */
  count: number;
}

export interface GrepResult {
  /** In git's order (by path). */
  hits: GrepHit[];
  /** The listing limit was reached: more files match than listed. */
  partial: boolean;
}

/**
 * Files under `root` containing `text` (plain text, ignoring case), tracked or untracked but not
 * ignored; null when `root` is not in a git work tree. Aborting `signal` kills git and rejects.
 */
export async function grepFiles(root: string, text: string, signal?: AbortSignal, limit = FILE_LIMIT): Promise<GrepResult | null> {
  const args = [
    // Outside a work tree git would otherwise search the folder without git's file list.
    '-c', 'grep.fallbackToNoIndex=false',
    'grep', '--untracked', '-z', '--count', '-I', '--fixed-strings', '--ignore-case', '-e', text,
  ];
  // Exit 1: nothing matched.
  const run = await runGit(root, args, limit, signal, [0, 1]);
  if (!run) return null;
  return { hits: parseGrepCounts(run.entries), partial: run.partial };
}

/**
 * `git grep -z --count` output split on NUL: "path", then "count\npath" for every file after the
 * first, and "count\n" last. A path may hold a newline; a count never does, so each entry is cut
 * at its first one.
 */
export function parseGrepCounts(entries: readonly string[]): GrepHit[] {
  const hits: GrepHit[] = [];
  let path = entries[0];
  for (let i = 1; i < entries.length; i++) {
    const entry = entries[i]!;
    const newline = entry.indexOf('\n');
    const countText = newline < 0 ? entry : entry.slice(0, newline);
    if (path !== undefined && path !== '') hits.push({ path, count: Number(countText) });
    path = newline < 0 ? undefined : entry.slice(newline + 1);
  }
  return hits;
}
