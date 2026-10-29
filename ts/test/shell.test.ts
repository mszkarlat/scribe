import { describe, expect, it } from 'vitest';
import { shellCommand, shellFolder, shellOutcome } from '../src/nav/shell.js';

describe('shell command', () => {
  it('runs $SHELL, or sh when it is unset or blank', () => {
    expect(shellCommand({ SHELL: '/bin/zsh' })).toEqual({ file: '/bin/zsh', name: 'zsh' });
    expect(shellCommand({ SHELL: '  ' })).toEqual({ file: 'sh', name: 'sh' });
    expect(shellCommand({})).toEqual({ file: 'sh', name: 'sh' });
  });
});

describe('shell folder', () => {
  const base = { cursor: null, shown: null, root: null, cwd: '/work' };

  it('starts in the folder under the cursor, or the parent of a file or an unreadable folder', () => {
    expect(shellFolder({ ...base, cursor: { path: '/r/docs', kind: 'dir' }, shown: '/r/a.md' })).toBe('/r/docs');
    expect(shellFolder({ ...base, cursor: { path: '/r/docs/a.md', kind: 'file' } })).toBe('/r/docs');
    expect(shellFolder({ ...base, cursor: { path: '/r/locked', kind: 'error' } })).toBe('/r');
  });

  it('falls back to the shown file, then the browsed folder, then the working folder', () => {
    expect(shellFolder({ ...base, shown: '/r/docs/a.md', root: '/r' })).toBe('/r/docs');
    expect(shellFolder({ ...base, root: '/r' })).toBe('/r');
    expect(shellFolder(base)).toBe('/work');
  });
});

describe('shell outcome', () => {
  const cmd = { file: '/bin/zsh', name: 'zsh' };

  it('says nothing for any exit status, since it is the last command\'s', () => {
    expect(shellOutcome(cmd, { code: 0, signal: null, error: null })).toBeNull();
    expect(shellOutcome(cmd, { code: 1, signal: null, error: null })).toBeNull();
  });

  it('reports a start failure or a kill', () => {
    expect(shellOutcome(cmd, { code: null, signal: null, error: 'spawn ENOENT' })).toBe('could not start shell "zsh": spawn ENOENT');
    expect(shellOutcome(cmd, { code: null, signal: 'SIGKILL', error: null })).toBe('shell "zsh" was killed (SIGKILL)');
  });
});
