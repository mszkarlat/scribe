// Tab at the `!` prompt: complete the last word, as a command from $PATH when it is in command
// position, else as a file name. Typing only ever happens at the end of the line, so only the last
// word is completed. Quoted words are left alone: completion escapes with backslashes.
import { readdir, stat } from 'node:fs/promises';
import { delimiter, join, resolve } from 'node:path';

export interface Candidate {
  name: string;
  dir: boolean;
}

/** The word Tab completes: everything after the last unescaped space or shell operator. */
export interface Word {
  /** Where the word starts in the line. */
  start: number;
  /** The word as typed, backslashes included. */
  raw: string;
  /** The word as the shell sees it: backslash escapes removed. */
  value: string;
  /** First word of a command (line start, or after `|`, `;`, `&`, `(`): a program to run. */
  command: boolean;
}

/** Characters that end a word. A redirection target is a file, so `>` and `<` end it as a space does. */
const SPACE = /\s/;
const OPERATOR = new Set(['|', ';', '&', '(']);
const REDIRECT = new Set(['<', '>']);

/** The last word of `line`; null when it is inside quotes, which completion does not handle. */
export function lastWord(line: string): Word | null {
  let start = 0;
  let command = true;
  let quote: string | null = null;
  for (let i = 0; i < line.length; i++) {
    const c = line[i]!;
    if (c === '\\' && quote !== "'") { i++; continue; }
    if (quote) {
      if (c === quote) quote = null;
      continue;
    }
    if (c === "'" || c === '"') { quote = c; continue; }
    if (SPACE.test(c) || REDIRECT.has(c)) {
      if (i > start) command = false;
      start = i + 1;
      continue;
    }
    if (OPERATOR.has(c)) {
      // `&>`, `>&` and `>|` are redirections: the word after them is a file.
      const redirect = (c === '&' && (line[i + 1] === '>' || line[i - 1] === '>')) || (c === '|' && line[i - 1] === '>');
      if (redirect) { start = i + 1; continue; }
      command = true;
      start = i + 1;
    }
  }
  // Inside quotes, or a word with quotes in it: completion only writes backslash escapes.
  const raw = line.slice(start);
  if (quote || /(^|[^\\])['"]/.test(raw)) return null;
  return { start, raw, value: raw.replace(/\\(.)/g, '$1'), command };
}

/** `value` split at its last `/`: the folder part (with the slash) and the name being typed. */
export function splitPath(value: string): { dir: string; base: string } {
  const slash = value.lastIndexOf('/');
  return { dir: value.slice(0, slash + 1), base: value.slice(slash + 1) };
}

/** A name as one shell word: each character the shell treats specially gets a backslash. */
export function escapeWord(name: string): string {
  return name.replace(/[\s'"\\$`!&|;<>(){}[\]*?#~^]/gu, '\\$&');
}

/** The longest start all `names` share, cut between characters (never inside an emoji's pair). */
export function commonPrefix(names: readonly string[]): string {
  if (!names.length) return '';
  let prefix = Array.from(names[0]!);
  for (const name of names) {
    const chars = Array.from(name);
    let n = 0;
    while (n < prefix.length && n < chars.length && prefix[n] === chars[n]) n++;
    prefix = prefix.slice(0, n);
  }
  return prefix.join('');
}

/**
 * Whether Tab offers `name` for the typed `base`: it starts with it, it is hidden only when the
 * base starts with a dot, and it has no control character (a newline cannot be written with a
 * backslash: the shell reads backslash-newline as nothing).
 */
export function offered(name: string, base: string): boolean {
  if (!name.startsWith(base)) return false;
  if (name.startsWith('.') && !base.startsWith('.')) return false;
  return !/\p{Cc}/u.test(name);
}

export interface Completed {
  /** The line with the word completed (unchanged when nothing matches). */
  line: string;
  /** With more than one match, their names (folders with a trailing `/`), to show. */
  matches: string[];
}

/**
 * Complete `word` (the last of `line`) from `candidates`, the entries of the folder it points into
 * or the commands on $PATH. One match is filled in whole, a folder with `/` after it, anything
 * else with a space; several are filled in as far as they agree (see `offered` for which count).
 */
export function completeLine(line: string, word: Word, candidates: readonly Candidate[]): Completed {
  const { base } = splitPath(word.value);
  const rawDir = word.raw.slice(0, word.raw.lastIndexOf('/') + 1);
  const hits = candidates
    .filter(c => offered(c.name, base))
    .sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
  const before = line.slice(0, word.start) + rawDir;
  if (!hits.length) return { line, matches: [] };
  if (hits.length === 1) {
    const hit = hits[0]!;
    return { line: before + escapeWord(hit.name) + (hit.dir ? '/' : ' '), matches: [] };
  }
  const prefix = commonPrefix(hits.map(h => h.name));
  // Only replace the typed word when the shared prefix adds to it: keeps the user's own escapes.
  const completed = prefix.length > base.length ? before + escapeWord(prefix) : line;
  return { line: completed, matches: hits.map(h => (h.dir ? `${h.name}/` : h.name)) };
}

/** `~` or `~/…` at the start of a folder part, as the shell expands it. */
function expandHome(dir: string, home: string | undefined): string {
  if (!home) return dir;
  if (dir === '~') return home;
  if (dir.startsWith('~/')) return join(home, dir.slice(2));
  return dir;
}

/** Errors that mean "nothing to offer here": a folder that is not there (yet) or not readable. */
const NOTHING_HERE = new Set(['ENOENT', 'ENOTDIR', 'EACCES', 'EPERM', 'ELOOP']);

/**
 * The entries of the folder `word` points into (relative to `cwd`) that Tab would offer, symlinks
 * to folders as folders. Only those are looked at: a folder of many links is not stat'ed whole.
 */
export async function fileCandidates(word: Word, cwd: string, home: string | undefined): Promise<Candidate[]> {
  const { dir, base } = splitPath(word.value);
  const folder = resolve(cwd, expandHome(dir, home));
  let entries;
  try {
    entries = await readdir(folder, { withFileTypes: true });
  } catch (err) {
    if (NOTHING_HERE.has((err as NodeJS.ErrnoException).code ?? '')) return [];
    throw err;
  }
  return Promise.all(entries.filter(e => offered(e.name, base)).map(async e => {
    if (!e.isSymbolicLink()) return { name: e.name, dir: e.isDirectory() };
    try {
      return { name: e.name, dir: (await stat(join(folder, e.name))).isDirectory() };
    } catch (err) {
      // A dangling or looping link is offered as a file: a name the user may still want (to rm it).
      const code = (err as NodeJS.ErrnoException).code;
      if (code === 'ENOENT' || code === 'ELOOP') return { name: e.name, dir: false };
      throw err;
    }
  }));
}

/** Every program name in the folders of `path` ($PATH), each once. Not checked for the execute bit. */
export async function commandCandidates(path: string | undefined): Promise<Candidate[]> {
  const names = new Set<string>();
  for (const folder of (path ?? '').split(delimiter)) {
    if (!folder) continue;
    let entries;
    try {
      entries = await readdir(folder, { withFileTypes: true });
    } catch (err) {
      if (NOTHING_HERE.has((err as NodeJS.ErrnoException).code ?? '')) continue;
      throw err;
    }
    for (const e of entries) {
      if (e.isFile() || e.isSymbolicLink()) names.add(e.name);
    }
  }
  return [...names].map(name => ({ name, dir: false }));
}
