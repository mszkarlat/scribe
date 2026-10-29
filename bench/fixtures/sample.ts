import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { chmodSync, mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { execFileSync, spawn } from 'node:child_process';
import { join } from 'node:path';
import { FileTree } from '../src/explorer/tree.js';
import { Explorer, fitName, indentOf, type ChangeCount } from '../src/explorer/pane.js';
import { parseGrepCounts } from '../src/explorer/grep.js';
import { formatSize, loadFile, PREVIEW_MAX_BYTES } from '../src/explorer/load.js';
import { gitFiles, listFiles, walkFiles } from '../src/explorer/files.js';
import { Finder, folderList } from '../src/explorer/finder.js';
import { parseCode, parseMarkdown } from '../src/document.js';
import { Viewer } from '../src/viewer.js';
import { stripAnsi } from './helpers.js';
import { onBackground, RESET, renderSegments, seg, sgr, textWidth } from '../src/style/text.js';
import { C, currentChangeStyle, sidebarBackground, theme } from '../src/style/theme.js';

let root: string;
beforeEach(() => {
  root = mkdtempSync(join(tmpdir(), 'scribe-explorer-'));
  mkdirSync(join(root, 'docs', 'deep'), { recursive: true });
  mkdirSync(join(root, '.git'));
  writeFileSync(join(root, 'docs', 'guide.md'), '# Guide\n');
  writeFileSync(join(root, 'docs', 'deep', 'x.sh'), 'echo hi\n');
  writeFileSync(join(root, 'file10.md'), '');
  writeFileSync(join(root, 'file2.md'), '');
  writeFileSync(join(root, 'README.md'), '# Read me\n');
  writeFileSync(join(root, '.env'), 'A=1\n');
});
afterEach(() => rmSync(root, { recursive: true, force: true }));

const names = (t: { rows(): { name: string; depth: number }[] }) => t.rows().map(r => '  '.repeat(r.depth) + r.name);

describe('file tree', () => {
  it('lists everything, folders first, names in natural order, hidden entries included', () => {
    expect(names(new FileTree(root))).toEqual(['.git', 'docs', '.env', 'file2.md', 'file10.md', 'README.md']);
  });

  it('reads a folder only when opened, and nests its entries', () => {
    const t = new FileTree(root);
    t.expand(join(root, 'docs'));
    expect(names(t)).toEqual(['.git', 'docs', '  deep', '  guide.md', '.env', 'file2.md', 'file10.md', 'README.md']);
    t.reveal(join(root, 'docs', 'deep', 'x.sh'));
    expect(names(t)).toContain('    x.sh');
    t.collapse(join(root, 'docs'));
    expect(names(t)).not.toContain('  deep');
  });

  it('shows a chain of folders each holding only the next as one row, standing for the last', () => {
    mkdirSync(join(root, 'src', 'a', 'b'), { recursive: true });
    writeFileSync(join(root, 'src', 'a', 'b', 'f.ts'), '');
    const t = new FileTree(root);
    const chain = t.rows().find(r => r.name === 'src/a/b');
    expect(chain).toMatchObject({ path: join(root, 'src', 'a', 'b'), kind: 'dir', depth: 0, open: false });
    t.expand(chain!.path);
    expect(names(t)).toContain('  f.ts');
    // A folder holding a file besides its folder is not chained.
    writeFileSync(join(root, 'src', 'a', 'g.ts'), '');
    t.refresh();
    expect(names(t)).toContain('src/a');
  });

  it('stops a chain that never ends (a symlink to the folder above) after 64 hops', () => {
    const endless = new FileTree(root, { readdir: () => [{ name: 'x', isDirectory: () => true, isSymbolicLink: () => false }], isDirectory: () => true });
    expect(endless.rows()[0]!.name.split('/').length).toBe(65);
  });

  it('shows a symlinked folder as a folder, a broken link as a file', () => {
    symlinkSync(join(root, 'docs'), join(root, 'linked'));
    symlinkSync(join(root, 'missing'), join(root, 'broken'));
    const rows = new FileTree(root).rows();
    expect(rows.find(r => r.name === 'linked')?.kind).toBe('dir');
    expect(rows.find(r => r.name === 'broken')?.kind).toBe('file');
  });

  it('shows an unreadable folder as a row under it instead of failing', () => {
    const t = new FileTree(root, {
      readdir: p => { if (p.endsWith('docs')) throw Object.assign(new Error('no'), { code: 'EACCES' }); return [{ name: 'docs', isDirectory: () => true, isSymbolicLink: () => false }]; },
      isDirectory: () => true,
    });
    t.expand(join(root, 'docs'));
    expect(t.rows().map(r => [r.kind, r.name, r.depth])).toEqual([['dir', 'docs', 0], ['error', '(permission denied)', 1]]);
  });

  it('picks up new files on refresh', () => {
    const t = new FileTree(root);
    t.rows();
    writeFileSync(join(root, 'new.md'), '');
    expect(names(t)).not.toContain('new.md');
    t.refresh();
    expect(names(t)).toContain('new.md');
  });
});

describe('explorer pane', () => {
  it('cuts a long name in the middle, keeping its extension', () => {
    const plain = (segs: { text: string }[]) => segs.map(x => x.text).join('');
    expect(plain(fitName([seg('short.ts')], 20, 3, {}))).toBe('short.ts');
    expect(plain(fitName([seg('a-very-long-component-name.tsx')], 16, 4, {}))).toBe('a-very-lo…me.tsx');
    expect(plain(fitName([seg('abcdefgh')], 4, 0, {}))).toBe('abc…');
  });

  it('indents 2 cells a level near the root, 1 deeper', () => {
    expect([0, 1, 2, 3, 5].map(indentOf)).toEqual([0, 2, 4, 5, 7]);
  });

  it('goes up from a file to the chain row it is under', () => {
    mkdirSync(join(root, 'src', 'a'), { recursive: true });
    writeFileSync(join(root, 'src', 'a', 'f.ts'), '');
    const e = new Explorer(root);
    e.select(join(root, 'src', 'a', 'f.ts'));
    e.key('left', 20);
    expect(e.current?.name).toBe('src/a');
  });

  it('opens a folder at its README, else at its first file', () => {
    expect(new Explorer(root).initialFile()).toBe(join(root, 'README.md'));
    rmSync(join(root, 'README.md'));
    expect(new Explorer(root).initialFile()).toBe(join(root, 'file2.md')); // not .env
    for (const f of ['file2.md', 'file10.md']) rmSync(join(root, f));
    expect(new Explorer(root).initialFile()).toBe(join(root, '.env')); // hidden only when nothing else
  });

  it('previews files as the cursor moves, opens folders with →, goes up with ←', () => {
    const e = new Explorer(root);
    expect(e.key('j', 20)).toEqual({}); // onto docs: a folder, nothing to show
    expect(e.key('right', 20)).toEqual({}); // opens it
    expect(e.key('right', 20)).toEqual({}); // onto deep
    expect(e.key('j', 20)).toEqual({ preview: join(root, 'docs', 'guide.md') });
    expect(e.key('right', 20)).toEqual({ focusViewer: true });
    expect(e.key('left', 20)).toEqual({}); // up to docs
    expect(e.current?.name).toBe('docs');
    e.key('left', 20); // closes it
    expect(e.rows.some(r => r.name === 'guide.md')).toBe(false);
    expect(e.key('q', 20)).toBeNull(); // not the explorer's: the viewer handles it
    expect(e.key('h', 20)).toBeNull(); // cd .. and the cd box are the viewer's
    expect(e.key('l', 20)).toBeNull();
  });

  it('space acts as Enter: it opens and closes a folder, and moves the keys to a file', () => {
    const e = new Explorer(root);
    e.select(join(root, 'docs'));
    e.key(' ', 20);
    expect(e.rows.some(r => r.name === 'guide.md')).toBe(true);
    expect(e.current?.name).toBe('docs'); // not paged down
    e.key(' ', 20);
    expect(e.rows.some(r => r.name === 'guide.md')).toBe(false);
    e.key(' ', 20);
    e.select(join(root, 'docs', 'guide.md'));
    expect(e.key(' ', 20)).toEqual({ focusViewer: true });
  });

  it('keeps the cursor on screen and draws exactly the width asked for', () => {
    for (let i = 0; i < 30; i++) writeFileSync(join(root, `f${String(i).padStart(2, '0')}-${'long'.repeat(5)}.md`), '');
    const e = new Explorer(root);
    e.key('G', 10);
    const rows = e.render(16, 10, true, null);
    expect(rows).toHaveLength(10);
    for (const r of rows) expect(stripAnsi(r)).toHaveLength(16);
    expect(stripAnsi(rows[9]!)).toContain('README');
  });

  it('never draws a control character, line break or tab from a file name', () => {
    writeFileSync(join(root, 'evil\x1b]0;x\x07.md'), '');
    writeFileSync(join(root, 'two\nlines\tand tab.md'), '');
    const rows = new Explorer(root).render(40, 12, false, null);
    expect(rows.join('')).not.toMatch(/\x1b\]|\x07|\n|\t/);
    expect(rows.map(stripAnsi).find(r => r.includes('two'))).toContain('two?lines?and tab.md');
  });

  it('draws a coloured Nerd Font icon before each name only with icons on, rows staying width wide', () => {
    writeFileSync(join(root, 'constructor'), ''); // no extension, a name Object.prototype has
    const e = new Explorer(root, { icons: true });
    const rows = e.render(30, 10, false, null);
    for (const r of rows) expect(textWidth(stripAnsi(r))).toBe(30);
    const plain = rows.map(stripAnsi);
    expect(plain.find(r => r.includes('README.md'))).toContain('\ue609 README.md');
    expect(plain.find(r => r.includes('.git'))).toContain('▸ \ue5fb .git');
    expect(plain.find(r => r.includes('docs'))).toContain('▸ \ue5ff docs');
    expect(plain.find(r => r.includes('constructor'))).toContain('\u{f0214} constructor');
    // The icon is coloured, the name in the row's own style.
    expect(rows.join('')).toContain(renderSegments([seg('\ue609 ', { fg: C.brightWhite })]).replace(RESET, ''));
    expect(new Explorer(root).render(30, 10, false, null).join('')).not.toContain('\ue609');
  });

  it('paints every cell of a row on the darker sidebar background', () => {
    expect(sidebarBackground('#1a1b26')).toBe('\x1b[48;2;21;22;30m'); // 80% of tokyonight's background
    expect(sidebarBackground('#000000')).toBeNull(); // nothing darker than black
    expect(sidebarBackground(null)).toBeNull(); // the terminal did not say
    // The current change: a faint lift of a dark background, a faint shade of a light one, grey when unknown.
    expect(currentChangeStyle('#1a1b26')).toEqual({ bgSgr: '48;2;49;50;60' });
    expect(currentChangeStyle('#ffffff')).toEqual({ bgSgr: '48;2;240;240;240' });
    expect(currentChangeStyle(null)).toBe(theme.changeCurrent);
    const e = new Explorer(root, { icons: true });
    const bg = sidebarBackground('#1a1b26')!;
    for (const row of e.render(30, 10, true, null)) {
      const tinted = onBackground(row, bg);
      expect(tinted.startsWith(bg)).toBe(true);
      // After every reset but the last, the background comes straight back: no cell on the viewer's.
      const parts = tinted.split(RESET);
      for (const part of parts.slice(1, -1)) expect(part.startsWith(bg)).toBe(true);
      expect(parts.at(-1)).toBe('');
    }
  });

  it('keys act on the cursor in view after the wheel scrolled it away', () => {
    for (let i = 0; i < 30; i++) mkdirSync(join(root, `d${String(i).padStart(2, '0')}`));
    const e = new Explorer(root);
    e.wheel(20, 10);
    e.key('right', 10); // opens .git, the cursor row: scrolled back into view
    expect(stripAnsi(e.render(30, 10, true, null)[1]!)).toContain('.git');
  });

  it('after a refresh, a cursor whose folder is gone moves to the nearest folder still there', () => {
    mkdirSync(join(root, 'docs', 'deep', 'gone'));
    writeFileSync(join(root, 'docs', 'deep', 'gone', 'f.md'), '');
    const e = new Explorer(root);
    e.select(join(root, 'docs', 'deep', 'gone', 'f.md'));
    rmSync(join(root, 'docs', 'deep', 'gone'), { recursive: true });
    e.refresh(20);
    expect(e.current?.path).toBe(join(root, 'docs', 'deep'));
  });

  it('forgets a deleted folder on refresh: it comes back closed', () => {
    const e = new Explorer(root);
    e.select(join(root, 'docs', 'deep', 'x.sh'));
    rmSync(join(root, 'docs'), { recursive: true });
    e.refresh(20);
    mkdirSync(join(root, 'docs', 'deep'), { recursive: true });
    e.refresh(20);
    expect(e.tree.isOpen(join(root, 'docs'))).toBe(false);
  });
});

