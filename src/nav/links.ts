// Link hints: number the links on screen; resolve what a link points at.
import { dirname, resolve } from 'node:path';
import type { Line } from '../layout/index.js';

export interface Hint { label: string; url: string; line: number; start: number; end: number }

/**
 * Label the links on lines [top, top + height). One URL gets one number wherever it appears
 * (a link wrapped over two lines, or repeated). Labels are zero-padded to a common length, so a
 * number is complete as soon as it has that many digits: no Enter, no ambiguity between 1 and 12.
 * `visible` filters out ranges clipped off screen (no-wrap mode).
 */
export function assignHints(lines: readonly Line[], top: number, height: number,
  visible: (line: number, start: number) => boolean = () => true): Hint[] {
  const order: string[] = [];
  const found: Omit<Hint, 'label'>[] = [];
  for (let i = top; i < Math.min(lines.length, top + height); i++) {
    for (const r of lines[i]!.links ?? []) {
      if (!visible(i, r.start)) continue;
      if (!order.includes(r.url)) order.push(r.url);
      found.push({ url: r.url, line: i, start: r.start, end: r.end });
    }
  }
  const digits = String(order.length).length;
  return found.map(h => ({ ...h, label: String(order.indexOf(h.url) + 1).padStart(digits, '0') }));
}

/** Number of distinct links among hints. */
export function hintCount(hints: readonly Hint[]): number {
  return new Set(hints.map(h => h.url)).size;
}

/** Status line for hint mode, read correctly for one and many links. */
export function hintPrompt(n: number, typed: string): string {
  const digits = String(n).length;
  const what = n === 1 ? 'type 1 to open the link' : `type a link number (${'1'.padStart(digits, '0')}-${n})`;
  return typed ? `open link: ${typed}${'_'.repeat(digits - typed.length)}  Esc to cancel` : `${what}, Esc to cancel`;
}

export type Target =
  | { kind: 'anchor'; id: string }
  | { kind: 'open'; target: string }
  | { kind: 'refused'; target: string; reason: string };

/** Schemes handed to the desktop. Anything else (file:, app-specific schemes) is refused. */
const OPEN_SCHEMES = new Set(['http', 'https', 'mailto']);
/** Local files are opened only when they are documents or images, never apps or scripts. */
const OPEN_EXTENSIONS = new Set(['md', 'markdown', 'mdx', 'txt', 'pdf', 'png', 'jpg', 'jpeg', 'gif', 'svg', 'webp', 'html', 'htm', 'json', 'yaml', 'yml', 'toml', 'csv']);

function decode(s: string): string {
  try { return decodeURIComponent(s); } catch { return s; }
}

/**
 * What a link opens: an in-page heading, a web or mail URL, or a document relative to the file.
 * A markdown file can come from anywhere, so one keystroke must never launch an app or a script:
 * other schemes and other file types are refused, and the viewer says so.
 */
export function resolveTarget(url: string, docPath: string): Target {
  if (url.startsWith('#')) return { kind: 'anchor', id: decode(url.slice(1)) };
  if (url.startsWith('//')) return { kind: 'open', target: 'https:' + url };
  const scheme = /^([a-z][a-z0-9+.-]*):/i.exec(url)?.[1]?.toLowerCase();
  if (scheme) {
    if (OPEN_SCHEMES.has(scheme)) return { kind: 'open', target: url };
    return { kind: 'refused', target: url, reason: `${scheme}: links are not opened` };
  }
  const target = resolve(dirname(resolve(docPath)), decode(url.replace(/[?#].*$/, '')));
  const ext = /\.([a-z0-9]+)$/i.exec(target)?.[1]?.toLowerCase();
  if (!ext || !OPEN_EXTENSIONS.has(ext)) return { kind: 'refused', target, reason: 'only documents and images are opened' };
  return { kind: 'open', target };
}

/** Hand a URL or path to the desktop: `open` on macOS, `xdg-open` elsewhere. Never through a shell. */
export async function openExternal(target: string): Promise<void> {
  const { spawn } = await import('node:child_process');
  const cmd = process.platform === 'darwin' ? 'open' : 'xdg-open';
  await new Promise<void>((resolveDone, reject) => {
    const child = spawn(cmd, [target], { stdio: 'ignore', detached: true });
    child.on('error', reject);
    child.on('spawn', () => { child.unref(); resolveDone(); });
  });
}
