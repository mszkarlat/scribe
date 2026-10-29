// Markdown read from stdin: `cat FILE | scribe` and `scribe -`.
import { execFileSync, spawnSync } from 'node:child_process';
import { openSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it, vi } from 'vitest';
import { parseMarkdown } from '../src/document.js';
import { Viewer } from '../src/viewer.js';

const CLI = join(import.meta.dirname, '..', 'src', 'cli.ts');
const run = (args: string[], input: string): string =>
  execFileSync(process.execPath, ['--import', 'tsx', CLI, ...args], { input, encoding: 'utf8', env: { ...process.env, COLUMNS: '40', XDG_CONFIG_HOME: '/nonexistent-scribe-test' } });

describe('stdin', () => {
  it('renders markdown given with -, from any kind of stdin', () => {
    const out = run(['-'], '# Title\n\n* one\n');
    expect(out).toContain('Title');
    expect(out).toContain('• one');
  }, 30_000);

  it('with no argument, reads a shell pipe', () => {
    const out = execFileSync('sh', ['-c', `printf '# Piped\\n' | "${process.execPath}" --import tsx "${CLI}"`], {
      encoding: 'utf8', env: { ...process.env, XDG_CONFIG_HOME: '/nonexistent-scribe-test' },
    });
    expect(out).toContain('Piped');
  }, 30_000);

  it('with no argument, reads only a pipe or a file: /dev/null or an open socket prints the usage', () => {
    const viaFile = execFileSync(process.execPath, ['--import', 'tsx', CLI], {
      stdio: [openSync(join(import.meta.dirname, 'fixtures', 'code', 'script.sh'), 'r'), 'pipe', 'pipe'],
      encoding: 'utf8', env: { ...process.env, XDG_CONFIG_HOME: '/nonexistent-scribe-test' },
    });
    expect(viaFile).toContain('CONFIGURATION');
    for (const stdin of ['ignore', 'pipe'] as const) {
      // 'ignore' is /dev/null; 'pipe' is a socket left open, as a launcher would leave it.
      const r = spawnSync(process.execPath, ['--import', 'tsx', CLI], { stdio: [stdin, 'pipe', 'pipe'], encoding: 'utf8', timeout: 20_000 });
      expect(r.status, stdin).toBe(2);
      expect(r.stderr).toContain('usage: scribe');
    }
  }, 60_000);

  it('is named stdin, copies its text, and says why r does nothing', () => {
    vi.useFakeTimers();
    const v = new Viewer(null, parseMarkdown('# Hi\n'), { mouse: false, source: '# Hi\n' });
    v.relayout();
    const any = v as unknown as { handle(k: object): void; message: { text: string } | null; statusBar(): string; copy(text: string, what: string): void };
    const copy = vi.spyOn(any, 'copy').mockImplementation(() => undefined);
    const key = (name: string) => any.handle({ kind: 'key', name });
    expect(any.statusBar()).toContain(' stdin ');
    key('c');
    expect(copy).toHaveBeenCalledWith('# Hi\n', 'the whole file, ');
    key('r');
    expect(any.message?.text).toBe('nothing to reload: the text came from stdin');
    vi.useRealTimers();
  });
});
