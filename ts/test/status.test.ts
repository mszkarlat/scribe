// Changed files against HEAD, for the changed-files modes (d / D).
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, utimesSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { changedFiles, headSource, parseStatus } from '../src/explorer/status.js';

describe('parseStatus', () => {
  it('reads each kind of change against HEAD', () => {
    const entries = [' M edited.md', 'M  staged.md', 'MM both.md', ' D gone.md', 'D  removed.md', 'A  added.md', '?? new file.md', 'R  moved.md', 'was.md', ' T link'];
    expect(parseStatus(entries, '')).toEqual([
      { path: 'added.md', kind: 'A' },
      { path: 'both.md', kind: 'M', headPath: 'both.md' },
      { path: 'edited.md', kind: 'M', headPath: 'edited.md' },
      { path: 'gone.md', kind: 'D', headPath: 'gone.md' },
      { path: 'link', kind: 'M', headPath: 'link' },
      { path: 'moved.md', kind: 'R', headPath: 'was.md' },
      { path: 'new file.md', kind: 'A' },
      { path: 'removed.md', kind: 'D', headPath: 'removed.md' },
      { path: 'staged.md', kind: 'M', headPath: 'staged.md' },
    ]);
  });

  it('drops changes that leave nothing different from HEAD, and nested repos', () => {
    expect(parseStatus(['AD added-then-deleted.md', '?? nested/'], '')).toEqual([]);
  });

  it('reads a file renamed then deleted as its old path deleted', () => {
    expect(parseStatus(['RD new.md', 'old.md'], '')).toEqual([{ path: 'old.md', kind: 'D', headPath: 'old.md' }]);
  });

  it('reads a file deleted from the index but still on disk as modified', () => {
    expect(parseStatus(['D  kept.md', '?? kept.md'], '')).toEqual([{ path: 'kept.md', kind: 'M', headPath: 'kept.md' }]);
  });

  it('reads merge conflicts against HEAD (our side)', () => {
    const entries = ['UU a', 'AA b', 'DD c', 'AU d', 'UD e', 'UA f', 'DU g'];
    expect(parseStatus(entries, '').map(f => `${f.kind} ${f.path} ${f.headPath ?? '-'}`)).toEqual(['M a a', 'M b b', 'D c c', 'M d d', 'M e e', 'A f -', 'A g -']);
  });

  it('reads a rename or an add made with git add -N (in the work tree column)', () => {
    expect(parseStatus([' R moved.md', 'was.md', ' A new.md', ' M after.md'], '')).toEqual([
      { path: 'after.md', kind: 'M', headPath: 'after.md' },
      { path: 'moved.md', kind: 'R', headPath: 'was.md' },
      { path: 'new.md', kind: 'A' },
    ]);
  });

  it('makes paths relative to the browsed folder, keeping HEAD paths repo-relative', () => {
    expect(parseStatus([' M docs/a.md', 'R  docs/b.md', 'old/b.md', ' M top.md'], 'docs/')).toEqual([
      { path: 'a.md', kind: 'M', headPath: 'docs/a.md' },
      { path: 'b.md', kind: 'R', headPath: 'old/b.md' },
    ]);
  });

  it('stops at a rename cut off before its old path', () => {
    expect(parseStatus([' M a.md', 'R  b.md'], '')).toEqual([{ path: 'a.md', kind: 'M', headPath: 'a.md' }]);
  });
});

