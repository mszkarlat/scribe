// Watch one file and report its new contents, debounced, tolerant of editors that write via rename.
import { readFile } from 'node:fs/promises';
import chokidar, { type FSWatcher } from 'chokidar';

export interface WatchOptions {
  /** Quiet time after the last event before reading (default 50 ms). */
  debounceMs?: number;
  onChange: (source: string) => void;
  /** The file could not be read, or watching it failed: a message worded for the status bar. */
  onError?: (message: string) => void;
}

export interface Watcher {
  /** Tell the watcher what is already on screen so an identical write is ignored. */
  prime(source: string): void;
  close(): Promise<void>;
}

/** The status for a watched file that could not be read back. */
export function readProblem(err: NodeJS.ErrnoException): string {
  return err.code === 'ENOENT' ? 'file missing, keeping last render' : `cannot read the file (${err.code ?? err.message}), keeping last render`;
}

export function watchFile(path: string, opts: WatchOptions): Watcher {
  const debounce = opts.debounceMs ?? 50;
  let timer: NodeJS.Timeout | null = null;
  let last: string | null = null;
  let retried = false;
  let generation = 0;

  const read = async () => {
    // Reads are not serialised; only the newest one may report, or an older read landing last
    // would put stale contents on screen.
    const mine = ++generation;
    let source: string;
    try { source = await readFile(path, 'utf8'); }
    catch (err) { if (mine === generation) opts.onError?.(readProblem(err as NodeJS.ErrnoException)); return; }
    if (mine !== generation) return;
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
  // A write between the caller's own read and the watcher starting would otherwise be missed:
  // read once when watching begins. `prime()` is called before 'ready' fires, so an unchanged
  // file reports nothing.
  watcher.on('ready', () => schedule(debounce));
  watcher.on('error', (err) => opts.onError?.(`watching failed (${(err as NodeJS.ErrnoException).code ?? (err as Error).message}); r reloads by hand`));

  return {
    prime(source: string) { last = source; },
    async close() { if (timer) clearTimeout(timer); await watcher.close(); },
  };
}
