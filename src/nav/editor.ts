// Hand-off to the user's editor (`e`): which command to run, at which source line, and how to word
// the outcome. Pure pieces with unit tests, plus the one function that spawns the editor.
import { spawn } from 'node:child_process';
import { basename } from 'node:path';
import type { Line } from '../layout/index.js';

export interface EditorCommand {
  /** The editor string as the user wrote it ($VISUAL, $EDITOR or `vi`). */
  editor: string;
  /** Basename of its command word, for the argument table and messages. */
  name: string;
  /** Program and arguments for `spawn`: `sh -c '<editor> "$@"' sh <args...>`, the way git runs editors. */
  file: 'sh';
  argv: string[];
  /** The arguments after the editor string (line and file), passed as positional parameters. */
  args: string[];
}

/**
 * Split a shell word list the way `sh` would for plain words, single and double quotes and
 * backslashes. Only used to find the command word and flags the user already passed; the real
 * splitting is done by `sh` itself.
 */
export function shellWords(s: string): string[] {
  const out: string[] = [];
  let cur = '';
  let has = false;
  for (let i = 0; i < s.length; i++) {
    const c = s[i]!;
    if (c === "'") {
      const j = s.indexOf("'", i + 1);
      const end = j < 0 ? s.length : j;
      cur += s.slice(i + 1, end); has = true; i = end;
    } else if (c === '"') {
      i++;
      while (i < s.length && s[i] !== '"') {
        if (s[i] === '\\' && i + 1 < s.length && '"\\$`'.includes(s[i + 1]!)) i++;
        cur += s[i]; i++;
      }
      has = true;
    } else if (c === '\\' && i + 1 < s.length) {
      cur += s[++i]; has = true;
    } else if (/\s/.test(c)) {
      if (has) { out.push(cur); cur = ''; has = false; }
    } else { cur += c; has = true; }
  }
  if (has) out.push(cur);
  return out;
}

const VSCODE = new Set(['code', 'code-insiders', 'codium', 'vscodium', 'cursor']);
const WAIT_COLON = new Set(['subl', 'zed']);
const COLON = new Set(['hx', 'helix']);

/**
 * The editor command for `file` at `line`. $VISUAL, else $EDITOR, else `vi` (an empty or blank
 * variable counts as unset). Arguments by the command's basename:
 * - `+LINE FILE` by default (vi, vim, nvim, nano, emacs, micro, kak, ...);
 * - VS Code family: `--wait --goto FILE:LINE`; `subl`, `zed`: `--wait FILE:LINE` (no second
 *   `--wait` when the user already passed `-w` or `--wait`);
 * - helix: `FILE:LINE` (`+LINE` is only understood by recent releases; older ones open a file
 *   named `+12`).
 * The file path is never part of the shell string: it is a positional parameter.
 */
export function editorCommand(env: NodeJS.ProcessEnv, file: string, line: number): EditorCommand {
  const pick = (v: string | undefined) => (v && v.trim() ? v.trim() : null);
  const editor = pick(env['VISUAL']) ?? pick(env['EDITOR']) ?? 'vi';
  const words = shellWords(editor);
  // Skip leading NAME=value assignments to find the command word.
  const cmd = words.find(w => !/^[A-Za-z_][A-Za-z0-9_]*=/.test(w)) ?? editor;
  let name = basename(cmd).toLowerCase();
  if (name.endsWith('.exe')) name = name.slice(0, -4);
  const waits = words.some(w => w === '-w' || w === '--wait');
  const n = Math.max(1, Math.floor(line));
  let args: string[];
  if (VSCODE.has(name)) args = [...(waits ? [] : ['--wait']), '--goto', `${file}:${n}`];
  else if (WAIT_COLON.has(name)) args = [...(waits ? [] : ['--wait']), `${file}:${n}`];
  else if (COLON.has(name)) args = [`${file}:${n}`];
  else args = [`+${n}`, file];
  return { editor, name, file: 'sh', argv: ['-c', `${editor} "$@"`, 'sh', ...args], args };
}

