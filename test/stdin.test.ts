// Markdown read from stdin: `cat FILE | scribe` and `scribe -`.
import { execFileSync } from 'node:child_process';
import { join } from 'node:path';
import { describe, expect, it, vi } from 'vitest';
import { parseMarkdown } from '../src/document.js';
import { Viewer } from '../src/viewer.js';

const CLI = join(import.meta.dirname, '..', 'src', 'cli.ts');
const run = (args: string[], input: string): string =>
  execFileSync(process.execPath, ['--import', 'tsx', CLI, ...args], { input, encoding: 'utf8', env: { ...process.env, COLUMNS: '40', XDG_CONFIG_HOME: '/nonexistent-scribe-test' } });

describe('stdin', () => {
  it('renders piped markdown, with - or with no argument', () => {
    for (const args of [['-'], []]) {
      const out = run(args, '# Title\n\n* one\n');
      expect(out, args.join(' ')).toContain('Title');
      expect(out).toContain('• one');
    }
  }, 30_000);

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