describe('re-rooting (a cd at the ! prompt)', () => {
  it('browses the new folder from the top, every folder closed', () => {
    const e = new Explorer(root);
    e.tree.expand(join(root, 'docs'));
    e.setRoot(join(root, 'docs'));
    expect(e.tree.root).toBe(join(root, 'docs'));
    expect(e.rows.map(r => r.name)).toEqual(['deep', 'guide.md']);
    expect(e.current?.name).toBe('deep');
  });
});

describe('ignored files (greyed)', () => {
  it('greys what git ignores, and everything under an ignored folder', async () => {
    execFileSync('git', ['init', '-q'], { cwd: root });
    writeFileSync(join(root, '.gitignore'), 'node_modules/\n*.log\n');
    mkdirSync(join(root, 'node_modules', 'pkg'), { recursive: true });
    writeFileSync(join(root, 'node_modules', 'pkg', 'a.js'), '');
    writeFileSync(join(root, 'docs', 'deep', 'x.log'), '');
    const e = new Explorer(root);
    expect(await e.loadIgnored()).toBe(true);
    expect(e.isIgnored(join(root, 'node_modules'))).toBe(true);
    expect(e.isIgnored(join(root, 'node_modules', 'pkg', 'a.js'))).toBe(true);
    expect(e.isIgnored(join(root, 'docs', 'deep', 'x.log'))).toBe(true);
    expect(e.isIgnored(join(root, 'docs'))).toBe(false);
    expect(e.isIgnored(join(root, 'README.md'))).toBe(false);
    const row = e.render(40, 12, false, null).find(r => stripAnsi(r).includes('node_modules'));
    expect(row).toContain(sgr({ ...theme.explorerDir, ...theme.explorerIgnored }));
  });

  it('greys everything when the browsed folder is itself ignored, at any depth', async () => {
    execFileSync('git', ['init', '-q'], { cwd: root });
    writeFileSync(join(root, '.gitignore'), 'docs/\n');
    for (const at of [join(root, 'docs'), join(root, 'docs', 'deep')]) {
      const e = new Explorer(at);
      expect(await e.loadIgnored()).toBe(true);
      expect(e.rows.every(r => e.isIgnored(r.path))).toBe(true);
    }
  });

  it('drops a lookup a later one replaced', async () => {
    execFileSync('git', ['init', '-q'], { cwd: root });
    const e = new Explorer(root);
    const first = e.loadIgnored();
    const second = e.loadIgnored();
    expect(await first).toBe(false);
    expect(await second).toBe(true);
  });

  it('greys nothing outside a git work tree', async () => {
    const e = new Explorer(root);
    expect(await e.loadIgnored()).toBe(true);
    expect(e.isIgnored(join(root, 'README.md'))).toBe(false);
  });
});

