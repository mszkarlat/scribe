// Watch one file and report its new contents, debounced, tolerant of editors that write via rename.
import { readFile } from 'node:fs/promises';
import chokidar, { type FSWatcher } from 'chokidar';

export interface WatchOptions {
  /** Quiet time after the last event before reading (default 50 ms). */
  debounceMs?: number;
  onChange: (source: string) => void;
  onMissing?: () => void;
}

export interface Watcher {
  /** Tell the watcher what is already on screen so an identical write is ignored. */
  prime(source: string): void;
  close(): Promise<void>;
}

export function watchFile(path: string, opts: WatchOptions): Watcher {
  const debounce = opts.debounceMs ?? 50;
  let timer: NodeJS.Timeout | null = null;
  let last: string | null = null;
  let retried = false;

  const read = async () => {
    let source: string;
    try { source = await readFile(path, 'utf8'); }
    catch { opts.onMissing?.(); return; }
    // A truncate-then-write editor leaves the file empty for a moment: give it one more chance.
    if (source === '' && last !== '' && !retried) { retried = true; schedule(150); return; }
    retried = false;
    if (source === last) return;
    last = source;
    opts.onChange(source);
  };
  const schedule = (ms: number) => {
    if (timer) clearTimeout(timer);
    timer = setTimeout(() => { timer = null; void read(); }, ms);
  };

  const watcher: FSWatcher = chokidar.watch(path, { ignoreInitial: true, atomic: true, persistent: true });
  watcher.on('change', () => schedule(debounce));
  watcher.on('add', () => schedule(debounce));
  watcher.on('unlink', () => schedule(debounce * 4));
  watcher.on('error', () => undefined);

  return {
    prime(source: string) { last = source; },
    async close() { if (timer) clearTimeout(timer); await watcher.close(); },
  };
}