/**
 * The exact source line (1-based) of laid-out line `i`, as precisely as the line model allows:
 * - inside a code block, the code line itself (soft-wrap continuations count as their line; the
 *   top border is the opening fence, the bottom border the closing one);
 * - anywhere else, the first source line of the block (a wrapped paragraph or table row does not
 *   record which source line each screen row came from).
 * Null for lines with no source (blank separators, the footnote rule).
 */
export function sourceLineAt(lines: readonly Line[], i: number): number | null {
  const line = lines[i];
  if (!line?.source) return null;
  const [start, end] = line.source;
  if (line.kind !== 'code') return start;
  // Rows of this block: count logical code lines (rows that are not continuations).
  let first = i;
  while (first > 0 && lines[first - 1]!.block === line.block) first--;
  let last = i;
  while (last < lines.length - 1 && lines[last + 1]!.block === line.block) last++;
  let total = 0;
  let before = -1;
  for (let k = first; k <= last; k++) {
    const l = lines[k]!;
    if (l.code && !l.code.cont) total++;
    if (k === i) before = total;
  }
  // A fenced block spans its code plus the fence lines; an indented one only its code.
  const offset = end - start + 1 - total >= 1 ? 1 : 0;
  if (!line.code) return i === first ? start : end; // a border row
  return Math.min(end, start + offset + Math.max(0, before - 1));
}

/** The source line of the first line at or below `top` that has one; 1 when none does. */
export function sourceLineFrom(lines: readonly Line[], top: number): number {
  for (let i = Math.max(0, top); i < lines.length; i++) {
    const s = sourceLineAt(lines, i);
    if (s !== null) return s;
  }
  return 1;
}

/**
 * The line index to put at the top for source line `n`: the first row whose exact line is `n` or
 * later, or the first row of a block whose range contains `n` (a paragraph has no finer rows).
 * Null when `n` is past the end.
 */
export function indexForLine(lines: readonly Line[], n: number): number | null {
  for (let i = 0; i < lines.length; i++) {
    const l = lines[i]!;
    if (!l.source) continue;
    const at = sourceLineAt(lines, i)!;
    if (at >= n) return i;
    if (l.kind !== 'code' && l.source[0] <= n && n <= l.source[1]) return i;
  }
  return null;
}

export interface EditorExit {
  /** Exit code, or null when killed by a signal or never started. */
  code: number | null;
  signal: string | null;
  /** Set when the editor could not be started at all (no `sh`). */
  error: string | null;
}

/**
 * The status message after the editor returns. `changed` is whether the file's bytes differ from
 * before the hand-off; `missing` when it could not be read back. `sh` exits 127 for a command it
 * cannot find and 126 for one it cannot execute.
 */
export function editOutcome(cmd: Pick<EditorCommand, 'editor' | 'name'>, exit: EditorExit, changed: boolean, missing = false): string {
  // The command's basename keeps the status short; "not found" quotes the whole string, since the
  // string itself is what is wrong.
  const name = cmd.name;
  const after = missing ? 'file missing, keeping last render' : changed ? 'edited' : 'no changes';
  if (exit.error) return `could not start editor "${name}": ${exit.error}`;
  if (exit.signal) return `editor "${name}" was killed (${exit.signal}); ${after}`;
  if (exit.code === 127) return `editor not found: "${cmd.editor}" (set $VISUAL or $EDITOR)${changed ? '; edited' : ''}`;
  if (exit.code === 126) return `editor "${name}" could not be run (permission denied?)`;
  if (exit.code !== 0) return `editor "${name}" exited with status ${exit.code}; ${after}`;
  return after;
}

/** Run the editor with the terminal inherited. Resolves once, on exit or on a start failure. */
export function runEditor(cmd: EditorCommand): Promise<EditorExit> {
  return new Promise(resolve => {
    let done = false;
    const finish = (e: EditorExit) => { if (!done) { done = true; resolve(e); } };
    try {
      // Same process group (never detached): the editor must be in the terminal's foreground group.
      const child = spawn(cmd.file, cmd.argv, { stdio: 'inherit' });
      child.on('error', (err) => finish({ code: null, signal: null, error: err.message }));
      child.on('exit', (code, signal) => finish({ code, signal, error: null }));
    } catch (err) {
      finish({ code: null, signal: null, error: (err as Error).message });
    }
  });
}
