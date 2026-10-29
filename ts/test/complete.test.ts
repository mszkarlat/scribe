import { mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterAll, describe, expect, it } from 'vitest';
import { commandCandidates, completeLine, escapeWord, fileCandidates, lastWord, type Candidate } from '../src/nav/complete.js';

const dir = mkdtempSync(join(tmpdir(), 'scribe-complete-'));
afterAll(() => rmSync(dir, { recursive: true, force: true }));

/** Complete `line` against `candidates`, as Tab does. */
function tab(line: string, candidates: Candidate[]): { line: string; matches: string[] } {
  const word = lastWord(line);
  if (!word) throw new Error(`no word in ${line}`);
  return completeLine(line, word, candidates);
}

const file = (name: string): Candidate => ({ name, dir: false });
const folder = (name: string): Candidate => ({ name, dir: true });

describe('the word Tab completes', () => {
  it('is a command at the start and after an operator, else a file', () => {
    expect(lastWord('gi')).toMatchObject({ start: 0, value: 'gi', command: true });
    expect(lastWord('git ad')).toMatchObject({ start: 4, value: 'ad', command: false });
    expect(lastWord('ls | gr')).toMatchObject({ value: 'gr', command: true });
    expect(lastWord('make && ec')).toMatchObject({ value: 'ec', command: true });
    expect(lastWord('ls ')).toMatchObject({ start: 3, value: '', command: false });
    expect(lastWord('echo x >ou')).toMatchObject({ value: 'ou', command: false });
    expect(lastWord('make &>ou')).toMatchObject({ value: 'ou', command: false });
    expect(lastWord('echo x >|ou')).toMatchObject({ value: 'ou', command: false });
  });

  it('keeps escaped spaces in the word and leaves quoted words alone', () => {
    expect(lastWord('cat my\\ fi')).toMatchObject({ start: 4, raw: 'my\\ fi', value: 'my fi' });
    expect(lastWord('cat "my fi')).toBeNull();
    expect(lastWord('rm "$f" && ca')).toMatchObject({ value: 'ca', command: true });
  });
});

describe('completing it', () => {
  it('fills in one match whole: a folder with a slash, a file with a space', () => {
    expect(tab('cd sr', [folder('src'), file('README.md')]).line).toBe('cd src/');
    expect(tab('cat REA', [folder('src'), file('README.md')]).line).toBe('cat README.md ');
  });

  it('fills in several matches as far as they agree, and lists them', () => {
    expect(tab('cat fi', [file('file10.md'), file('file2.md'), folder('fixtures')])).toEqual({ line: 'cat fi', matches: ['file10.md', 'file2.md', 'fixtures/'] });
    expect(tab('cat f', [file('file10.md'), file('file2.md')])).toEqual({ line: 'cat file', matches: ['file10.md', 'file2.md'] });
  });

  it('completes inside the folder typed, and escapes what the shell would split', () => {
    expect(tab('cat docs/gu', [file('guide.md')]).line).toBe('cat docs/guide.md ');
    expect(tab('rm my\\ fi', [file('my file.md')]).line).toBe('rm my\\ file.md ');
    expect(escapeWord("it's $HOME & (x)")).toBe("it\\'s\\ \\$HOME\\ \\&\\ \\(x\\)");
  });

  it('keeps characters outside the basic plane whole, and escapes only what the shell would read', () => {
    expect(escapeWord('a😀1 é.md')).toBe('a😀1\\ é.md');
    expect(tab('cat a', [file('a😀1'), file('a😁2')])).toEqual({ line: 'cat a', matches: ['a😀1', 'a😁2'] });
    expect(tab('cat a😀', [file('a😀1'), file('a😀2')]).line).toBe('cat a😀');
  });

  it('keeps the escapes typed when several match, and never offers a name with a newline', () => {
    expect(tab('cat my\\ f', [file('my file1'), file('my file2')]).line).toBe('cat my\\ file');
    expect(tab('cat a', [file('a\nb'), file('ab')]).line).toBe('cat ab ');
  });

  it('offers hidden names only after a dot', () => {
    expect(tab('cat ', [file('.env'), file('a.md')]).line).toBe('cat a.md ');
    expect(tab('cat .e', [file('.env'), file('a.md')]).line).toBe('cat .env ');
  });

  it('leaves the line alone when nothing matches', () => {
    expect(tab('cat zz', [file('a.md')])).toEqual({ line: 'cat zz', matches: [] });
  });
});

describe('reading the candidates', () => {
  it('lists the folder the word points into, a symlinked folder as a folder', async () => {
    mkdirSync(join(dir, 'docs'));
    writeFileSync(join(dir, 'docs', 'guide.md'), '');
    symlinkSync(join(dir, 'docs'), join(dir, 'link'));
    expect((await fileCandidates(lastWord('ls ')!, dir, undefined)).sort((a, b) => a.name.localeCompare(b.name)))
      .toEqual([folder('docs'), folder('link')]);
    expect(await fileCandidates(lastWord('ls docs/g')!, dir, undefined)).toEqual([file('guide.md')]);
    expect(await fileCandidates(lastWord('ls ~/g')!, dir, join(dir, 'docs'))).toEqual([file('guide.md')]);
    expect(await fileCandidates(lastWord('ls nope/')!, dir, undefined)).toEqual([]);
  });

  it('lists each program on $PATH once', async () => {
    const a = join(dir, 'bin-a');
    const b = join(dir, 'bin-b');
    mkdirSync(a);
    mkdirSync(b);
    writeFileSync(join(a, 'tool'), '');
    writeFileSync(join(b, 'tool'), '');
    writeFileSync(join(b, 'other'), '');
    const names = (await commandCandidates(`${a}:${b}:${join(dir, 'missing')}`)).map(c => c.name).sort();
    expect(names).toEqual(['other', 'tool']);
  });
});
