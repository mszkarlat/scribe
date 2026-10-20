// The find-a-file box (`p` in browse mode): a query, the files whose name contains it, and the
// selected one. Drawing and keys are the viewer's; this holds only the state.
import type { FileList } from './files.js';

export class Finder {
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
  /** Each path's file name, lower-cased once. */
  private names: string[] = [];

  setList(list: FileList): void {
    this.list = list;
    this.names = list.paths.map(p => p.slice(p.lastIndexOf('/') + 1).toLowerCase());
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
    const needle = this.query.toLowerCase();
    const matches: number[] = [];
    this.names.forEach((name, i) => {
      if (name.includes(needle)) matches.push(i);
    });
    this.matches = matches;
    this.sel = 0;
    this.scroll = 0;
  }
}
