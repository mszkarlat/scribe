// Review fix (2026-10-02): argument parsing errors are errors (exit 2), `--` ends options.
import { describe, expect, it } from 'vitest';
import { parseArgs } from '../src/args.js';

describe('parseArgs', () => {
  it('reads a width as a positive integer', () => {
    expect(parseArgs(['--width', '40', 'f.md'])).toMatchObject({ kind: 'run', args: { width: 40, file: 'f.md' } });
    expect(parseArgs(['--width=72', 'f.md'])).toMatchObject({ kind: 'run', args: { width: 72 } });
  });
  it('rejects a missing, empty or non-numeric width', () => {
    for (const argv of [['--width', 'abc', 'f.md'], ['--width=', 'f.md'], ['f.md', '--width'], ['--width', '0', 'f.md'], ['--width', '-3', 'f.md'], ['--width', '2.5', 'f.md'], ['--width', 'f.md']]) {
      const r = parseArgs(argv);
      expect(r.kind, argv.join(' ')).toBe('error');
      if (r.kind === 'error') expect(r.message).toMatch(/width/);
    }
  });
  it('ends option parsing at --', () => {
    expect(parseArgs(['--', '-x.md'])).toMatchObject({ kind: 'run', args: { file: '-x.md' } });
    expect(parseArgs(['--no-mouse', '--', '-h'])).toMatchObject({ kind: 'run', args: { file: '-h', mouse: false } });
  });
  it('reads - as stdin, but a - after -- as a file named -', () => {
    expect(parseArgs(['-'])).toMatchObject({ kind: 'run', args: { stdin: true, file: null } });
    expect(parseArgs(['--no-watch', '-'])).toMatchObject({ kind: 'run', args: { stdin: true, watch: false } });
    expect(parseArgs(['--', '-'])).toMatchObject({ kind: 'run', args: { stdin: false, file: '-' } });
    expect(parseArgs(['-', 'a.md']).kind).toBe('error');
    expect(parseArgs(['a.md', '-']).kind).toBe('error');
  });
  it('rejects a second file and unknown options', () => {
    expect(parseArgs(['a.md', 'b.md']).kind).toBe('error');
    expect(parseArgs(['--', 'a.md', 'b.md']).kind).toBe('error');
    expect(parseArgs(['--bogus', 'a.md']).kind).toBe('error');
  });
  it('reads --diff, off by default', () => {
    expect(parseArgs(['--diff', 'docs'])).toMatchObject({ kind: 'run', args: { diff: true, file: 'docs' } });
    expect(parseArgs(['docs'])).toMatchObject({ kind: 'run', args: { diff: false } });
  });
  it('still answers help and version, and allows a missing file to be reported by the caller', () => {
    expect(parseArgs(['-h']).kind).toBe('help');
    expect(parseArgs(['--version']).kind).toBe('version');
    expect(parseArgs([])).toMatchObject({ kind: 'run', args: { file: null } });
  });
});