describe('find a file (p)', () => {
  it('in a git repo lists what git does: ignored folders left out, untracked files in', async () => {
    execFileSync('git', ['init', '-q'], { cwd: root });
    mkdirSync(join(root, 'node_modules', 'pkg'), { recursive: true });
    writeFileSync(join(root, 'node_modules', 'pkg', 'readme.md'), '');
    writeFileSync(join(root, '.gitignore'), 'node_modules/\n.env\n');
    const list = await gitFiles(root, 1000);
    expect(list?.paths.sort()).toEqual(['.gitignore', 'README.md', 'docs/deep/x.sh', 'docs/guide.md', 'file10.md', 'file2.md']);
    expect(list?.partial).toBe(false);
    expect((await gitFiles(root, 2))?.partial).toBe(true);
    // A folder git ignores lists nothing from git: it is walked instead.
    expect((await listFiles(join(root, 'node_modules'), new AbortController().signal)).paths).toEqual(['pkg/readme.md']);
  });

  it('leaves out deleted files and nested repos, and ignores a GIT_DIR inherited from the shell', async () => {
    const git = (...a: string[]) => execFileSync('git', ['-c', 'user.name=t', '-c', 'user.email=t@t', ...a], { cwd: root, stdio: 'ignore' });
    git('init', '-q');
    git('add', '.');
    git('commit', '-qm', 'x');
    rmSync(join(root, 'file2.md'));
    mkdirSync(join(root, 'nested'));
    execFileSync('git', ['init', '-q'], { cwd: join(root, 'nested') });
    writeFileSync(join(root, 'nested', 'n.md'), '');
    const other = mkdtempSync(join(tmpdir(), 'scribe-other-'));
    execFileSync('git', ['init', '-q'], { cwd: other });
    vi.stubEnv('GIT_DIR', join(other, '.git'));
    try {
      const list = await gitFiles(root, 1000);
      expect(list?.paths).toContain('README.md');
      expect(list?.paths).not.toContain('file2.md');
      expect(list?.paths.some(p => p.startsWith('nested'))).toBe(false);
    } finally {
      vi.unstubAllEnvs();
      rmSync(other, { recursive: true, force: true });
    }
  });

  it('reports a browsed folder that is gone instead of listing nothing', async () => {
    await expect(listFiles(join(root, 'gone'), new AbortController().signal)).rejects.toThrow(/ENOENT/);
  });

  it('outside a repo walks the folders, skipping .git and node_modules, up to the limit', async () => {
    symlinkSync(join(root, 'docs'), join(root, 'linked')); // a link to a folder is not a file
    mkdirSync(join(root, 'node_modules'));
    writeFileSync(join(root, 'node_modules', 'x.md'), '');
    writeFileSync(join(root, '.git', 'config'), '');
    expect(await gitFiles(root, 1000)).toBeNull(); // not a work tree
    const list = await walkFiles(root, 1000);
    expect(list.paths).toEqual(['.env', 'README.md', 'file10.md', 'file2.md', 'docs/guide.md', 'docs/deep/x.sh']);
    expect(await walkFiles(root, 3)).toMatchObject({ paths: ['.env', 'README.md', 'file10.md'], partial: true });
    // Stopped (scribe quitting): the walk ends instead of reading on.
    await expect(walkFiles(root, 1000, AbortSignal.abort())).rejects.toThrow();
  });

  it('narrows by file name, ignoring case, not by folder', () => {
    const f = new Finder('file');
    f.setList({ paths: ['docs/guide.md', 'guides/a.md', 'GUIDE-2.md'], from: 'walk', partial: false });
    f.setQuery('guide');
    expect(f.matches.map(i => f.list!.paths[i])).toEqual(['docs/guide.md', 'GUIDE-2.md']);
    f.move(5);
    expect(f.selected()).toBe('GUIDE-2.md');
  });
});

describe('the cd box', () => {
  it('offers every folder holding a listed file, once each, in the order first met', () => {
    const list = { paths: ['README.md', 'docs/guide.md', 'docs/deep/x.sh', 'src/a.ts', 'docs/b.md'], from: 'git' as const, partial: false };
    expect(folderList(list).paths).toEqual(['docs', 'docs/deep', 'src']);
  });
});

