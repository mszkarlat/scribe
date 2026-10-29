// Reading a file that may not be a regular one. Browse mode can put anything on screen (a FIFO,
// a device, a symlink to either), and a plain readFile of a FIFO with no writer blocks forever,
// while opening a device can have effects of its own (a serial port resets the board on it).
import { constants } from 'node:fs';
import { open, stat } from 'node:fs/promises';

export type Regular =
  | { kind: 'text'; source: string; size: number }
  /** Not read: a folder, anything that is not a regular file, or a file over the size limit. */
  | { kind: 'dir' | 'special' | 'large'; size: number };

function kindOf(st: { isDirectory(): boolean; isFile(): boolean; size: number }, maxBytes: number): Regular | null {
  if (st.isDirectory()) return { kind: 'dir', size: st.size };
  if (!st.isFile()) return { kind: 'special', size: st.size };
  if (st.size > maxBytes) return { kind: 'large', size: st.size };
  return null;
}

/**
 * Read `path` as UTF-8 only if it is a regular file of at most `maxBytes`. It is checked by name
 * first, so nothing else is ever opened, then opened without blocking and checked again through
 * the handle, so a FIFO swapped in between cannot hang the reader. Filesystem errors (ENOENT,
 * EACCES ...) are thrown as usual.
 */
export async function readRegular(path: string, maxBytes = Infinity): Promise<Regular> {
  const skip = kindOf(await stat(path), maxBytes);
  if (skip) return skip;
  const fh = await open(path, constants.O_RDONLY | constants.O_NONBLOCK);
  try {
    const st = await fh.stat();
    const swapped = kindOf(st, maxBytes);
    if (swapped) return swapped;
    return { kind: 'text', source: await fh.readFile('utf8'), size: st.size };
  } finally {
    await fh.close();
  }
}
