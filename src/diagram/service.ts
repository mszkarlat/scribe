// The main-thread side of diagram rendering: cache lookups for layout, a worker queue for misses,
// and the Kitty transmissions the viewer must write before painting placeholder rows.
import { Worker } from 'node:worker_threads';
import { DiagramCache, cacheKey, CACHE_VERSION, type Rendered } from './cache.js';
import { MAX_CELLS, deleteSequence, transmitSequence } from './kitty.js';
import type { RenderRequest } from './render.js';
import type { WorkerJob, WorkerReply } from './worker.js';

export interface DiagramPlacement { imageId: number; cols: number; rows: number }
export type DiagramStatus =
  | { state: 'ready'; placement: DiagramPlacement }
  | { state: 'pending' }
  | { state: 'failed'; error: string };

export interface DiagramServiceOptions {
  cellW: number;
  cellH: number;
  colors: { bg: string; fg: string };
  /** Called whenever a render finishes; the viewer re-lays out and paints. */
  onReady: () => void;
  cache?: DiagramCache;
  /** How long one render may take before it is given up (default 20 s). */
  timeoutMs?: number;
}

interface Entry { key: string; status: DiagramStatus; rendered?: Rendered; imageId?: number; transmitted?: boolean }
interface Job { id: number; key: string; request: RenderRequest }

/** Entries kept in memory: beyond this, rendered images the last layout did not show are dropped. */
const MAX_ENTRIES = 64;
const DEFAULT_TIMEOUT_MS = 20_000;

export class DiagramService {
  private entries = new Map<string, Entry>();
  private worker: Worker | null = null;
  /** Renders waiting their turn, and the one the worker is busy with. One at a time: the layout is CPU-bound. */
  private queue: Job[] = [];
  private current: { job: Job; timer: NodeJS.Timeout } | null = null;
  private nextJob = 1;
  private nextImage = 1;
  private readonly cache: DiagramCache;
  /** Image ids the last layout referenced, so unused images can be freed. */
  private inUse = new Set<number>();
  private sentIds = new Set<number>();
  private closed = false;

  constructor(private readonly opts: DiagramServiceOptions) {
    this.cache = opts.cache ?? new DiagramCache();
  }

  /** Synchronous lookup for layout. A miss enqueues a render and reports `pending`. */
  status(source: string, maxCols: number): DiagramStatus {
    maxCols = Math.min(maxCols, MAX_CELLS);
    const request: RenderRequest = { source, colors: this.opts.colors, maxCols, cellW: this.opts.cellW, cellH: this.opts.cellH };
    const key = cacheKey({ v: CACHE_VERSION, ...request });
    let entry = this.entries.get(key);
    if (!entry) {
      const cached = this.cache.get(key);
      if (cached) entry = this.ready(key, cached);
      else {
        entry = { key, status: { state: 'pending' } };
        this.entries.set(key, entry);
        this.enqueue(key, request);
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
    this.evict();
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

  /** Stop the worker and drop the queue. (The viewer deletes the images when it leaves the screen.) */
  async close(): Promise<void> {
    this.closed = true;
    this.queue = [];
    this.stopCurrent();
    await this.worker?.terminate();
    this.worker = null;
  }

  private ready(key: string, rendered: Rendered): Entry {
    const imageId = this.nextImage++;
    const entry: Entry = { key, rendered, imageId, status: { state: 'ready', placement: { imageId, cols: rendered.cols, rows: rendered.rows } } };
    this.entries.set(key, entry);
    return entry;
  }

  /** Drop rendered images the last layout did not show, oldest first, once there are many (a long live-reload session). */
  private evict(): void {
    if (this.entries.size <= MAX_ENTRIES) return;
    for (const [key, e] of this.entries) {
      if (this.entries.size <= MAX_ENTRIES) break;
      if (e.status.state === 'pending' || (e.imageId !== undefined && this.inUse.has(e.imageId))) continue;
      this.entries.delete(key);
    }
  }

  private enqueue(key: string, request: RenderRequest): void {
    if (this.closed) return;
    // A render of the same fence at another width (a drag-resize) is stale before it starts: drop
    // it, and forget its entry so that width is rendered afresh if it is ever asked for again.
    this.queue = this.queue.filter(j => {
      if (j.request.source !== request.source) return true;
      this.entries.delete(j.key);
      return false;
    });
    this.queue.push({ id: this.nextJob++, key, request });
    this.pump();
  }

  /** Send the next job to the worker, if it is idle. */
  private pump(): void {
    if (this.current || this.closed) return;
    const job = this.queue.shift();
    if (!job) return;
    const timer = setTimeout(() => this.timedOut(job), this.opts.timeoutMs ?? DEFAULT_TIMEOUT_MS);
    timer.unref();
    this.current = { job, timer };
    this.getWorker().postMessage({ id: job.id, request: job.request } satisfies WorkerJob);
  }

  private stopCurrent(): Job | null {
    if (!this.current) return null;
    clearTimeout(this.current.timer);
    const { job } = this.current;
    this.current = null;
    return job;
  }

  private finish(job: Job, status: DiagramStatus, rendered?: Rendered): void {
    if (rendered) this.ready(job.key, rendered);
    else this.entries.set(job.key, { key: job.key, status });
    this.opts.onReady();
  }

  /** A render that never returns (beautiful-mermaid's layout is super-linear in the edge count): give it up and start over. */
  private timedOut(job: Job): void {
    if (this.current?.job !== job) return;
    this.stopCurrent();
    const w = this.worker;
    this.worker = null;
    void w?.terminate();
    this.finish(job, { state: 'failed', error: `gave up after ${Math.round((this.opts.timeoutMs ?? DEFAULT_TIMEOUT_MS) / 1000)} s (too many edges to lay out)` });
    this.pump();
  }

  /** The worker died outside a job's own error handling (out of memory, a native crash): only the job it was on fails. */
  private workerDied(message: string): void {
    this.worker = null;
    const job = this.stopCurrent();
    if (job) this.finish(job, { state: 'failed', error: message });
    this.pump();
  }

  private getWorker(): Worker {
    if (this.worker) return this.worker;
    const ext = import.meta.url.endsWith('.ts') ? 'ts' : 'js';
    const w = new Worker(new URL(`./worker.${ext}`, import.meta.url));
    w.on('message', (reply: WorkerReply) => {
      if (this.current?.job.id !== reply.id) return;
      const job = this.stopCurrent()!;
      if (reply.ok) {
        const rendered: Rendered = { png: Buffer.from(reply.png.buffer, reply.png.byteOffset, reply.png.byteLength), cols: reply.cols, rows: reply.rows, width: reply.width, height: reply.height };
        this.cache.set(job.key, rendered);
        this.finish(job, { state: 'pending' }, rendered);
      } else {
        this.finish(job, { state: 'failed', error: reply.error });
      }
      this.pump();
    });
    w.on('error', (err) => { if (this.worker === w) this.workerDied(err.message); });
    w.on('exit', (code) => { if (this.worker === w) this.workerDied(`renderer exited with status ${code}`); });
    // After the listeners: adding one re-refs the worker. The process must not wait for it.
    w.unref();
    this.worker = w;
    return w;
  }
}
