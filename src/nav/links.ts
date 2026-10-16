// Link hints: number the links on screen; resolve what a link points at.
import { realpathSync, statSync } from 'node:fs';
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
/**
 * Local files are opened only when they are documents or images, never apps or scripts. Web pages
 * and SVG are left out (opened from `file://` they run the author's JavaScript in the browser), and
 * so is CSV (it opens in a spreadsheet, where a cell can be a formula).
 */
const OPEN_EXTENSIONS = new Set(['md', 'markdown', 'mdx', 'txt', 'pdf', 'png', 'jpg', 'jpeg', 'gif', 'webp', 'json', 'yaml', 'yml', 'toml']);
/** Refusal reasons for types a reader might expect to open. */
const REFUSED_TYPES: Record<string, string> = {
  html: 'web pages can run scripts', htm: 'web pages can run scripts', xhtml: 'web pages can run scripts',
  svg: 'SVG files can run scripts', csv: 'spreadsheet files are not opened (formulas)', tsv: 'spreadsheet files are not opened (formulas)',
};

/** The filesystem calls `resolveTarget` makes; injectable for tests. */
export interface TargetFs {
  /** The canonical path with every symlink resolved; throws when it does not exist. */
  realpath(path: string): string;
  /** Whether the path (already real) is a regular file: not a directory, bundle or device. */
  isFile(path: string): boolean;
}

const nodeFs: TargetFs = {
  realpath: (p) => realpathSync.native(p),
  isFile: (p) => statSync(p).isFile(),
};

function extOf(path: string): string | null {
  return /\.([a-z0-9]+)$/i.exec(path)?.[1]?.toLowerCase() ?? null;
}

/** Why a path with this extension is not opened, or null when it may be. */
function typeRefusal(path: string): string | null {
  const ext = extOf(path);
  if (ext && OPEN_EXTENSIONS.has(ext)) return null;
  return (ext && REFUSED_TYPES[ext]) ?? 'only documents and images are opened';
}

function decode(s: string): string {
  try { return decodeURIComponent(s); } catch { return s; }
}

/**
 * What a link opens: an in-page heading, a web or mail URL, or a document relative to the file.
 * A markdown file can come from anywhere, so one keystroke must never launch an app or a script:
 * other schemes and other file types are refused, and the viewer says so.
 *
 * A local target is checked twice, because `open` follows symlinks and opens a directory or an app
 * bundle (a directory) whatever its name: the link's own name must have an allowed extension, and
 * so must its real path (every symlink resolved), which must exist and be a regular file. The real
 * path is what gets opened.
 */
export function resolveTarget(url: string, docPath: string, fs: TargetFs = nodeFs): Target {
  if (url.startsWith('#')) return { kind: 'anchor', id: decode(url.slice(1)) };
  if (url.startsWith('//')) url = 'https:' + url; // protocol-relative: checked and canonicalised like any https link
  const scheme = /^([a-z][a-z0-9+.-]*):/i.exec(url)?.[1]?.toLowerCase();
  if (scheme) {
    if (!OPEN_SCHEMES.has(scheme)) return { kind: 'refused', target: url, reason: `${scheme}: links are not opened` };
    const safe = webTarget(url);
    return safe ? { kind: 'open', target: safe } : { kind: 'refused', target: url, reason: 'malformed URL' };
  }
  const target = resolve(dirname(resolve(docPath)), decode(url.replace(/[?#].*$/, '')));
  const named = typeRefusal(target);
  if (named) return { kind: 'refused', target, reason: named };
  let real: string;
  try { real = fs.realpath(target); } catch { return { kind: 'refused', target, reason: 'target does not exist' }; }
  let file = false;
  try { file = fs.isFile(real); } catch { return { kind: 'refused', target, reason: 'target does not exist' }; }
  if (!file) return { kind: 'refused', target, reason: 'not a regular file' };
  if (typeRefusal(real)) return { kind: 'refused', target, reason: 'symlink to a file type that is not opened' };
  return { kind: 'open', target: real };
}

/** The header fields a mail client needs (RFC 6068); anything else is dropped (some clients have honoured `attach=` and attached a local file). */
const MAILTO_PARAMS = new Set(['to', 'subject', 'body', 'cc', 'bcc']);

/**
 * A web or mail URL in its canonical form (`new URL` serialisation: spaces and quotes percent-encoded,
 * host lower-cased), or null when it does not parse. For mailto, only the address and the allowed
 * parameters survive.
 */
function webTarget(url: string): string | null {
  let u: URL;
  try { u = new URL(url); } catch { return null; }
  if (u.protocol === 'mailto:') {
    // Split by hand: URLSearchParams would read `subject=C++` as "C  " (a `+` is literal in a mailto).
    const kept = u.search.slice(1).split('&').filter(p => MAILTO_PARAMS.has(p.split('=')[0]!.toLowerCase()));
    return `mailto:${u.pathname}${kept.length ? '?' + kept.join('&') : ''}`;
  }
  return u.href; // `new URL` rejects an http(s) URL without a host
}

const isUrl = (target: string): boolean => /^(https?|mailto):/i.test(target);

/**
 * What to tell the user is being opened. For a web URL the host comes first: a status line is
 * truncated at the right, and `https://accounts.google.com/<long path>@evil.example/` must not
 * read as Google.
 */
export function describeTarget(target: string): string {
  if (!isUrl(target)) return target;
  const u = new URL(target);
  if (u.protocol === 'mailto:') return `mail to ${decode(u.pathname)}`;
  return `${u.hostname} (${target})`;
}

/**
 * Hand a URL or path to the desktop: `open` on macOS, `xdg-open` elsewhere. Never through a shell.
 * A URL goes to `open -u` and from `/`: plain `open URL` prefers a file when the string also names
 * one relative to the working directory, so a repository holding `https:/x.command` could make its
 * README's `[Setup](https://x.command)` run the script. Local targets are absolute real paths.
 */
export async function openExternal(target: string): Promise<void> {
  const { spawn } = await import('node:child_process');
  const [cmd, args] = process.platform === 'darwin'
    ? ['open', isUrl(target) ? ['-u', target] : [target]]
    : ['xdg-open', [target]];
  await new Promise<void>((resolveDone, reject) => {
    const child = spawn(cmd, args, { stdio: 'ignore', detached: true, cwd: '/' });
    child.on('error', reject);
    child.on('spawn', () => { child.unref(); resolveDone(); });
  });
}
