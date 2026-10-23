import { mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir, userInfo } from 'node:os';
import { join } from 'node:path';
import { afterAll, describe, expect, it } from 'vitest';
import { formatMode, formatTime, META_ROWS, metaLine, metaRows, readMeta, type Meta } from '../src/explorer/meta.js';

const dir = mkdtempSync(join(tmpdir(), 'scribe-meta-'));
afterAll(() => rmSync(dir, { recursive: true, force: true }));

describe('permissions as ls writes them', () => {
  it('gives the type, then owner, group and other', () => {
    expect(formatMode(0o100644)).toBe('-rw-r--r--');
    expect(formatMode(0o040755)).toBe('drwxr-xr-x');
    expect(formatMode(0o120777)).toBe('lrwxrwxrwx');
  });

  it('marks setuid, setgid and sticky, in capitals without execute', () => {
    expect(formatMode(0o104755)).toBe('-rwsr-xr-x');
    expect(formatMode(0o102644)).toBe('-rw-r-Sr--');
    expect(formatMode(0o041777)).toBe('drwxrwxrwt');
  });
});

describe('the change time', () => {
  const now = new Date(2026, 9, 23, 15, 0);
  it('shows the time for recent changes and the year for old or future ones', () => {
    expect(formatTime(new Date(2026, 9, 3, 9, 5), now)).toBe('Oct  3 09:05');
    expect(formatTime(new Date(2025, 0, 2, 9, 5), now)).toBe('Jan  2  2025');
    expect(formatTime(new Date(2027, 0, 2, 9, 5), now)).toBe('Jan  2  2027');
  });
});

describe('the line m shows', () => {
  const base: Meta = { name: 'a.md', mode: 0o100644, owner: 'me', group: 'staff', size: 1536, mtime: new Date(2026, 9, 23, 14, 10), entries: null, link: null };
  const now = new Date(2026, 9, 23, 15, 0);
  it('reads as ls -la does, a folder counting its entries', () => {
    expect(metaLine(base, now)).toBe('-rw-r--r--  me  staff  1.5 KB  Oct 23 14:10  a.md');
    expect(metaLine({ ...base, name: 'docs', mode: 0o040755, entries: 1 }, now)).toContain('  1 entry  ');
    expect(metaLine({ ...base, name: 'l', mode: 0o120755, link: 'a.md' }, now)).toMatch(/ l -> a\.md$/);
  });

  it('gives the strip one value per row, as many rows as it has', () => {
    const rows = metaRows(base, now);
    expect(rows).toEqual(['a.md', '-rw-r--r--', 'me staff', '1.5 KB', 'Oct 23 14:10']);
    expect(rows).toHaveLength(META_ROWS);
  });

  it('reads a real file, folder and symlink, and names the user running scribe', async () => {
    writeFileSync(join(dir, 'f.txt'), 'hello');
    mkdirSync(join(dir, 'sub'));
    writeFileSync(join(dir, 'sub', 'x'), '');
    symlinkSync('f.txt', join(dir, 'ln'));
    const file = await readMeta(join(dir, 'f.txt'));
    expect(file).toMatchObject({ name: 'f.txt', size: 5, owner: userInfo().username, link: null });
    expect((await readMeta(join(dir, 'sub'))).entries).toBe(1);
    expect((await readMeta(join(dir, 'ln'))).link).toBe('f.txt');
  });
});