describe('loading a picked file', () => {
  it('shows text, and a notice for binaries, large files, folders and missing files', async () => {
    expect((await loadFile(join(root, 'README.md'))).text).toBe(true);
    writeFileSync(join(root, 'b.bin'), Buffer.from([1, 0, 2]));
    const note = async (p: string, max?: number) => JSON.stringify((await loadFile(p, max)).tree);
    expect(await note(join(root, 'b.bin'))).toContain('binary file (3 bytes)');
    expect(await note(join(root, 'README.md'), 4)).toContain('large file');
    expect(await note(join(root, 'docs'))).toContain('a folder');
    expect(await note(join(root, 'gone.md'))).toContain('no longer exists');
    expect(PREVIEW_MAX_BYTES).toBeGreaterThan(1024 * 1024);
    expect(formatSize(1536)).toBe('1.5 KB');
    expect(formatSize(1024 * 1024 - 1)).toBe('1.0 MB');
    expect(formatSize(999)).toBe('999 bytes');
    expect(formatSize(1000 * 1024 * 1024)).toBe('1.0 GB'); // never four digits: not 1000 MB
    symlinkSync(join(root, 'nowhere'), join(root, 'dangling.md'));
    expect(await note(join(root, 'dangling.md'))).toContain('broken symbolic link');
  });

  it('never reads a pipe (it would block)', async () => {
    const fifo = join(root, 'pipe');
    execFileSync('mkfifo', [fifo]);
    expect(JSON.stringify((await loadFile(fifo)).tree)).toContain('not a regular file');
  });

  it.skipIf(process.getuid?.() === 0)('reports an unreadable file', async () => {
    const p = join(root, 'secret.md');
    writeFileSync(p, 'x');
    chmodSync(p, 0);
    expect(JSON.stringify((await loadFile(p)).tree)).toContain('permission denied');
  });
});

describe('viewer in browse mode', () => {
  const long = (title: string) => [`# ${title}`, ...Array.from({ length: 80 }, (_, i) => `Paragraph ${i}.`)].join('\n\n');

  function browse() {
    const explorer = new Explorer(root);
    const select = vi.fn();
    const v = new Viewer(join(root, 'README.md'), parseMarkdown(long('A')), { mouse: false, explorer, select, source: long('A') });
    v.relayout();
    const any = v as unknown as { handle(k: object): void; marks: unknown; top: number; focus: string; search: { matches: unknown[] } | null; layoutCols: number; noMarks: string; statusBar(): string };
    const key = (name: string) => any.handle({ kind: 'key', name });
    return { v, any, key, select };
  }

  it('< and > narrow and widen the explorer, the document taking the rest, within bounds', () => {
    const { any, key } = browse();
    const cols = () => (any as unknown as { explorerCols: number }).explorerCols;
    const before = { explorer: cols(), doc: any.layoutCols };
    key('>');
    expect(cols()).toBe(before.explorer + 4);
    expect(any.layoutCols).toBe(before.doc - 4);
    for (let i = 0; i < 40; i++) key('<');
    expect(cols()).toBe(12);
    for (let i = 0; i < 40; i++) key('>');
    expect(any.layoutCols).toBe(30);
  });

  it('starts with the explorer focused, j/k preview, Tab and t move the focus', () => {
    const { any, key, select } = browse();
    expect(any.focus).toBe('explorer');
    key('G');
    key('k');
    expect(select).toHaveBeenLastCalledWith(join(root, 'file10.md'));
    key('tab');
    expect(any.focus).toBe('viewer');
    key('j'); // scrolls the document now
    expect(any.top).toBe(1);
    key('t'); // hides the explorer
    expect(any.focus).toBe('viewer');
    key('t'); // shows it, with the keys
    expect(any.focus).toBe('explorer');
  });

  it('turns the divider cyan while the viewer has the keys', () => {
    const { any, key } = browse();
    const frames: string[][] = [];
    const internals = any as unknown as { running: boolean; screen: { frame(body: readonly string[]): void } };
    internals.running = true;
    internals.screen.frame = body => { frames.push([...body]); };
    const cyanBar = renderSegments([seg('│', theme.explorerBorderViewer)]);
    key('tab');
    expect(frames.at(-1)![0]).toContain(cyanBar);
    key('tab');
    expect(frames.at(-1)![0]).not.toContain(cyanBar);
  });

  it('lays the document out in the pane right of the explorer, and in the whole width without it', () => {
    const { any, key } = browse();
    const cols = process.stdout.columns || 80;
    expect(any.layoutCols).toBeLessThan(cols);
    key('t');
    expect(any.layoutCols).toBe(cols);
  });

  it('opens another file without change markers, at its remembered position, keeping a search', () => {
    const { v, any, key } = browse();
    key('tab');
    key('/'); for (const c of 'paragraph') key(c); key('enter');
    expect(any.search?.matches.length).toBe(80);
    const next = long('B').replace('Paragraph 5.', 'Other 5.');
    expect(v.open(join(root, 'docs', 'guide.md'), parseMarkdown(next), next, { line: 41, row: 0, rows: 1 })).toBe(true);
    expect(any.marks).toBeNull();
    expect(any.noMarks).toBe('unchanged');
    expect(any.top).toBeGreaterThan(10);
    expect(any.search?.matches.length).toBe(79);
    expect(stripAnsi(any.statusBar())).toContain(join('docs', 'guide.md'));
    // The kept search counts from where the file opened, not from its top.
    const s = any.search as unknown as { matches: { line: number }[]; current: number };
    expect(s.matches[s.current]!.line).toBeGreaterThanOrEqual(any.top);
  });

  it('p finds a file anywhere: Enter shows it, reveals it in the tree and gives the keys to the viewer', async () => {
    const { any, key, select } = browse();
    const explorer = (any as unknown as { explorer: Explorer }).explorer;
    key('o'); // the explorer has the keys: o opens the finder, not the outline
    expect((any as unknown as { mode: string }).mode).toBe('finder');
    await explorer.files();
    await new Promise(r => setImmediate(r));
    for (const c of 'x.s') key(c);
    key('enter');
    expect(select).toHaveBeenLastCalledWith(join(root, 'docs', 'deep', 'x.sh'));
    expect(explorer.current?.path).toBe(join(root, 'docs', 'deep', 'x.sh'));
    expect(any.focus).toBe('viewer');
  });

  it('l picks a folder by name and browses it; h browses the folder above; cd - comes back', async () => {
    const { any, key, select } = browse();
    const explorer = (any as unknown as { explorer: Explorer }).explorer;
    const internals = any as unknown as { mode: string; previousRoot: string | null };
    key('l');
    expect(internals.mode).toBe('finder');
    await explorer.files();
    await new Promise(r => setImmediate(r));
    for (const c of 'deep') key(c);
    key('enter');
    expect(internals.mode).toBe('normal');
    expect(explorer.tree.root).toBe(join(root, 'docs', 'deep'));
    expect(select).toHaveBeenLastCalledWith(join(root, 'docs', 'deep', 'x.sh')); // its first file
    expect(any.focus).toBe('explorer');
    expect(internals.previousRoot).toBe(root);
    key('h');
    expect(explorer.tree.root).toBe(join(root, 'docs'));
    expect(select).toHaveBeenLastCalledWith(join(root, 'docs', 'guide.md'));
    expect(internals.previousRoot).toBe(join(root, 'docs', 'deep'));
    // The arrows still move in the tree.
    key('g');
    key('right');
    expect(explorer.rows.map(r => r.name)).toContain('x.sh');
  });

  it('h at / stays there', () => {
    const { any, key } = browse();
    const explorer = (any as unknown as { explorer: Explorer }).explorer;
    explorer.setRoot('/');
    key('h');
    expect(explorer.tree.root).toBe('/');
    expect((any as unknown as { message: { text: string } | null }).message?.text).toBe('already at the top folder');
  });

  /** The body rows painted with the help open, at `cols` columns. */
  function helpFrame(cols: number): string[] {
    const { any, key } = browse();
    const internals = any as unknown as { running: boolean; screen: { out: { columns: number | undefined }; frame(body: readonly string[]): void } };
    const frames: string[][] = [];
    const saved = internals.screen.out.columns;
    internals.screen.out.columns = cols;
    internals.running = true;
    internals.screen.frame = body => { frames.push([...body]); };
    key('?');
    internals.screen.out.columns = saved;
    return frames.at(-1)!.map(stripAnsi);
  }

  it('the help fits an 80-column terminal, over the explorer when the pane is too narrow: no row is cut', () => {
    const rows = helpFrame(80).filter(r => r.includes('│'));
    expect(rows.length).toBeGreaterThan(10);
    for (const r of rows) expect(r.trimEnd().endsWith(' │')).toBe(true);
  });

  it('the help sits right of the explorer when the pane has room, its keys under headings', () => {
    const body = helpFrame(160);
    const top = body.find(r => r.includes('╭'))!;
    // The explorer's header and border are still drawn left of the box's corner.
    expect(top.slice(0, top.indexOf('╭'))).toMatch(/scribe-explorer-.*│/);
    expect(body.some(r => /│ Move +│/.test(r))).toBe(true);
  });

  it('asks for the file under the cursor even when it is shown, so a load in flight is cancelled', () => {
    const { key, select } = browse();
    key('G'); // README.md, the file shown
    expect(select).toHaveBeenLastCalledWith(join(root, 'README.md'));
  });
});

