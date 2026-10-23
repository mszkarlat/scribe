// The `!` command prompt: run one shell command without leaving scribe, with its output captured.
// `$f` holds the path under the cursor: it is passed in the environment, never pasted into the
// command, so a file named `x; rm -rf ~` is only ever a value.
import { spawn } from 'node:child_process';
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
  done: Promise<{ exit: ChildExit; output: string }>;
  /** Stop the command and everything it started. */
  stop(): void;
}

/**
 * Run `command` with `sh -c` in `cwd`, `$f` set to `target`. Its input is /dev/null and it runs in
 * a session of its own, with no terminal: a program that asks for input (or opens /dev/tty, as
 * sudo does) fails at once instead of waiting for keys scribe is reading.
 */
export function runCommand(command: string, cwd: string, target: string): RunningCommand {
  const child = spawn('sh', ['-c', command], {
    cwd,
    env: { ...process.env, f: target },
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
  const done = new Promise<{ exit: ChildExit; output: string }>(resolve => {
    const output = () => Buffer.concat(chunks).toString('utf8');
    child.on('error', err => resolve({ exit: { code: null, signal: null, error: err.message }, output: output() }));
    // 'close', not 'exit': it waits for the output pipes to drain.
    child.on('close', (code, signal) => resolve({ exit: { code, signal, error: null }, output: output() }));
  });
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
