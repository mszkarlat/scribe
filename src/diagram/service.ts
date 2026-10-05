// The main-thread side of diagram rendering: cache lookups for layout, a worker queue for misses,
// and the Kitty transmissions the viewer must write before painting placeholder rows.
import { Worker } from 'node:worker_threads';
import { DiagramCache, cacheKey, type Rendered } from './cache.js';
import { MAX_CELLS, deleteAllSequence, deleteSequence, transmitSequence } from './kitty.js';
import type { RenderRequest } from './render.js';
import type { WorkerJob, WorkerReply } from './worker.js';

export interface DiagramPlacement { imageId: number; cols: number; rows: number }
export type DiagramStatus =
  | { state: 'ready'; placement: DiagramPlacement }
  | { state: 'pending' }
  | { state: 'failed'; error: string }
  | { state: 'disabled' };

export interface DiagramServiceOptions {
  cellW: number;
  cellH: number;
  colors: { bg: string; fg: string };
  /** Called whenever a render finishes; the viewer re-lays out and paints. */
  onReady: () => void;
  cache?: DiagramCache;
}

interface Entry { key: string; status: DiagramStatus; rendered?: Rendered; imageId?: number; transmitted?: boolean }

export class DiagramService {
  private entries = new Map<string, Entry>();
  private worker: Worker | null = null;
  private jobs = new Map<number, string>();
  private nextJob = 1;
  private nextImage = 1;
  private readonly cache: DiagramCache;
  /** Image ids the last layout referenced, so unused images can be freed. */
  private inUse = new Set<number>();
  private sentIds = new Set<number>();

  constructor(private readonly opts: DiagramServiceOptions) {
    this.cache = opts.cache ?? new DiagramCache();
  }

  /** Synchronous lookup for layout. A miss enqueues a render and reports `pending`. */
  status(source: string, maxCols: number): DiagramStatus {
    maxCols = Math.min(maxCols, MAX_CELLS);
    const key = cacheKey({ source, colors: this.opts.colors, maxCols, cellW: this.opts.cellW, cellH: this.opts.cellH });
    let entry = this.entries.get(key);
    if (!entry) {
      const cached = this.cache.get(key);
      if (cached) entry = this.ready(key, cached);
      else {
        entry = { key, status: { state: 'pending' } };
        this.entries.set(key, entry);
        this.enqueue(key, { source, colors: this.opts.colors, maxCols, cellW: this.opts.cellW, cellH: this.opts.cellH });
      }
    }
    if (entry.status.state === 'ready') this.inUse.add(entry.status.placement.imageId);
    return entry.status;
  }

  /** Call before a layout pass; images not referenced by the new layout are released afterwards. */
  beginLayout(): void { this.inUse.clear(); }

  /** Escape sequences to write before the next frame: new transmissions and releases. */
  pendingSequences(): string {
    let out = '';
    for (const e of this.entries.values()) {
      if (e.status.state !== 'ready' || e.transmitted || !e.rendered || e.imageId === undefined) continue;
      if (!this.inUse.has(e.imageId)) continue;
      out += transmitSequence(e.imageId, e.rendered.png, e.rendered.cols, e.rendered.rows);
      e.transmitted = true;
      this.sentIds.add(e.imageId);
    }
    for (const id of [...this.sentIds]) {
      if (this.inUse.has(id)) continue;
      out += deleteSequence(id);
      this.sentIds.delete(id);
      for (const e of this.entries.values()) if (e.imageId === id) e.transmitted = false;
    }
    return out;
  }

  /**
   * The terminal lost its images (the viewer deleted them before handing the terminal to an
   * editor, which may also have cleared them): transmit every image again before the next frame.
   */
  forgetTransmissions(): void {
    for (const e of this.entries.values()) e.transmitted = false;
    this.sentIds.clear();
  }

  /** Free every image in the terminal and stop the worker. */
  async close(): Promise<string> {
    await this.worker?.terminate();
    this.worker = null;
    return this.sentIds.size ? deleteAllSequence : '';
  }

  private ready(key: string, rendered: Rendered): Entry {
    const imageId = this.nextImage++;
    const entry: Entry = { key, rendered, imageId, status: { state: 'ready', placement: { imageId, cols: rendered.cols, rows: rendered.rows } } };
    this.entries.set(key, entry);
    return entry;
  }

  private enqueue(key: string, request: RenderRequest): void {
    const id = this.nextJob++;
    this.jobs.set(id, key);
    this.getWorker().postMessage({ id, request } satisfies WorkerJob);
  }

  private getWorker(): Worker {
    if (this.worker) return this.worker;
    const ext = import.meta.url.endsWith('.ts') ? 'ts' : 'js';
    const w = new Worker(new URL(`./worker.${ext}`, import.meta.url));
    w.unref();
    w.on('message', (reply: WorkerReply) => {
      const key = this.jobs.get(reply.id);
      this.jobs.delete(reply.id);
      if (!key) return;
      if (reply.ok) {
        const rendered: Rendered = { png: Buffer.from(reply.png.buffer, reply.png.byteOffset, reply.png.byteLength), cols: reply.cols, rows: reply.rows, width: reply.width, height: reply.height };
        this.cache.set(key, rendered);
        this.ready(key, rendered);
      } else {
        this.entries.set(key, { key, status: { state: 'failed', error: reply.error } });
      }
      this.opts.onReady();
    });
    w.on('error', (err) => {
      for (const key of this.jobs.values()) this.entries.set(key, { key, status: { state: 'failed', error: err.message } });
      this.jobs.clear();
      this.worker = null;
      this.opts.onReady();
    });
    this.worker = w;
    return w;
  }
}