describe('high-risk review fixes (2026-10-20)', () => {
  it('never opens a FIFO: a writer waiting on it stays blocked through a preview', async () => {
    const fifo = join(root, 'pipe.md');
    execFileSync('mkfifo', [fifo]);
    const writer = spawn('sh', ['-c', `echo hi > '${fifo}'`]);
    let released = false;
    writer.on('exit', () => { released = true; });
    await new Promise(r => setTimeout(r, 300)); // the writer is now waiting in open()
    expect(JSON.stringify((await loadFile(fifo)).tree)).toContain('not a regular file');
    await new Promise(r => setTimeout(r, 300));
    expect(released).toBe(false); // opening the FIFO would have let the writer through
    writer.kill();
  });

  it('e on a FIFO refuses at once instead of blocking for good on reading it', async () => {
    const fifo = join(root, 'pipe');
    execFileSync('mkfifo', [fifo]);
    const v = new Viewer(fifo, parseMarkdown('*not a regular file*'), { mouse: false });
    v.relayout();
    const any = v as unknown as { running: boolean; paint(): void; edit(): Promise<void>; suspended: boolean; message: { text: string } | null };
    any.running = true;
    any.paint = () => {};
    const done = await Promise.race([any.edit().then(() => 'done'), new Promise(r => setTimeout(() => r('hung'), 2000))]);
    expect(done).toBe('done');
    expect(any.suspended).toBe(false);
    expect(any.message?.text).toBe('not a regular file: nothing to edit');
  });
});

