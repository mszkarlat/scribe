// Loading a file picked in the explorer. Any file can be picked, so what cannot be shown as text
// (a binary, a huge file, a pipe, an unreadable file) becomes a one-line notice in the viewer
// instead of an error: browsing never stops on a file.
import { lstat } from 'node:fs/promises';
import { readRegular } from '../readfile.js';
import type { Root } from 'mdast';
import { parseFile } from '../document.js';

/** Files larger than this are not previewed until asked for (`r`): every preview lays the whole file out. */
export const PREVIEW_MAX_BYTES = 2 * 1024 * 1024;
/** A NUL in the first this-many characters marks a binary file, as git and grep decide. */
const SNIFF = 8000;

export interface Loaded {
  tree: Root;
  /** The text shown, diffed against on changes; '' for a notice. */
  source: string;
  /** False for a notice: nothing to watch, edit-reload or remember a position in. */
  text: boolean;
}

/** A notice in the viewer: one italic line, built as a tree so nothing in it is read as markdown. */
export function notice(message: string): Loaded {
  const tree: Root = { type: 'root', children: [{ type: 'paragraph', children: [{ type: 'emphasis', children: [{ type: 'text', value: message }] }] }] };
  return { tree, source: '', text: false };
}

/** 1.5 KB, 3.2 MB: a size for a notice. */
export function formatSize(bytes: number): string {
  if (bytes < 1000) return `${bytes} bytes`;
  const units = ['KB', 'MB', 'GB', 'TB'];
  let n = bytes / 1024;
  let u = 0;
  // Never four digits: promote on the rounded value, so 1000 MB is "1.0 GB", not "1000 MB".
  while (Math.round(n) >= 1000 && u < units.length - 1) { n /= 1024; u++; }
  return `${n < 10 ? n.toFixed(1) : Math.round(n)} ${units[u]}`;
}

export function looksBinary(source: string): boolean {
  return source.slice(0, SNIFF).includes('\0');
}

/** Contents read from disk, as shown: a binary becomes a notice. */
export function fromSource(path: string, source: string, bytes: number): Loaded {
  if (looksBinary(source)) return notice(`binary file (${formatSize(bytes)}), not shown`);
  return { tree: parseFile(path, source), source, text: true };
}

/**
 * Load `path` for the viewer. Never throws. Only a regular file is opened and read (see
 * `readRegular`: a device or FIFO is never opened); past `maxBytes` the file is not read at all.
 */
export async function loadFile(path: string, maxBytes = PREVIEW_MAX_BYTES): Promise<Loaded> {
  try {
    const r = await readRegular(path, maxBytes);
    switch (r.kind) {
      case 'dir': return notice('a folder: open it in the explorer');
      case 'special': return notice('not a regular file (a device, socket or pipe), not shown');
      case 'large': return notice(`large file (${formatSize(r.size)}), not shown: press r to show it`);
      case 'text': return fromSource(path, r.source, r.size);
    }
  } catch (err) {
    const e = err as NodeJS.ErrnoException;
    if (e.code === 'ENOENT') {
      const link = await lstat(path).then(s => s.isSymbolicLink(), () => false);
      return notice(link ? 'a broken symbolic link: its target does not exist' : 'this file no longer exists');
    }
    if (e.code === 'EACCES' || e.code === 'EPERM') return notice('cannot read this file: permission denied');
    return notice(`cannot read this file: ${e.code ?? e.message}`);
  }
}
