// Files other than markdown: shell scripts are shown whole as one highlighted code block.
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { codeLanguage, fenceLanguages, parseFile, PLAIN_TEXT } from '../src/document.js';
import { Highlighter, MAX_HIGHLIGHT_CHARS } from '../src/highlight.js';
import { layout, type Line } from '../src/layout/index.js';
import { exactLines } from '../src/nav/anchor.js';
import { changeMarks } from '../src/nav/changes.js';
import { diffLines } from '../src/nav/diff.js';
import { findMatches } from '../src/nav/search.js';

const SCRIPT = readFileSync(join(import.meta.dirname, 'fixtures', 'code', 'script.sh'), 'utf8');
const lay = (path: string, source: string, width = 80, wrap = true): Line[] =>
  layout(parseFile(path, source), { width, color: false, wrap });

describe('file kind', () => {
  it('reads markdown extensions as markdown, whatever the first line says', () => {
    for (const f of ['README.md', 'a.MD', 'b.markdown', 'c.mdown', 'd.mkd', 'e.mkdn']) expect(codeLanguage(f, '#!/bin/sh\n'), f).toBeNull();
  });
  it('shows .sh, .bash and .zsh as shell', () => {
    expect(codeLanguage('/d/install.sh', '')).toBe('sh');
    expect(codeLanguage('x.BASH', '')).toBe('bash');
    expect(codeLanguage('rc.zsh', '')).toBe('zsh');
  });
  it('shows .yaml and .yml as YAML', () => {
    expect(codeLanguage('config.yaml', '')).toBe('yaml');
    expect(codeLanguage('.github/workflows/ci.YML', '#!/bin/sh\n')).toBe('yml');
  });
  it('shows any extension shiki knows as code in that language, the #! line aside', () => {
    expect(codeLanguage('main.py', '')).toBe('py');
    expect(codeLanguage('lib.RS', '#!/bin/sh\n')).toBe('rs');
    expect(codeLanguage('app.tsx', '')).toBe('tsx');
    expect(codeLanguage('notes.txt', '#!/bin/sh\n')).toBe('sh'); // not a shiki language: the #! line decides
  });
  it('shows build files by their whole name', () => {
    expect(codeLanguage('/repo/Dockerfile', '')).toBe('docker');
    expect(codeLanguage('Makefile', '')).toBe('make');
    expect(codeLanguage('GNUmakefile', '')).toBe('make');
    expect(codeLanguage('CMakeLists.txt', '')).toBe('cmake');
  });
  it('shows .json and .jsonc as JSON', () => {
    expect(codeLanguage('package.json', '')).toBe('json');
    expect(codeLanguage('data.JSON', '#!/bin/sh\n')).toBe('json');
    expect(codeLanguage('settings.jsonc', '')).toBe('jsonc');
  });
  it('shows shell startup files as shell, with or without a #! line', () => {
    expect(codeLanguage('/home/me/.bashrc', 'alias ll="ls -l"\n')).toBe('bash');
    expect(codeLanguage('.bash_profile', '')).toBe('bash');
    expect(codeLanguage('.zshrc', '# zsh config\n')).toBe('zsh');
    expect(codeLanguage('.profile', '')).toBe('sh');
    expect(codeLanguage('.envrc', '#!/bin/dash\n')).toBe('bash');
    expect(codeLanguage('.bashrc.md', '')).toBeNull(); // the extension still wins over a look-alike name
  });
  it('shows any other file as shell when it starts with a shell #! line, else as plain text', () => {
    expect(codeLanguage('deploy', '#!/bin/bash\necho hi\n')).toBe('bash');
    expect(codeLanguage('run.command', '#!/usr/bin/env zsh\n')).toBe('zsh');
    expect(codeLanguage('deploy', '#! /usr/bin/env -S bash -e\n')).toBe('bash');
    expect(codeLanguage('deploy', '#!/bin/dash\n')).toBe('sh');
    expect(codeLanguage('deploy', '\uFEFF#!/bin/sh\n')).toBe('sh');
    expect(codeLanguage('deploy', '#!/usr/bin/env python3\n')).toBe(PLAIN_TEXT);
    expect(codeLanguage('deploy', '#!/bin/bash-like\n')).toBe(PLAIN_TEXT);
    expect(codeLanguage('deploy', '#!/opt/sh/python\n')).toBe(PLAIN_TEXT); // a directory named like a shell
    expect(codeLanguage('deploy', 'echo hi\n#!/bin/sh\n')).toBe(PLAIN_TEXT);
    expect(codeLanguage('NOTES', '# Notes\n')).toBe(PLAIN_TEXT);
    expect(codeLanguage('notes.txt', '# Notes\n')).toBe(PLAIN_TEXT);
  });
  it('shows plain text as it is, unhighlighted, with no frame', () => {
    const text = lay('NOTES', '# Notes\n\n* not a list\n').map(l => l.text);
    expect(text.slice(1)).toEqual(['  # Notes', '', '  * not a list']);
    expect(fenceLanguages(parseFile('NOTES', 'x'))).toEqual([PLAIN_TEXT]);
  });
});

