// Hand-off to the user's editor (`e`): which command to run and how to word the outcome. Pure
// pieces with unit tests; `term/child.ts` runs it.
import type { ChildExit } from '../term/child.js';
import { basename } from 'node:path';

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

/** The editor as the user wrote it: $VISUAL, else $EDITOR, else `vi` (an empty or blank variable counts as unset). */
export function editorString(env: NodeJS.ProcessEnv): string {
  const pick = (v: string | undefined) => (v && v.trim() ? v.trim() : null);
  return pick(env['VISUAL']) ?? pick(env['EDITOR']) ?? 'vi';
}

/** The program an editor string runs: its first word that is not a leading NAME=value assignment. */
export function editorProgram(editor: string): string {
  return shellWords(editor).find(w => !/^[A-Za-z_][A-Za-z0-9_]*=/.test(w)) ?? editor;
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
  const editor = editorString(env);
  const words = shellWords(editor);
  const cmd = editorProgram(editor);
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
 * The status message after the editor returns. `changed` is whether the file's bytes differ from
 * before the hand-off; `missing` when it could not be read back. `sh` exits 127 for a command it
 * cannot find and 126 for one it cannot execute.
 */
export function editOutcome(cmd: Pick<EditorCommand, 'editor' | 'name'>, exit: ChildExit, changed: boolean, missing = false): string {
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
