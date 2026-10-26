// The find-a-file box (`o` / `p` in browse mode) and the cd box (`l` in the explorer): a query, the
// files (or folders) whose name contains it, and the selected one. Drawing and keys are the
// viewer's; this holds only the state.
import type { FileList } from './files.js';

/**
 * A name as compared: composed (macOS may store `é` as `e` plus an accent, a typed one is one
 * character) and lower-cased.
 */
export function foldName(name: string): string {
  return name.normalize('NFC').toLowerCase();
}

/**
 * Every folder that holds a listed file, as relative `/`-separated paths, each once, in the order
 * first met. A folder with no listed file in it (empty, or only ignored files) is not offered.
 */
export function folderList(list: FileList): FileList {
  const seen = new Set<string>();
  for (const path of list.paths) {
    for (let at = path.indexOf('/'); at >= 0; at = path.indexOf('/', at + 1)) seen.add(path.slice(0, at));
  }
  return { paths: [...seen], from: list.from, partial: list.partial };
}

/** What the box lists: files to open, or folders to browse (`cd`). */
export type FinderKind = 'file' | 'folder';

export class Finder {
  constructor(readonly kind: FinderKind) {}

  query = '';
  /** Index into `matches` of the selected file. */
  sel = 0;
  /** First match drawn. */
  scroll = 0;
  /** null while the files are being listed. */
  list: FileList | null = null;
  /** Why the files could not be listed. */
  error: string | null = null;
  /** Indices into `list.paths` whose name contains the query, in list order. */
  matches: number[] = [];
  /** Each path's file name, folded once (see `foldName`). */
  private names: string[] = [];

  setList(list: FileList): void {
    this.list = list;
    this.names = list.paths.map(p => foldName(p.slice(p.lastIndexOf('/') + 1)));
    this.filter();
  }

  setQuery(query: string): void {
    this.query = query;
    this.filter();
  }

  /** Move the selection by `delta`, within the matches. */
  move(delta: number): void {
    const last = this.matches.length - 1;
    this.sel = Math.max(0, Math.min(last, this.sel + delta));
  }

  /** The selected file's path, relative to the browsed folder. */
  selected(): string | undefined {
    const i = this.matches[this.sel];
    if (i === undefined || !this.list) return undefined;
    return this.list.paths[i];
  }

  /** Keep the selection within `visible` rows from `scroll`. */
  keepVisible(visible: number): void {
    if (this.sel < this.scroll) this.scroll = this.sel;
    if (this.sel >= this.scroll + visible) this.scroll = this.sel - visible + 1;
    this.scroll = Math.max(0, Math.min(this.scroll, this.matches.length - visible));
  }

  private filter(): void {
    const needle = foldName(this.query);
    const matches: number[] = [];
    this.names.forEach((name, i) => {
      if (name.includes(needle)) matches.push(i);
    });
    this.matches = matches;
    this.sel = 0;
    this.scroll = 0;
  }
}
