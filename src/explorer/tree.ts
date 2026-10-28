// The explorer's file tree: every entry of a folder (hidden ones too), flattened into the rows
// that are visible. A folder is read when it is opened, or when it is on screen, to see whether it
// holds only one folder: such a chain is one row (`src/explorer`), as in VS Code. With `showOnly`, the entries come from
// a list of files instead of the disk (the changed-files mode), so a deleted file can be listed.
import { readdirSync, statSync } from 'node:fs';
import { dirname, join, relative, sep } from 'node:path';

/** One visible row of the tree. */
export interface TreeRow {
  /** Absolute path (for an `error` row: the folder that could not be read; for a chain of folders: the last). */
  path: string;
  /** The entry's name; for a chain of folders each holding only the next, their names joined with `/`. */
  name: string;
  /** 0 for entries of the root folder. */
  depth: number;
  kind: 'dir' | 'file' | 'error';
  /** A folder that is expanded. */
  open: boolean;
}

/** The filesystem calls the tree makes, injectable for tests. */
export interface TreeFs {
  readdir(path: string): { name: string; isDirectory(): boolean; isSymbolicLink(): boolean }[];
  /** Follows symlinks: whether the target is a folder (throws for a broken link). */
  isDirectory(path: string): boolean;
}

export const nodeFs: TreeFs = {
  readdir: path => readdirSync(path, { withFileTypes: true }),
  isDirectory: path => statSync(path).isDirectory(),
};

interface Entry { name: string; path: string; dir: boolean }

/** Most folders one row stands for: a symlink to a folder above would otherwise chain for ever. */
const MAX_CHAIN = 64;

/** Folders first, then files; each by name, ignoring case, with numbers in numeric order (2 before 10). */
export function compareEntries(a: Entry, b: Entry): number {
  if (a.dir !== b.dir) return a.dir ? -1 : 1;
  return a.name.localeCompare(b.name, undefined, { numeric: true, sensitivity: 'base' }) || (a.name < b.name ? -1 : a.name > b.name ? 1 : 0);
}

export class FileTree {
  /** Folder path → its entries, read once when first opened (until `refresh`). */
  private readonly listings = new Map<string, Entry[] | { error: string }>();
  private readonly expanded = new Set<string>();
  private cache: TreeRow[] | null = null;
  /** Folder path → its entries, built from `showOnly`'s files; null while listing the disk. */
  private only: Map<string, Entry[]> | null = null;

  constructor(readonly root: string, private readonly fs: TreeFs = nodeFs) {}

  /** The visible rows, top to bottom: the root's entries, and the entries of every open folder under its folder. */
  rows(): TreeRow[] {
    if (this.cache) return this.cache;
    const out: TreeRow[] = [];
    // Depth-first without recursion: a deep chain of open folders must not exhaust the stack.
    const stack: { dir: string; depth: number; index: number }[] = [{ dir: this.root, depth: 0, index: 0 }];
    while (stack.length) {
      const top = stack[stack.length - 1]!;
      const listing = this.listing(top.dir);
      if ('error' in listing) {
        if (top.index++ === 0) out.push({ path: top.dir, name: listing.error, depth: top.depth, kind: 'error', open: false });
        else stack.pop();
        continue;
      }
      const e = listing[top.index++];
      if (!e) { stack.pop(); continue; }
      const { path, name } = e.dir ? this.chain(e) : e;
      const open = e.dir && this.expanded.has(path);
      out.push({ path, name, depth: top.depth, kind: e.dir ? 'dir' : 'file', open });
      if (open) stack.push({ dir: path, depth: top.depth + 1, index: 0 });
    }
    this.cache = out;
    return out;
  }

  /** Folder `e`, followed down while each folder holds only one entry and that is a folder. */
  private chain(e: Entry): { path: string; name: string } {
    let path = e.path;
    let name = e.name;
    for (let hops = 0; hops < MAX_CHAIN; hops++) {
      const listing = this.listing(path);
      if ('error' in listing || listing.length !== 1 || !listing[0]!.dir) break;
      path = listing[0]!.path;
      name = `${name}/${listing[0]!.name}`;
    }
    return { path, name };
  }

