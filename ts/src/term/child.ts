// Running a program on scribe's terminal (the editor for `e`, the shell for `!`).
import { spawn, type StdioOptions } from 'node:child_process';
import { closeSync, openSync } from 'node:fs';

export interface ChildExit {
  /** Exit code, or null when killed by a signal or never started. */
  code: number | null;
  signal: string | null;
  /** Set when the program could not be started at all. */
  error: string | null;
}

/**
 * Run `file` with the terminal, in `cwd` when given. Resolves once, on exit or on a start failure.
 * When scribe's stdin is a pipe or /dev/null (keys then come from /dev/tty), the child gets a fresh
 * /dev/tty as its stdin: inheriting the pipe, a shell would read end-of-file and exit at once.
 */
export function runInTerminal(file: string, argv: string[], cwd?: string): Promise<ChildExit> {
  return new Promise(resolve => {
    let tty: number | null = null;
    let done = false;
    const finish = (e: ChildExit) => {
      if (done) return;
      done = true;
      if (tty !== null) closeSync(tty);
      resolve(e);
    };
    try {
      if (!process.stdin.isTTY) tty = openSync('/dev/tty', 'r');
      const stdio: StdioOptions = [tty ?? 'inherit', 'inherit', 'inherit'];
      // Same process group (never detached): the child must be in the terminal's foreground group.
      const child = spawn(file, argv, { stdio, cwd });
      child.on('error', (err) => finish({ code: null, signal: null, error: err.message }));
      child.on('exit', (code, signal) => finish({ code, signal, error: null }));
    } catch (err) {
      finish({ code: null, signal: null, error: (err as Error).message });
    }
  });
}
