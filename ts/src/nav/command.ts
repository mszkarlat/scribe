// The `!` command prompt: run one shell command without leaving scribe, with its output captured.
// `$f` holds the path under the cursor: it is passed in the environment, never pasted into the
// command, so a file named `x; rm -rf ~` is only ever a value.
import { spawn } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { readFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { sanitise } from '../style/text.js';
import type { ChildExit } from '../term/child.js';

/** Output kept per command; beyond this the oldest is dropped (the end is what matters). */
export const MAX_OUTPUT_BYTES = 1024 * 1024;

/**
 * Captured output as screen lines: tabs become spaces, a carriage return keeps only what was
 * written after it (progress bars), control characters are dropped, and the final newline adds no
 * empty line.
 */
export function outputLines(raw: string): string[] {
  const text = raw.endsWith('\n') ? raw.slice(0, -1) : raw;
  if (text === '') return [];
  return text.split('\n').map(line => {
    const afterReturn = line.split('\r').filter(part => part !== '').at(-1) ?? '';
    return sanitise(afterReturn.replace(/\t/g, '    '));
  });
}

/** The status after a command: its one line of output, or how it ended. */
export function commandStatus(exit: ChildExit, lines: string[]): string {
  if (exit.error) return `could not run the command: ${exit.error}`;
  if (exit.signal) return `stopped (${exit.signal})`;
  const ended = exit.code === 0 ? 'done' : `exit status ${exit.code}`;
  if (lines.length === 1) return exit.code === 0 ? lines[0]! : `${ended}: ${lines[0]}`;
  return ended;
}

export interface RunningCommand {
  /** `folder`: where the shell was when it ended (after any `cd`); null when it did not say. */
  done: Promise<{ exit: ChildExit; output: string; folder: string | null }>;
  /** Stop the command and everything it started. */
  stop(): void;
}

/**
 * Run `command` with `sh -c` in `cwd`, `$f` set to `target`. Its input is /dev/null and it runs in
 * a session of its own, with no terminal: a program that asks for input (or opens /dev/tty, as
 * sudo does) fails at once instead of waiting for keys scribe is reading.
 *
 * On exit the shell writes its folder to a temp file, so a `cd` can be followed. A file, not a
 * pipe: a pipe would be inherited by a job the command leaves running (`server &`), and the
 * prompt would wait for it. `PWD` is set to `cwd` so the shell keeps the path as given (not the
 * symlinks resolved), and `oldpwd` becomes `OLDPWD`, where `cd -` goes (scribe's previous root).
 * A command that replaces the EXIT trap or `exec`s reports no folder: its `cd` is not followed.
 */
export function runCommand(command: string, cwd: string, target: string, oldpwd: string | null): RunningCommand {
  const reportPath = join(tmpdir(), `scribe-folder-${randomUUID()}`);
  const env: NodeJS.ProcessEnv = { ...process.env, f: target, PWD: cwd, scribe_report: reportPath };
  // bash as sh drops an OLDPWD it inherits, so it is set by the script, from a variable of its own.
  delete env['OLDPWD'];
  if (oldpwd) env['scribe_oldpwd'] = oldpwd;
  const setOld = oldpwd ? 'OLDPWD=$scribe_oldpwd; ' : '';
  // Kept in shell variables and the exported ones unset: the command's programs never see them.
  // All on one line with the command, so the shell's error messages keep saying "line 1".
  const prelude = `scribe_r=$scribe_report; ${setOld}unset scribe_report scribe_oldpwd; trap 'printf %s "$PWD" > "$scribe_r"' EXIT; `;
  const child = spawn('sh', ['-c', prelude + command], {
    cwd,
    env,
    stdio: ['ignore', 'pipe', 'pipe'],
    detached: true,
  });
  const chunks: Buffer[] = [];
  let size = 0;
  const keep = (chunk: Buffer) => {
    chunks.push(chunk);
    size += chunk.length;
    while (size > MAX_OUTPUT_BYTES && chunks.length > 1) size -= chunks.shift()!.length;
  };
  child.stdout.on('data', keep);
  child.stderr.on('data', keep);
  const ended = new Promise<ChildExit>(resolve => {
    child.on('error', err => resolve({ code: null, signal: null, error: err.message }));
    // 'close', not 'exit': it waits for the output pipes to drain.
    child.on('close', (code, signal) => resolve({ code, signal, error: null }));
  });
  const done = (async () => {
    const exit = await ended;
    const folder = await takeReport(reportPath);
    return { exit, output: Buffer.concat(chunks).toString('utf8'), folder };
  })();
  const stop = () => {
    if (child.pid === undefined || child.exitCode !== null || child.signalCode !== null) return;
    try {
      // The negative pid is the whole process group: sh and whatever it started.
      process.kill(-child.pid, 'SIGTERM');
    } catch (err) {
      // ESRCH: the group ended between the check and the kill.
      if ((err as NodeJS.ErrnoException).code !== 'ESRCH') throw err;
    }
  };
  return { done, stop };
}

/** The folder the shell wrote on exit, and the file removed; null when it wrote none. */
async function takeReport(path: string): Promise<string | null> {
  let folder: string;
  try {
    folder = await readFile(path, 'utf8');
  } catch (err) {
    if ((err as NodeJS.ErrnoException).code === 'ENOENT') return null;
    throw err;
  }
  await rm(path, { force: true });
  return folder || null;
}