  private listing(dir: string): Entry[] | { error: string } {
    if (this.only) return this.only.get(dir) ?? [];
    let l = this.listings.get(dir);
    if (l) return l;
    try {
      l = this.fs.readdir(dir).map(d => {
        const path = join(dir, d.name);
        let isDir = d.isDirectory();
        // A symlink is shown as what it points to; a broken one as a file (opening it says why).
        if (d.isSymbolicLink()) { try { isDir = this.fs.isDirectory(path); } catch { isDir = false; } }
        return { name: d.name, path, dir: isDir };
      }).sort(compareEntries);
    } catch (err) {
      const code = (err as NodeJS.ErrnoException).code;
      l = { error: code === 'EACCES' || code === 'EPERM' ? '(permission denied)' : `(cannot read: ${code ?? (err as Error).message})` };
    }
    this.listings.set(dir, l);
    return l;
  }

  isOpen(dir: string): boolean { return this.expanded.has(dir); }

  expand(dir: string): void {
    if (this.expanded.has(dir)) return;
    this.expanded.add(dir);
    this.cache = null;
  }

  collapse(dir: string): void {
    if (!this.expanded.delete(dir)) return;
    this.cache = null;
  }

  /** The folder holding `path`, or null for an entry of the root. */
  parentOf(path: string): string | null {
    const parent = dirname(path);
    return parent === this.root || !this.contains(parent) ? null : parent;
  }

  /** Open every folder between the root and `path`, so its row is visible. */
  reveal(path: string): void {
    for (let p = this.parentOf(path); p; p = this.parentOf(p)) this.expand(p);
  }

  private contains(path: string): boolean {
    const r = relative(this.root, path);
    return r !== '' && !r.startsWith('..' + sep) && r !== '..';
  }

  /**
   * List only `paths` (relative to the root, `/`-separated) and the folders holding them, each
   * folder open when first listed (one closed meanwhile stays closed when listed again); null lists
   * the disk again, the folders opened meanwhile staying open while they exist.
   */
  showOnly(paths: readonly string[] | null): void {
    this.cache = null;
    if (!paths) {
      this.only = null;
      this.forgetDeletedFolders();
      return;
    }
    const before = this.only;
    const only = new Map<string, Entry[]>();
    const add = (dir: string, entry: Entry) => {
      const entries = only.get(dir);
      if (entries) entries.push(entry);
      else only.set(dir, [entry]);
    };
    for (const rel of paths) {
      const parts = rel.split('/');
      let dir = this.root;
      for (let i = 0; i < parts.length; i++) {
        const path = join(dir, parts[i]!);
        const isDir = i < parts.length - 1;
        if (!isDir) add(dir, { name: parts[i]!, path, dir: false });
        else if (!only.has(path)) {
          // A folder is added once, when the first file under it is.
          add(dir, { name: parts[i]!, path, dir: true });
          only.set(path, []);
          if (!before?.has(path)) this.expanded.add(path);
        }
        dir = path;
      }
    }
    for (const entries of only.values()) entries.sort(compareEntries);
    this.only = only;
  }

  /** Listing `showOnly`'s files rather than the disk. */
  get filtered(): boolean { return this.only !== null; }

  /** Read the folders again (files added or removed since); open folders stay open while they exist. */
  refresh(): void {
    this.listings.clear();
    this.cache = null;
    // Listing changed files: the caller lists them again (`showOnly`), deleted folders included.
    if (this.only) return;
    this.forgetDeletedFolders();
  }

  /** A folder deleted meanwhile is forgotten: if it comes back (a checkout), it comes back closed. */
  private forgetDeletedFolders(): void {
    for (const dir of this.expanded) {
      let isDir = false;
      try { isDir = this.fs.isDirectory(dir); } catch { /* gone */ }
      if (!isDir) this.expanded.delete(dir);
    }
  }
}