describe('changed files only (D)', () => {
  const git = (...a: string[]) => execFileSync('git', ['-c', 'user.name=t', '-c', 'user.email=t@t', ...a], { cwd: root, stdio: 'ignore' });
  /** A repo with everything committed, then: guide.md edited, x.sh deleted, new.md added. */
  function changed() {
    git('init', '-q');
    git('add', '.');
    git('commit', '-qm', 'x');
    writeFileSync(join(root, 'docs', 'guide.md'), '# Guide, edited\n');
    rmSync(join(root, 'docs', 'deep', 'x.sh'));
    writeFileSync(join(root, 'new.md'), 'new\n');
  }

  it('the tree lists only the given files and the folders holding them, all open, deleted ones too', () => {
    const t = new FileTree(root);
    t.showOnly(['docs/deep/gone.sh', 'docs/guide.md', 'README.md']);
    expect(names(t)).toEqual(['docs', '  deep', '    gone.sh', '  guide.md', 'README.md']);
    t.showOnly(null);
    expect(names(t)).toContain('file10.md');
    expect(names(t)).toContain('  guide.md'); // folders opened meanwhile stay open
  });

  it('a folder closed while only changed files are listed stays closed when they are listed again', () => {
    const t = new FileTree(root);
    t.showOnly(['docs/guide.md', 'README.md']);
    t.collapse(join(root, 'docs'));
    t.showOnly(['docs/guide.md', 'README.md', 'new.md']);
    expect(names(t)).toEqual(['docs', 'new.md', 'README.md']);
  });

  it('shows a line under the header, a coloured letter on each file, deleted files dimmed', async () => {
    changed();
    const e = new Explorer(root);
    expect(await e.showChanges()).toBe('shown');
    expect(e.rows.map(r => r.name)).toEqual(['docs', 'deep', 'x.sh', 'guide.md', 'new.md']);
    const frame = e.render(30, 10, false, null);
    expect(stripAnsi(frame[1]!).trimEnd()).toBe(' Changed, whole file (D)');
    const row = (name: string) => frame.find(r => stripAnsi(r).includes(name))!;
    expect(stripAnsi(row('guide.md')).endsWith(' M')).toBe(true);
    expect(row('guide.md')).toContain(renderSegments([seg(' M', theme.explorerStatus.M)]));
    expect(stripAnsi(row('new.md')).endsWith(' A')).toBe(true);
    expect(row('x.sh')).toContain(sgr({ ...theme.explorerIgnored })); // deleted: dimmed
    expect(stripAnsi(row('x.sh')).endsWith(' D')).toBe(true);
    for (const r of frame) expect(textWidth(stripAnsi(r))).toBe(30);
    expect(e.render(30, 1, false, null)).toHaveLength(1); // no room for the line under the header
    // The banner takes a row: a click on the first tree row lands on it, not on the second.
    e.click(2, 0, 30, 10);
    expect(e.current?.name).toBe('docs');
    e.hideChanges();
    expect(e.rows.map(r => r.name)).toContain('file10.md');
    expect(e.current?.name).toBe('docs'); // the cursor stays on the same path
    expect(stripAnsi(e.render(30, 10, false, null)[1]!)).not.toContain('changed');
  });

  it('says when nothing changed, and turns itself off outside a git work tree', async () => {
    const e = new Explorer(root);
    expect(await e.showChanges()).toBe('not-git');
    expect(e.showingChanges).toBe(false);
    git('init', '-q');
    git('add', '.');
    git('commit', '-qm', 'x');
    expect(await e.showChanges()).toBe('shown');
    expect(e.rows).toEqual([]);
    expect(stripAnsi(e.render(40, 5, false, null)[1]!)).toContain('No changes against HEAD');
  });

  it('D in the viewer shows the first changed file when the one shown has none; D again lists every file', async () => {
    changed();
    const explorer = new Explorer(root);
    const select = vi.fn();
    const v = new Viewer(join(root, 'README.md'), parseMarkdown('# A\n'), { mouse: false, explorer, select, source: '# A\n' });
    v.relayout();
    const key = (name: string) => (v as unknown as { handle(k: object): void }).handle({ kind: 'key', name });
    key('D');
    await vi.waitFor(() => expect(select).toHaveBeenCalledWith(join(root, 'docs', 'deep', 'x.sh')));
    expect(explorer.rows.some(r => r.name === 'README.md')).toBe(false);
    key('D');
    expect(explorer.showingChanges).toBe(false);
    expect(explorer.rows.some(r => r.name === 'README.md')).toBe(true);
  });

  it('d and u no longer scroll half a page; J and K do', () => {
    const source = Array.from({ length: 200 }, (_, i) => `Line ${i}.`).join('\n\n');
    const v = new Viewer(join(root, 'README.md'), parseMarkdown(source), { mouse: false, source });
    v.relayout();
    const any = v as unknown as { handle(k: object): void; top: number };
    const key = (name: string) => any.handle({ kind: 'key', name });
    key('d');
    expect(any.top).toBe(0);
    key('J');
    const half = any.top;
    expect(half).toBeGreaterThan(0);
    key('u');
    expect(any.top).toBe(half);
    key('K');
    expect(any.top).toBe(0);
  });
});

