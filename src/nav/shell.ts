// Hand-off to a shell (`!`): which shell, which folder it starts in, and how to word the outcome.
import { basename, dirname } from 'node:path';
import type { ChildExit } from '../term/child.js';

export interface ShellCommand {
  /** The program to run: $SHELL, or `sh` when it is unset or blank. */
  file: string;
  /** Its basename, for messages. */
  name: string;
}

export function shellCommand(env: NodeJS.ProcessEnv): ShellCommand {
  const shell = env['SHELL']?.trim();
  const file = shell ? shell : 'sh';
  return { file, name: basename(file) };
}

export interface ShellPlace {
  /** The explorer row under the cursor, when the explorer has the keys. */
  cursor: { path: string; kind: 'dir' | 'file' | 'error' } | null;
  /** Absolute path of the file shown, if any. */
  shown: string | null;
  /** The folder being browsed, in browse mode. */
  root: string | null;
  cwd: string;
}

/**
 * The folder the shell starts in: the folder under the explorer's cursor (a file's or an unreadable
 * folder's parent), else the shown file's folder, else the browsed folder, else the working folder.
 */
export function shellFolder(place: ShellPlace): string {
  const { cursor } = place;
  if (cursor) return cursor.kind === 'dir' ? cursor.path : dirname(cursor.path);
  if (place.shown) return dirname(place.shown);
  if (place.root) return place.root;
  return place.cwd;
}

/**
 * The status after the shell returns, or null for a normal exit. A shell's exit status is that of
 * its last command, so a non-zero status is not reported as a failure.
 */
export function shellOutcome(cmd: ShellCommand, exit: ChildExit): string | null {
  if (exit.error) return `could not start shell "${cmd.name}": ${exit.error}`;
  if (exit.signal) return `shell "${cmd.name}" was killed (${exit.signal})`;
  return null;
}