describe('changedFiles', () => {
  let root: string;
  const git = (...a: string[]) => execFileSync('git', ['-c', 'user.name=t', '-c', 'user.email=t@t', ...a], { cwd: root, stdio: 'ignore' });
  beforeEach(() => {
    root = mkdtempSync(join(tmpdir(), 'scribe-status-'));
    mkdirSync(join(root, 'docs'));
    writeFileSync(join(root, 'docs', 'a.md'), 'a\n');
    writeFileSync(join(root, 'docs', 'b.md'), 'b\n');
    writeFileSync(join(root, 'top.md'), 'top\n');
    writeFileSync(join(root, '.gitignore'), '*.log\n');
    git('init', '-q');
    git('add', '.');
    git('commit', '-qm', 'x');
  });
  afterEach(() => rmSync(root, { recursive: true, force: true }));

  it('lists modified, untracked, deleted and renamed files, but not ignored ones', async () => {
    writeFileSync(join(root, 'docs', 'a.md'), 'a changed\n');
    mkdirSync(join(root, 'docs', 'new'));
    writeFileSync(join(root, 'docs', 'new', 'c.md'), 'c\n');
    writeFileSync(join(root, 'debug.log'), '');
    rmSync(join(root, 'top.md'));
    git('mv', 'docs/b.md', 'docs/b2.md');
    const list = await changedFiles(root);
    expect(list).toEqual({
      partial: false,
      files: [
        { path: 'docs/a.md', kind: 'M', headPath: 'docs/a.md' },
        { path: 'docs/b2.md', kind: 'R', headPath: 'docs/b.md' },
        { path: 'docs/new/c.md', kind: 'A' },
        { path: 'top.md', kind: 'D', headPath: 'top.md' },
      ],
    });
  });

  it('from a subfolder lists only its changes, relative to it', async () => {
    writeFileSync(join(root, 'docs', 'a.md'), 'a changed\n');
    writeFileSync(join(root, 'top.md'), 'top changed\n');
    expect((await changedFiles(join(root, 'docs')))?.files).toEqual([{ path: 'a.md', kind: 'M', headPath: 'docs/a.md' }]);
  });

  it('lists nothing in a clean tree, and does not touch the index', async () => {
    // Same content, newer time: a plain `git status` would refresh the index and rewrite it.
    const later = new Date(Date.now() + 10_000);
    utimesSync(join(root, 'docs', 'a.md'), later, later);
    const before = readFileSync(join(root, '.git', 'index'));
    expect(await changedFiles(root)).toEqual({ files: [], partial: false });
    expect(readFileSync(join(root, '.git', 'index')).equals(before)).toBe(true);
  });

  it('is null outside a work tree, and ignores a GIT_DIR inherited from the shell', async () => {
    const outside = mkdtempSync(join(tmpdir(), 'scribe-status-out-'));
    try {
      expect(await changedFiles(outside)).toBeNull();
      vi.stubEnv('GIT_DIR', join(outside, '.git'));
      writeFileSync(join(root, 'top.md'), 'changed\n');
      expect((await changedFiles(root))?.files.map(f => f.path)).toEqual(['top.md']);
    } finally {
      vi.unstubAllEnvs();
      rmSync(outside, { recursive: true, force: true });
    }
  });

  it('marks a list cut at the limit as partial', async () => {
    writeFileSync(join(root, 'docs', 'a.md'), 'x\n');
    writeFileSync(join(root, 'docs', 'b.md'), 'x\n');
    expect((await changedFiles(root, undefined, 1))?.partial).toBe(true);
  });
});

describe('headSource', () => {
  it('reads a file as HEAD has it, by its repo-relative path, from any folder in the repo', async () => {
    const root = mkdtempSync(join(tmpdir(), 'scribe-head-'));
    try {
      mkdirSync(join(root, 'docs'));
      writeFileSync(join(root, 'docs', 'a.md'), 'committed\n');
      const git = (...a: string[]) => execFileSync('git', ['-c', 'user.name=t', '-c', 'user.email=t@t', ...a], { cwd: root, stdio: 'ignore' });
      git('init', '-q');
      git('add', '.');
      git('commit', '-qm', 'x');
      writeFileSync(join(root, 'docs', 'a.md'), 'edited\n');
      expect(await headSource(join(root, 'docs'), 'docs/a.md')).toBe('committed\n');
      await expect(headSource(root, 'docs/missing.md')).rejects.toThrow();
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });
});
