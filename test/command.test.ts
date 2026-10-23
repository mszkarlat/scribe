import { mkdtempSync, rmSync, writeFileSync, existsSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterAll, describe, expect, it } from 'vitest';
import { commandStatus, outputLines, runCommand } from '../src/nav/command.js';

const dir = mkdtempSync(join(tmpdir(), 'scribe-command-'));
afterAll(() => rmSync(dir, { recursive: true, force: true }));

describe('command output lines', () => {
  it('drops the final newline, expands tabs, keeps what follows a carriage return', () => {
    expect(outputLines('')).toEqual([]);
    expect(outputLines('one\ntwo\n')).toEqual(['one', 'two']);
    expect(outputLines('a\tb')).toEqual(['a    b']);
    expect(outputLines('10%\r50%\r100%\n')).toEqual(['100%']);
  });

  it('removes control characters, so output cannot drive the terminal', () => {
    expect(outputLines('\x1b]0;title\x07ok\x1b[2J')).toEqual([expect.not.stringContaining('\x1b')]);
  });
});

describe('command status', () => {
  const ok = { code: 0, signal: null, error: null };
  it('shows a single line of output, or how the command ended', () => {
    expect(commandStatus(ok, ['hello'])).toBe('hello');
    expect(commandStatus(ok, [])).toBe('done');
    expect(commandStatus(ok, ['a', 'b'])).toBe('done');
    expect(commandStatus({ ...ok, code: 1 }, ['rm: x: No such file'])).toBe('exit status 1: rm: x: No such file');
    expect(commandStatus({ ...ok, code: 2 }, [])).toBe('exit status 2');
    expect(commandStatus({ code: null, signal: 'SIGTERM', error: null }, [])).toBe('stopped (SIGTERM)');
  });
});

describe('running a command', () => {
  it('runs in the folder with $f set, and a hostile file name stays a value', async () => {
    const name = 'x; touch pwned; $(touch pwned2)';
    const target = join(dir, name);
    writeFileSync(target, '');
    const { done } = runCommand('pwd; rm "$f"', dir, target);
    const { exit, output } = await done;
    expect(exit.code).toBe(0);
    expect(outputLines(output)[0]).toMatch(/scribe-command-/);
    expect(existsSync(target)).toBe(false);
    expect(existsSync(join(dir, 'pwned'))).toBe(false);
    expect(existsSync(join(dir, 'pwned2'))).toBe(false);
  });

  it('gives the command no input, so a prompt fails instead of waiting', async () => {
    const { exit, output } = await runCommand('read line || echo no-input', dir, '').done;
    expect(exit.code).toBe(0);
    expect(output).toBe('no-input\n');
  });

  it('captures stderr and the exit status', async () => {
    const { exit, output } = await runCommand('echo oops >&2; exit 3', dir, '').done;
    expect(exit.code).toBe(3);
    expect(output).toBe('oops\n');
  });

  it('stop ends the command and what it started', async () => {
    const run = runCommand('sleep 30; echo late', dir, '');
    setTimeout(() => run.stop(), 100);
    const started = Date.now();
    const { exit, output } = await run.done;
    expect(Date.now() - started).toBeLessThan(5000);
    expect(exit.signal ?? exit.code).not.toBe(0);
    expect(output).toBe('');
  });
});
