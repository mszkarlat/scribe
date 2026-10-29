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
interface Job { id: number; key: string; source: string; request: RenderRequest }

/** Entries kept in memory: beyond this, entries the last layout did not ask for are dropped. */
const MAX_ENTRIES = 64;
const DEFAULT_TIMEOUT_MS = 20_000;
/** A fence longer than this is not rendered: no diagram that size could be read, and it keeps the plainly hopeless out of the queue (the heap limit below is the real guard). */
const MAX_SOURCE_CHARS = 50_000;
/**
 * After this many renders have hit the deadline, the document's remaining diagrams are not tried:
 * N slow fences would otherwise pin a core for N × 20 s. The count starts over when a render
 * succeeds, or when a layout no longer asks for any fence that timed out (the reader fixed it).
 */
const MAX_TIMEOUTS = 3;
/** The worker's heap limit; past it the worker dies, the job fails and the next one gets a fresh worker: a 23 KB flowchart of bare nodes did that. (resvg's native memory is bounded by MAX_PIXELS.) */
const WORKER_HEAP_MB = 512;

export class DiagramService {
  private entries = new Map<string, Entry>();
  private worker: Worker | null = null;
  /** Renders waiting their turn, and the one the worker is busy with. One at a time: the layout is CPU-bound. */
  private queue: Job[] = [];
  private current: { job: Job; timer: NodeJS.Timeout } | null = null;
  private nextJob = 1;
  private nextImage = 1;
  private timeouts = 0;
  /** Keys whose render timed out, to notice when a layout stops asking for them. */
  private timedOutKeys = new Set<string>();
  /** Whether this layout was told "not tried" for a fence it will want once the count starts over. */
  private deferred = false;
  private readonly cache: DiagramCache;
  /** What the last completed layout asked for: image ids, so unused images can be freed, and keys, failed ones included, so eviction never forgets a failure the next layout would retry. */
  private inUse = new Set<number>();
  private requested = new Set<string>();
  /** The same, being collected by the layout in progress; swapped in by `endLayout`, so a layout that throws keeps the previous frame's images. */
  private collecting: { inUse: Set<number>; requested: Set<string> } | null = null;
  private sentIds = new Set<number>();
  private closed = false;

  constructor(private readonly opts: DiagramServiceOptions) {
    this.cache = opts.cache ?? new DiagramCache();
  }

  /**
   * Synchronous lookup for layout, between `beginLayout` and `endLayout`. A miss enqueues a render
   * and reports `pending`; a fence too long to render, or one asked for while the timeout budget
   * is spent, reports `failed` without an entry, so it is looked at afresh next time.
   */
  status(source: string, maxCols: number): DiagramStatus {
    if (source.length > MAX_SOURCE_CHARS) return { state: 'failed', error: `diagram source over ${MAX_SOURCE_CHARS.toLocaleString('en')} characters is not rendered` };
    maxCols = Math.min(maxCols, MAX_CELLS);
    const request: RenderRequest = { source, colors: this.opts.colors, maxCols, cellW: this.opts.cellW, cellH: this.opts.cellH };
    const key = cacheKey({ v: CACHE_VERSION, ...request });
    const sets = this.collecting ?? { inUse: this.inUse, requested: this.requested };
    sets.requested.add(key);
    let entry = this.entries.get(key);
    if (!entry) {
      const cached = this.cache.get(key);
      if (cached) entry = this.ready(key, cached);
      else if (this.timeouts >= MAX_TIMEOUTS) {
        this.deferred = true;
        return { state: 'failed', error: `not tried: ${MAX_TIMEOUTS} diagrams in this document already timed out` };
      } else {
        entry = { key, status: { state: 'pending' } };
        this.entries.set(key, entry);
        this.enqueue(key, request);
      }
    }
    if (entry.status.state === 'ready') sets.inUse.add(entry.status.placement.imageId);
    return entry.status;
  }

  /** Call before a layout pass. */
  beginLayout(): void { this.collecting = { inUse: new Set(), requested: new Set() }; this.deferred = false; }

  /**
   * Call after the layout pass succeeded: what it asked for is now what is shown, and images and
   * entries it did not ask for are released by the next `pendingSequences`. When no fence that
   * timed out is asked for any more, the timeout budget starts over; if this layout was told
   * "not tried", it is asked to run again so those fences get their turn.
   */
  endLayout(): void {
    if (!this.collecting) return;
    ({ inUse: this.inUse, requested: this.requested } = this.collecting);
    this.collecting = null;
    if (this.timeouts && ![...this.timedOutKeys].some(k => this.requested.has(k))) {
      this.timeouts = 0;
      this.timedOutKeys.clear();
      if (this.deferred) setImmediate(() => { if (!this.closed) this.opts.onReady(); });
    }
  }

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

  /**
   * Drop entries the last layout did not ask for, oldest first, once there are many (a long
   * live-reload session). Only those: evicting a failed entry the layout still shows made the
   * next layout render it again, fail again, and lay out again, without end.
   */
  private evict(): void {
    if (this.entries.size <= MAX_ENTRIES) return;
    for (const [key, e] of this.entries) {
      if (this.entries.size <= MAX_ENTRIES) break;
      if (e.status.state === 'pending' || this.requested.has(key)) continue;
      this.entries.delete(key);
    }
  }

  private enqueue(key: string, request: RenderRequest): void {
    if (this.closed) return;
    // A render of the same fence at another width (a drag-resize) is stale before it starts: drop
    // it, and forget its entry so that width is rendered afresh if it is ever asked for again.
    // Fences are compared by hash: comparing thousands of long sources was itself quadratic.
    const source = cacheKey(request.source);
    this.queue = this.queue.filter(j => {
      if (j.source !== source) return true;
      this.entries.delete(j.key);
      return false;
    });
    this.queue.push({ id: this.nextJob++, key, source, request });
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
    this.timedOutKeys.add(job.key);
    if (++this.timeouts >= MAX_TIMEOUTS) {
      // The queue is dropped and its entries forgotten: the next layout gets "not tried" for them.
      for (const j of this.queue) this.entries.delete(j.key);
      this.queue = [];
    }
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
    const w = new Worker(new URL(`./worker.${ext}`, import.meta.url), { resourceLimits: { maxOldGenerationSizeMb: WORKER_HEAP_MB } });
    w.on('message', (reply: WorkerReply) => {
      if (this.current?.job.id !== reply.id) return;
      const job = this.stopCurrent()!;
      if (reply.ok) {
        const rendered: Rendered = { png: Buffer.from(reply.png.buffer, reply.png.byteOffset, reply.png.byteLength), cols: reply.cols, rows: reply.rows, width: reply.width, height: reply.height };
        this.timeouts = 0; // the renderer is keeping up again
        this.timedOutKeys.clear();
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