describe('changes against HEAD (d)', () => {
  const git = (...a: string[]) => execFileSync('git', ['-c', 'user.name=t', '-c', 'user.email=t@t', ...a], { cwd: root, stdio: 'ignore' });
  const committed = ['# Guide', '', 'one', '', 'two', '', 'three', ''].join('\n');
  type Internals = { handle(k: object): void; changes: { newStart: number; newCount: number }[] | null; flashHunks: { newStart: number }[] | null; marks: { targets: unknown[] } | null; noMarks: string };

  function viewerOn(file: string, source: string) {
    const explorer = new Explorer(root);
    const select = vi.fn();
    const v = new Viewer(file, parseMarkdown(source), { mouse: false, explorer, select, source });
    v.relayout();
    const any = v as unknown as Internals;
    const key = (name: string) => any.handle({ kind: 'key', name });
    return { v, any, key, explorer, select };
  }

  beforeEach(() => {
    writeFileSync(join(root, 'docs', 'guide.md'), committed);
    git('init', '-q');
    git('add', '.');
    git('commit', '-qm', 'x');
  });

  it('marks every difference from HEAD; a later save flashes only itself', async () => {
    const edited = committed.replace('one', 'one, edited');
    writeFileSync(join(root, 'docs', 'guide.md'), edited);
    const { v, any, key, explorer } = viewerOn(join(root, 'docs', 'guide.md'), edited);
    key('d');
    await vi.waitFor(() => expect(any.changes).toEqual([{ oldStart: 3, oldCount: 1, newStart: 3, newCount: 1 }]));
    expect(explorer.showingChanges).toBe(true);
    expect(stripAnsi(explorer.render(40, 5, false, null)[1]!).trimEnd()).toBe(' File Diff');
    // The agent saves again: the markers still show both edits, the flash only the new one.
    const again = edited.replace('three', 'three, edited');
    v.update(parseMarkdown(again), again);
    expect(any.changes?.map(h => h.newStart)).toEqual([3, 7]);
    expect(any.flashHunks?.map(h => h.newStart)).toEqual([7]);
    // Saved back to what HEAD has: nothing to mark, and { } says why.
    v.update(parseMarkdown(committed), committed);
    expect(any.changes).toBeNull();
    expect(any.noMarks).toBe('same-as-head');
    // d again: every file, no markers against HEAD.
    key('d');
    expect(explorer.showingChanges).toBe(false);
    expect(any.changes).toBeNull();
  });

  it('the arrows under File Diff step through the changes, the current one highlighted', async () => {
    const edited = committed.replace('one', 'one, edited').replace('three', 'three, edited');
    writeFileSync(join(root, 'docs', 'guide.md'), edited);
    const { v, any, key, explorer } = viewerOn(join(root, 'docs', 'guide.md'), edited);
    key('d');
    await vi.waitFor(() => expect(any.changes).toHaveLength(2));
    const banner = () => stripAnsi(explorer.render(20, 6, false, null, (v as unknown as { changeCount(): ChangeCount | null }).changeCount())[1]!).trimEnd();
    expect(banner()).toBe(' File Diff (2)');
    expect(stripAnsi(explorer.render(20, 6, false, null)[2]!).trimEnd()).toBe(' ↑ prev  ↓ next');
    expect(stripAnsi(explorer.render(12, 6, false, null)[2]!).trimEnd()).toBe(' ↑  ↓'); // too narrow for the words
    const lines = (any as unknown as { lines: { text: string }[] }).lines;
    const rowOf = (text: string) => lines.findIndex(l => stripAnsi(l.text).includes(text));
    const row = (i: number) => (v as unknown as { row(l: object, i: number): string }).row(lines[i]!, i);
    const current = sgr(theme.changeCurrent);
    expect(row(rowOf('one, edited'))).not.toContain(current);
    // A click on "↓ next" (explorer columns 9 to 14, screen row 3) goes to the first change.
    const mods = { shift: false, alt: false, ctrl: false };
    const click = (x: number) => any.handle({ kind: 'mouse', action: 'press', button: 0, x, y: 3, ...mods });
    click(11);
    expect(row(rowOf('one, edited'))).toContain(current);
    expect(row(rowOf('three, edited'))).not.toContain(current);
    expect(banner()).toBe(' File Diff (1/2)');
    click(11);
    expect(row(rowOf('three, edited'))).toContain(current);
    expect(row(rowOf('one, edited'))).not.toContain(current);
    // "↑ prev" goes back; the gap between them does nothing.
    click(3);
    expect(row(rowOf('one, edited'))).toContain(current);
    click(9);
    expect(row(rowOf('one, edited'))).toContain(current);
  });

  it('shows the lines a code file lost in red above their replacement, until d is left', async () => {
    const file = join(root, 'app.ts');
    writeFileSync(file, 'const a = 1;\nconst b = 2;\n');
    git('add', '.');
    git('commit', '-qm', 'code');
    const edited = 'const a = 1;\nconst b = 3;\n';
    writeFileSync(file, edited);
    const { v, any, key } = viewerOn(file, edited);
    v.open(file, parseCode(edited, 'ts'), edited);
    const shown = () => (any as unknown as { lines: { text: string }[] }).lines.map(l => stripAnsi(l.text).trim()).filter(Boolean);
    key('d');
    await vi.waitFor(() => expect(shown()).toEqual(['const a = 1;', 'const b = 2;', 'const b = 3;']));
    // A click on the removed `const b = 2;` (row 2), then e: the editor opens at line 2, where it was.
    const pane = any as unknown as { top: number; paneLeft: number; editLine(): number };
    const mods = { shift: false, alt: false, ctrl: false };
    any.handle({ kind: 'mouse', action: 'press', button: 0, x: pane.paneLeft + 5, y: 2 - pane.top + 1, ...mods });
    any.handle({ kind: 'mouse', action: 'release', button: 0, x: pane.paneLeft + 5, y: 2 - pane.top + 1, ...mods });
    expect(pane.editLine()).toBe(2);
    // A save is diffed against HEAD again: both old lines are back.
    const again = 'const a = 0;\nconst b = 3;\n';
    v.update(parseCode(again, 'ts'), again);
    expect(shown()).toEqual(['const a = 1;', 'const b = 2;', 'const a = 0;', 'const b = 3;']);
    key('d');
    expect(shown()).toEqual(['const a = 0;', 'const b = 3;']);
  });

  it('shows markdown as its source in d, the lost lines back in red; rendered again once d is left', async () => {
    const edited = committed.replace('one', 'one, edited');
    writeFileSync(join(root, 'docs', 'guide.md'), edited);
    const languages = vi.fn();
    const explorer = new Explorer(root);
    const v = new Viewer(join(root, 'docs', 'guide.md'), parseMarkdown(edited), { mouse: false, explorer, select: vi.fn(), source: edited, languages });
    v.relayout();
    const any = v as unknown as Internals & { lines: { text: string }[] };
    const shown = () => any.lines.map(l => stripAnsi(l.text).trim()).filter(Boolean);
    any.handle({ kind: 'key', name: 'd' });
    expect(languages).toHaveBeenCalledWith(['markdown']);
    await vi.waitFor(() => expect(shown()).toEqual(['# Guide', 'one', 'one, edited', 'two', 'three']));
    any.handle({ kind: 'key', name: 'd' });
    // Rendered again: the heading gets its rule, the old line is gone.
    expect(shown()[1]).toMatch(/^━+$/);
    expect(shown()).not.toContain('one');
  });

  it('--diff starts in d: the changed files listed, the file shown marked against HEAD', async () => {
    const edited = committed.replace('one', 'one, edited');
    writeFileSync(join(root, 'docs', 'guide.md'), edited);
    const { v, any, explorer } = viewerOn(join(root, 'docs', 'guide.md'), edited);
    await v.startInDiff();
    expect(explorer.showingChanges).toBe(true);
    await vi.waitFor(() => expect(any.changes).toEqual([{ oldStart: 3, oldCount: 1, newStart: 3, newCount: 1 }]));
  });

  it('marks a file HEAD does not have as all new; D keeps the list but drops the markers', async () => {
    writeFileSync(join(root, 'new.md'), '# New\n\nbody\n');
    const { any, key, explorer } = viewerOn(join(root, 'new.md'), '# New\n\nbody\n');
    key('d');
    await vi.waitFor(() => expect(any.changes).toEqual([{ oldStart: 1, oldCount: 0, newStart: 1, newCount: 3 }]));
    key('D');
    expect(any.changes).toBeNull();
    expect(explorer.showingChanges).toBe(true);
    expect(stripAnsi(explorer.render(40, 5, false, null)[1]!)).toContain('Changed, whole file (D)');
  });

  it('Esc leaves d and D for every file, d with its markers', async () => {
    const edited = committed.replace('one', 'one, edited');
    writeFileSync(join(root, 'docs', 'guide.md'), edited);
    const { any, key, explorer } = viewerOn(join(root, 'docs', 'guide.md'), edited);
    key('d');
    await vi.waitFor(() => expect(any.changes).not.toBeNull());
    key('escape');
    expect(explorer.showingChanges).toBe(false);
    expect(any.changes).toBeNull();
    key('D');
    await vi.waitFor(() => expect(stripAnsi(explorer.render(40, 5, false, null)[1]!)).toContain('Changed, whole file (D)'));
    key('escape');
    expect(explorer.showingChanges).toBe(false);
  });

  it('drops the markers once everything is committed and the list is read again', async () => {
    const edited = committed.replace('one', 'one, edited');
    writeFileSync(join(root, 'docs', 'guide.md'), edited);
    const { v, any, key } = viewerOn(join(root, 'docs', 'guide.md'), edited);
    key('d');
    await vi.waitFor(() => expect(any.changes).not.toBeNull());
    git('commit', '-qam', 'y');
    (v as unknown as { refreshExplorer(): void }).refreshExplorer();
    await vi.waitFor(() => expect(any.changes).toBeNull());
    expect(any.noMarks).toBe('same-as-head');
  });

  it('marks nothing on a notice (a binary or large file) shown for a changed file', async () => {
    const edited = committed.replace('one', 'one, edited');
    writeFileSync(join(root, 'docs', 'guide.md'), edited);
    const { v, any, key } = viewerOn(join(root, 'docs', 'guide.md'), edited);
    key('d');
    await vi.waitFor(() => expect(any.changes).not.toBeNull());
    v.open(join(root, 'docs', 'guide.md'), parseMarkdown('too large to show'), '', null, false);
    await vi.waitFor(() => expect(any.noMarks).toBe('same-as-head'));
    expect(any.changes).toBeNull();
  });

  it('picking an unchanged file with p leaves d wholly: every file listed, no markers against HEAD', async () => {
    const edited = committed.replace('one', 'one, edited');
    writeFileSync(join(root, 'docs', 'guide.md'), edited);
    const { v, any, key, explorer } = viewerOn(join(root, 'docs', 'guide.md'), edited);
    key('d');
    await vi.waitFor(() => expect(any.changes).not.toBeNull());
    (v as unknown as { pickFound(f: object): void }).pickFound({ kind: 'file', selected: () => 'README.md' });
    expect(explorer.showingChanges).toBe(false);
    expect(explorer.marked).toBe(false);
    expect((v as unknown as { headMarks: boolean }).headMarks).toBe(false);
  });

  it('in jump mode, a save scrolls to what it changed, not to the first difference from HEAD', async () => {
    const long = [committed, ...Array.from({ length: 120 }, (_, i) => `Paragraph ${i}.\n`)].join('\n');
    const edited = long.replace('one', 'one, edited');
    const { v, any, key } = viewerOn(join(root, 'docs', 'guide.md'), edited);
    writeFileSync(join(root, 'docs', 'guide.md'), edited);
    key('tab');
    key('z');
    key('d');
    await vi.waitFor(() => expect(any.changes).not.toBeNull());
    const saved = edited.replace('Paragraph 110.', 'Paragraph 110, edited.');
    v.update(parseMarkdown(saved), saved);
    expect((any as unknown as { top: number }).top).toBeGreaterThan(50);
  });
});

