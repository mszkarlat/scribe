// Worker thread: renders diagrams off the main thread so scrolling never stalls.
import { parentPort } from 'node:worker_threads';
import { renderDiagram, type RenderRequest } from './render.js';

export interface WorkerJob { id: number; request: RenderRequest }
export type WorkerReply =
  | { id: number; ok: true; png: Uint8Array; cols: number; rows: number; width: number; height: number }
  | { id: number; ok: false; error: string };

parentPort?.on('message', (job: WorkerJob) => {
  try {
    const r = renderDiagram(job.request);
    const png = new Uint8Array(r.png.buffer, r.png.byteOffset, r.png.byteLength);
    const reply: WorkerReply = { id: job.id, ok: true, png, cols: r.cols, rows: r.rows, width: r.width, height: r.height };
    parentPort!.postMessage(reply, [png.buffer as ArrayBuffer]);
  } catch (err) {
    parentPort!.postMessage({ id: job.id, ok: false, error: (err as Error).message } satisfies WorkerReply);
  }
});