describe('YAML file', () => {
  const YAML = '# settings\nname: CI\njobs:\n  - build # first\n  - test\n';
  it('keeps comments and list items as they are', () => {
    const rows = lay('ci.yml', YAML).filter(l => l.code).map(l => l.text);
    expect(rows).toHaveLength(5);
    expect(rows[0]).toBe('  # settings');
    expect(rows[3]).toBe('    - build # first');
  });
  it('is highlighted: keys, values and comments', async () => {
    const hl = new Highlighter();
    const tree = parseFile('ci.yml', YAML);
    await hl.ensure(fenceLanguages(tree).map(l => hl.resolve(l)!));
    const text = layout(tree, { width: 80, color: true, highlight: hl.highlight }).map(l => l.text).join('\n');
    expect(text).toMatch(/\x1b\[2m# settings/);
    expect(text).toMatch(/\x1b\[\d+mname\x1b\[0m: \x1b\[\d+mCI/);
  });
});

describe('highlight size cap', () => {
  it('highlights a file up to 128 KB and shows a larger one plain', async () => {
    const hl = new Highlighter();
    await hl.ensure(['typescript']);
    const line = 'const answer: number = 42;\n';
    const fits = line.repeat(Math.floor(MAX_HIGHLIGHT_CHARS / line.length));
    expect(fits.length).toBeGreaterThan(64 * 1024);
    expect(hl.highlight(fits, 'ts')).not.toBeNull();
    expect(hl.highlight(fits + line, 'ts')).toBeNull();
  });
});

describe('JSON file', () => {
  const JSON_SOURCE = '{\n  "name": "scribe",\n  "count": 3,\n  "ok": true\n}\n';
  it('is highlighted: keys, strings, numbers and literals, one row per line', async () => {
    const hl = new Highlighter();
    const tree = parseFile('package.json', JSON_SOURCE);
    await hl.ensure(fenceLanguages(tree).map(l => hl.resolve(l)!));
    const lines = layout(tree, { width: 80, color: true, highlight: hl.highlight }).filter(l => l.code);
    expect(lines).toHaveLength(5);
    const text = lines.map(l => l.text).join('\n');
    expect(text).toMatch(/\x1b\[\d+m"?name/);
    expect(text).toMatch(/\x1b\[\d+m3/);
    expect(text).toMatch(/\x1b\[\d+mtrue/);
  });
});

describe('shell script', () => {
  it('is one code block in the file\'s language, not markdown', () => {
    const tree = parseFile('script.sh', SCRIPT);
    expect(tree.children).toHaveLength(1);
    expect(tree.children[0]!.type).toBe('code');
    expect(fenceLanguages(tree)).toEqual(['sh']);
  });
  it('keeps comments as comments and lines as they are', () => {
    const text = lay('script.sh', SCRIPT).map(l => l.text);
    expect(text.join('\n')).toMatchSnapshot();
    expect(text.some(l => l.includes('━'))).toBe(false); // no heading rules
    expect(text.some(l => /[╭╰│]/.test(l))).toBe(false); // no frame
    expect(text.filter(l => l.includes('    git'))).toHaveLength(1);
  });
  it('is highlighted', async () => {
    const hl = new Highlighter();
    const tree = parseFile('script.sh', SCRIPT);
    await hl.ensure(fenceLanguages(tree).map(l => hl.resolve(l)!));
    const lines = layout(tree, { width: 80, color: true, highlight: hl.highlight });
    expect(lines.find(l => l.text.includes('# CONFIGURATION'))!.text).toMatch(/\x1b\[2m# CONFIGURATION/);
  });
  it('maps row k to source line k, for e and the reading position', () => {
    const lines = lay('script.sh', SCRIPT);
    const exact = exactLines(lines);
    const rows = lines.flatMap((l, i) => (l.code && !l.code.cont ? [i] : []));
    const count = SCRIPT.split('\n').length - 1;
    expect(rows).toHaveLength(count);
    expect(rows.map(i => exact[i])).toEqual(Array.from({ length: count }, (_, k) => k + 1));
    expect(lines[rows[13]!]!.text).toContain('local name="$1"'); // line 14
  });
  it('keeps the frame on fences inside markdown', () => {
    expect(lay('a.md', '```sh\necho a\n```\n').map(l => l.text).join('\n')).toContain('╭─ sh');
  });
  it('maps soft-wrapped continuations to their line', () => {
    const lines = lay('script.sh', SCRIPT, 40);
    const exact = exactLines(lines);
    const first = lines.findIndex(l => l.text.includes('echo "installing'));
    expect(lines[first + 1]!.code?.cont).toBe(true);
    expect(exact[first]).toBe(15);
    expect(exact[first + 1]).toBe(15);
  });
  it('marks exactly the changed line', () => {
    const next = SCRIPT.replace('    curl', '    wget');
    const lines = lay('script.sh', next);
    const marks = changeMarks(lines, diffLines(SCRIPT, next).hunks);
    expect([...marks.rows.entries()]).toEqual([[lines.findIndex(l => l.text.includes('wget')), 'change']]);
  });
  it('handles CR LF, no final newline, and an empty file', () => {
    expect(lay('a.sh', 'echo a\r\necho b').filter(l => l.kind === 'code' && l.code).map(l => l.text.trim()))
      .toEqual(['echo a', 'echo b']);
    const exact = exactLines(lay('a.sh', 'echo a\r\necho b'));
    expect(exact.filter(x => x !== null)).toEqual([1, 2]);
    expect(lay('empty.sh', '').filter(l => l.code)).toEqual([]);
  });
  it('is searchable', () => {
    expect(findMatches(lay('script.sh', SCRIPT), 'PACKAGES')).toHaveLength(2);
  });
});
