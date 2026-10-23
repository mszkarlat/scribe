// `m`: one line about a file or folder, as `ls -la` gives it: type and permissions, owner and
// group, size (a folder's: how many entries it has), when it was last changed, and the name (a
// symlink's with where it points).
import { lstat, readdir, readFile, readlink } from 'node:fs/promises';
import { userInfo } from 'node:os';
import { basename } from 'node:path';
import { formatSize } from './load.js';

export interface Meta {
  name: string;
  /** `st_mode`: the file type and permission bits. */
  mode: number;
  owner: string;
  group: string;
  size: number;
  mtime: Date;
  /** A folder: how many entries it holds (hidden ones too); null when it cannot be read. */
  entries: number | null;
  /** A symlink: what it points to. */
  link: string | null;
}

/** The type letter ls shows first: `d` folder, `l` symlink, `-` file, and the rarer kinds. */
function typeLetter(mode: number): string {
  switch (mode & 0o170000) {
    case 0o040000: return 'd';
    case 0o120000: return 'l';
    case 0o020000: return 'c';
    case 0o060000: return 'b';
    case 0o010000: return 'p';
    case 0o140000: return 's';
    default: return '-';
  }
}

/** `drwxr-xr-x`, as ls writes it: setuid / setgid as `s` (`S` without execute), sticky as `t` (`T`). */
export function formatMode(mode: number): string {
  const triple = (shift: number, special: boolean, letter: string): string => {
    const bits = (mode >> shift) & 0o7;
    const r = bits & 0o4 ? 'r' : '-';
    const w = bits & 0o2 ? 'w' : '-';
    const exec = (bits & 0o1) !== 0;
    let x = exec ? 'x' : '-';
    if (special) x = exec ? letter : letter.toUpperCase();
    return r + w + x;
  };
  return typeLetter(mode)
    + triple(6, (mode & 0o4000) !== 0, 's')
    + triple(3, (mode & 0o2000) !== 0, 's')
    + triple(0, (mode & 0o1000) !== 0, 't');
}

const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
/** ls shows the time for changes in the last six months (or the future), the year for older ones. */
const RECENT_MS = 182 * 24 * 60 * 60 * 1000;

/** `Oct 23 14:10`, or `Oct 23  2025` for a change more than six months ago, in local time. */
export function formatTime(when: Date, now: Date): string {
  const day = `${MONTHS[when.getMonth()]} ${String(when.getDate()).padStart(2, ' ')}`;
  const age = now.getTime() - when.getTime();
  if (age < 0 || age > RECENT_MS) return `${day}  ${when.getFullYear()}`;
  const hh = String(when.getHours()).padStart(2, '0');
  const mm = String(when.getMinutes()).padStart(2, '0');
  return `${day} ${hh}:${mm}`;
}

/** A file's size, or a folder's count of entries. */
function sizeText(meta: Meta): string {
  if ((meta.mode & 0o170000) !== 0o040000) return formatSize(meta.size);
  if (meta.entries === null) return 'unreadable';
  return `${meta.entries} ${meta.entries === 1 ? 'entry' : 'entries'}`;
}

function nameText(meta: Meta): string {
  return meta.link === null ? meta.name : `${meta.name} -> ${meta.link}`;
}

/** The line `m` shows when there is no explorer strip to show it in. */
export function metaLine(meta: Meta, now: Date): string {
  return [formatMode(meta.mode), meta.owner, meta.group, sizeText(meta), formatTime(meta.mtime, now), nameText(meta)].join('  ');
}

/** Rows in the explorer's info strip: one value each, to fit its narrow column. */
export const META_ROWS = 5;

/** The info strip's rows: the name (and a symlink's target), permissions, owner and group, size, time. */
export function metaRows(meta: Meta, now: Date): string[] {
  return [nameText(meta), formatMode(meta.mode), `${meta.owner} ${meta.group}`, sizeText(meta), formatTime(meta.mtime, now)];
}

/** `name:x:id:...` lines (/etc/passwd, /etc/group) as id → name; empty when the file is not there. */
async function readIdNames(path: string): Promise<Map<number, string>> {
  let text: string;
  try {
    text = await readFile(path, 'utf8');
  } catch (err) {
    if ((err as NodeJS.ErrnoException).code === 'ENOENT') return new Map();
    throw err;
  }
  const names = new Map<number, string>();
  for (const line of text.split('\n')) {
    if (line.startsWith('#')) continue;
    const [name, , id] = line.split(':');
    const n = Number(id);
    if (name && Number.isInteger(n) && !names.has(n)) names.set(n, name);
  }
  return names;
}

/** /etc/passwd and /etc/group, read once: the strip looks a row up on every cursor move. */
let idFiles: Promise<[Map<number, string>, Map<number, string>]> | null = null;

/**
 * Owner and group names, as ls finds them: the user running scribe by name, others and groups from
 * /etc/passwd and /etc/group (on macOS most accounts are only in its directory service, so another
 * user's id may show as a number).
 */
async function idNames(uid: number, gid: number): Promise<{ owner: string; group: string }> {
  const me = userInfo();
  idFiles ??= Promise.all([readIdNames('/etc/passwd'), readIdNames('/etc/group')]);
  let users: Map<number, string>;
  let groups: Map<number, string>;
  try {
    [users, groups] = await idFiles;
  } catch (err) {
    idFiles = null; // tried again next time
    throw err;
  }
  const owner = uid === me.uid ? me.username : users.get(uid) ?? String(uid);
  return { owner, group: groups.get(gid) ?? String(gid) };
}

/** What `m` shows about `path`: the entry itself, as ls -la does (a symlink is not followed). */
export async function readMeta(path: string): Promise<Meta> {
  const st = await lstat(path);
  const { owner, group } = await idNames(st.uid, st.gid);
  let entries: number | null = null;
  if (st.isDirectory()) {
    try {
      entries = (await readdir(path)).length;
    } catch (err) {
      const code = (err as NodeJS.ErrnoException).code;
      if (code !== 'EACCES' && code !== 'EPERM') throw err;
    }
  }
  const link = st.isSymbolicLink() ? await readlink(path) : null;
  return { name: basename(path) || path, mode: st.mode, owner, group, size: st.size, mtime: st.mtime, entries, link };
}