describe('content search (/ in the explorer, s)', () => {
  const git = (...a: string[]) => execFileSync('git', ['-c', 'user.name=t', '-c', 'user.email=t@t', ...a], { cwd: root, stdio: 'ignore' });
  /** A repo: guide.md and README.md hold "needle" (README twice), and an ignored file does too. */
  function repo() {
    writeFileSync(join(root, 'docs', 'guide.md'), '# Guide\n\nA Needle here.\n');
    writeFileSync(join(root, 'README.md'), '# Read me\n\nneedle one\n\nneedle two\n');
    writeFileSync(join(root, '.gitignore'), 'skip.log\n');
    writeFileSync(join(root, 'skip.log'), 'needle\n');
    rmSync(join(root, '.git'), { recursive: true });
    git('init', '-q');
    git('add', '.');
    git('commit', '-qm', 'x');
  }

  it('reads git grep counts, a path holding a newline included', () => {
    expect(parseGrepCounts(['a.md', '2\nsub/b\nc.ts', '13\n'])).toEqual([{ path: 'a.md', count: 2 }, { path: 'sub/b\nc.ts', count: 13 }]);
    expect(parseGrepCounts([])).toEqual([]);
  });

  it('lists only the files containing the text, ignoring case and ignored files, each with its count', async () => {
    repo();
    const e = new Explorer(root);
    expect(await e.grep('NEEDLE')).toBe('shown');
    expect(e.rows.map(r => r.name)).toEqual(['docs', 'guide.md', 'README.md']);
    const frame = e.render(30, 10, false, null).map(stripAnsi);
    expect(frame[1]!.trimEnd()).toBe(' "NEEDLE" in 2 files');
    expect(frame.find(r => r.includes('README.md'))!.trimEnd().endsWith(' 2')).toBe(true);
    expect(frame.find(r => r.includes('guide.md'))!.trimEnd().endsWith(' 1')).toBe(true);
    e.clearGrep();
    expect(e.grepQuery).toBeNull();
    expect(e.rows.map(r => r.name)).toContain('file10.md');
  });

  it('within d / D searches only the changed files, and leaving D keeps the search', async () => {
    repo();
    writeFileSync(join(root, 'docs', 'guide.md'), '# Guide\n\nA needle, edited.\n');
    const e = new Explorer(root);
    await e.grep('needle');
    await e.showChanges();
    expect(e.rows.map(r => r.name)).toEqual(['docs', 'guide.md']);
    expect(stripAnsi(e.render(40, 10, false, null)[1]!)).toContain('"needle" in 1 changed file');
    e.hideChanges();
    expect(e.rows.map(r => r.name)).toEqual(['docs', 'guide.md', 'README.md']);
  });

  it('says so outside a git work tree', async () => {
    rmSync(join(root, '.git'), { recursive: true });
    const e = new Explorer(root);
    expect(await e.grep('needle')).toBe('not-git');
    expect(e.grepQuery).toBeNull();
  });

  it('/ in the explorer searches as you type: the file shown opens at its first match, n steps it, Esc ends the search first', async () => {
    repo();
    const explorer = new Explorer(root);
    const select = vi.fn();
    const source = '# A\n\nnothing\n';
    const v = new Viewer(join(root, 'file2.md'), parseMarkdown(source), { mouse: false, explorer, select, source });
    v.relayout();
    const any = v as unknown as { handle(k: object): void; search: { query: string } | null; mode: string };
    const key = (name: string) => any.handle({ kind: 'key', name });
    key('/');
    for (const c of 'needle') key(c);
    // The file shown has no match: the first file that has one is shown.
    await vi.waitFor(() => expect(select).toHaveBeenCalledWith(join(root, 'docs', 'guide.md')));
    expect(any.mode).toBe('search'); // still typing
    expect(any.search?.query).toBe('needle');
    // The file opens at its first match, wherever it was left.
    const guide = '# Guide\n\n' + Array.from({ length: 60 }, (_, i) => `Line ${i}.`).join('\n\n') + '\n\nA needle here.\n';
    v.open(join(root, 'docs', 'guide.md'), parseMarkdown(guide), guide, { line: 0, row: 0, rows: 1 });
    const found = any.search as unknown as { matches: { line: number }[]; current: number };
    expect(found.current).toBe(0);
    expect((any as unknown as { top: number }).top).toBeGreaterThan(0);
    // Backspaced below two characters, every file is listed again.
    for (let i = 0; i < 5; i++) key('backspace');
    expect(explorer.grepQuery).toBeNull();
    for (const c of 'eedle') key(c);
    await vi.waitFor(() => expect(explorer.grepQuery).toBe('needle'));
    key('enter');
    key('escape'); // ends the content search
    expect(explorer.grepQuery).toBeNull();
    expect(any.search?.query).toBe('needle'); // the document's search stays
    key('escape');
    expect(any.search).toBeNull();
  });
});
