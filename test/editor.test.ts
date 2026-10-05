import { execFileSync } from 'node:child_process';
import { chmodSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterAll, describe, expect, it } from 'vitest';
import { parseMarkdown } from '../src/document.js';
import { layout, type Line } from '../src/layout/index.js';
import { editorCommand, editOutcome, indexForLine, shellWords, sourceLineAt, sourceLineFrom } from '../src/nav/editor.js';

const lay = (md: string, width = 40, wrap = true): Line[] => layout(parseMarkdown(md), { width, color: false, wrap });

describe('editor command', () => {
  it('prefers $VISUAL over $EDITOR over vi, and treats blank variables as unset', () => {
    expect(editorCommand({ VISUAL: 'nvim', EDITOR: 'nano' }, '/d/a.md', 3).editor).toBe('nvim');
    expect(editorCommand({ EDITOR: 'nano' }, '/d/a.md', 3).editor).toBe('nano');
    expect(editorCommand({}, '/d/a.md', 3).editor).toBe('vi');
    expect(editorCommand({ VISUAL: '  ', EDITOR: '' }, '/d/a.md', 3).editor).toBe('vi');
    expect(editorCommand({ VISUAL: '', EDITOR: 'micro' }, '/d/a.md', 3).editor).toBe('micro');
  });
  it('runs the editor string through sh -c with the line and file as positional parameters', () => {
    const c = editorCommand({ EDITOR: 'nvim -u NONE' }, '/d/a.md', 12);
    expect(c.file).toBe('sh');
    expect(c.argv).toEqual(['-c', 'nvim -u NONE "$@"', 'sh', '+12', '/d/a.md']);
    expect(c.name).toBe('nvim');
  });
  it('uses +LINE FILE for vi-style editors and full paths', () => {
    for (const e of ['vi', 'vim', 'nvim', 'nano', 'emacs', 'emacsclient -t', 'micro', 'kak', '/usr/local/bin/vim']) {
      expect(editorCommand({ EDITOR: e }, '/d/a.md', 7).args, e).toEqual(['+7', '/d/a.md']);
    }
  });
  it('uses the table for VS Code, Sublime, Zed and helix', () => {
    for (const e of ['code', 'code-insiders', 'codium', 'cursor']) {
      expect(editorCommand({ EDITOR: e }, '/d/a.md', 9).args, e).toEqual(['--wait', '--goto', '/d/a.md:9']);
    }
    expect(editorCommand({ EDITOR: 'subl' }, '/d/a.md', 9).args).toEqual(['--wait', '/d/a.md:9']);
    expect(editorCommand({ EDITOR: 'zed' }, '/d/a.md', 9).args).toEqual(['--wait', '/d/a.md:9']);
    expect(editorCommand({ EDITOR: 'hx' }, '/d/a.md', 9).args).toEqual(['/d/a.md:9']);
    expect(editorCommand({ EDITOR: 'helix' }, '/d/a.md', 9).args).toEqual(['/d/a.md:9']);
    // Quoted paths with spaces, and NAME=value prefixes, still find the command word.
    expect(editorCommand({ EDITOR: '"/Applications/Visual Studio Code.app/bin/code" -n' }, '/d/a.md', 2).name).toBe('code');
    expect(editorCommand({ EDITOR: 'TERM=xterm vim' }, '/d/a.md', 2).name).toBe('vim');
  });
  it('does not add --wait twice when the user passed -w or --wait', () => {
    expect(editorCommand({ VISUAL: 'code -w' }, '/d/a.md', 4).args).toEqual(['--goto', '/d/a.md:4']);
    expect(editorCommand({ VISUAL: 'code --wait' }, '/d/a.md', 4).argv).toEqual(['-c', 'code --wait "$@"', 'sh', '--goto', '/d/a.md:4']);
    expect(editorCommand({ VISUAL: 'subl -w' }, '/d/a.md', 4).args).toEqual(['/d/a.md:4']);
    expect(editorCommand({ VISUAL: 'zed --wait' }, '/d/a.md', 4).args).toEqual(['/d/a.md:4']);
  });
  it('clamps the line to 1 or more', () => {
    expect(editorCommand({ EDITOR: 'vi' }, '/d/a.md', 0).args[0]).toBe('+1');
  });
  it('splits shell words like sh for quotes and backslashes', () => {
    expect(shellWords(`a 'b c' "d \\"e\\"" f\\ g  `)).toEqual(['a', 'b c', 'd "e"', 'f g']);
    expect(shellWords('')).toEqual([]);
    expect(shellWords(`''`)).toEqual(['']);
  });

  describe('paths with spaces and quotes reach the editor as separate arguments', () => {
    const dir = mkdtempSync(join(tmpdir(), 'scribe-editor-'));
    afterAll(() => rmSync(dir, { recursive: true, force: true }));
    const fake = join(dir, 'fake editor');
    writeFileSync(fake, '#!/bin/sh\nfor a in "$@"; do printf "%s\\n" "$a"; done\n');
    chmodSync(fake, 0o755);
    it('never interpolates the file into the shell string', () => {
      const file = join(dir, `my "odd" file's $HOME; rm -rf x.md`);
      const c = editorCommand({ EDITOR: `'${fake}' --flag` }, file, 5);
      expect(c.argv[1]).not.toContain(file);
      const out = execFileSync(c.file, c.argv, { encoding: 'utf8' });
      expect(out.split('\n').slice(0, -1)).toEqual(['--flag', '+5', file]);
    });
    it('passes VS Code-style FILE:LINE as one argument', () => {
      const c = editorCommand({ EDITOR: `'${fake}'` }, join(dir, 'a b.md'), 3);
      expect(execFileSync(c.file, c.argv, { encoding: 'utf8' })).toBe(`+3\n${join(dir, 'a b.md')}\n`);
    });
  });
});

describe('source line of a screen row', () => {
  const md = '# Title\n\nPara one\nsecond line.\n\n```js\nconst a = 1;\nconst b = 2;\nconst c = 3;\n```\n\n    indented 1\n    indented 2\n\nEnd.\n';
  //          1        3        4            6     7            8            9            10       12            13             15
  const lines = lay(md);
  const at = (text: string) => lines.findIndex(l => l.text.includes(text));
  it('gives the code line itself inside a fenced block, and the fences for the borders', () => {
    expect(sourceLineAt(lines, at('const a'))).toBe(7);
    expect(sourceLineAt(lines, at('const b'))).toBe(8);
    expect(sourceLineAt(lines, at('const c'))).toBe(9);
    expect(sourceLineAt(lines, at('╭─ js'))).toBe(6);
    expect(sourceLineAt(lines, at('const c') + 1)).toBe(10);
  });
  it('gives the code line inside an indented block (no fence lines)', () => {
    expect(sourceLineAt(lines, at('indented 1'))).toBe(12);
    expect(sourceLineAt(lines, at('indented 2'))).toBe(13);
  });
  it('gives the block start for a paragraph, and null for blank rows', () => {
    expect(sourceLineAt(lines, at('Para one'))).toBe(3);
    expect(sourceLineAt(lines, at('End.'))).toBe(15);
    expect(sourceLineAt(lines, 0)).toBeNull();
    expect(sourceLineFrom(lines, 0)).toBe(1);
  });
  it('maps a soft-wrapped code continuation to its own source line', () => {
    const w = lay('```\nshort\n' + 'x'.repeat(80) + '\nafter\n```\n', 40);
    const conts = w.map((l, i) => [l, i] as const).filter(([l]) => l.code?.cont);
    expect(conts.length).toBeGreaterThan(0);
    for (const [, i] of conts) expect(sourceLineAt(w, i)).toBe(3);
    expect(sourceLineAt(w, w.findIndex(l => l.text.includes('after')))).toBe(4);
  });
  it('finds the row for a source line: inside code exactly, inside a paragraph at its start', () => {
    expect(indexForLine(lines, 8)).toBe(at('const b'));
    expect(indexForLine(lines, 4)).toBe(at('Para one'));
    expect(indexForLine(lines, 13)).toBe(at('indented 2'));
    expect(indexForLine(lines, 99)).toBeNull();
  });
});

describe('edit outcome message', () => {
  const ok = { code: 0, signal: null, error: null };
  it('says edited or no changes after a clean exit', () => {
    expect(editOutcome({ editor: 'vim', name: 'vim' }, ok, true)).toBe('edited');
    expect(editOutcome({ editor: 'vim', name: 'vim' }, ok, false)).toBe('no changes');
    expect(editOutcome({ editor: 'vim', name: 'vim' }, ok, false, true)).toBe('file missing, keeping last render');
  });
  it('names the command when it is missing, fails or cannot start', () => {
    expect(editOutcome({ editor: '/opt/very/long/path/nvim -u NONE', name: 'nvim' }, { code: 2, signal: null, error: null }, false)).toBe('editor "nvim" exited with status 2; no changes');
    expect(editOutcome({ editor: 'nosuch -x', name: 'nosuch' }, { code: 127, signal: null, error: null }, false)).toBe('editor not found: "nosuch -x" (set $VISUAL or $EDITOR)');
    expect(editOutcome({ editor: 'vim', name: 'vim' }, { code: 1, signal: null, error: null }, false)).toBe('editor "vim" exited with status 1; no changes');
    expect(editOutcome({ editor: 'vim', name: 'vim' }, { code: 1, signal: null, error: null }, true)).toBe('editor "vim" exited with status 1; edited');
    expect(editOutcome({ editor: 'vim', name: 'vim' }, { code: null, signal: 'SIGKILL', error: null }, false)).toBe('editor "vim" was killed (SIGKILL); no changes');
    expect(editOutcome({ editor: 'vim', name: 'vim' }, { code: null, signal: null, error: 'spawn sh ENOENT' }, false)).toBe('could not start editor "vim": spawn sh ENOENT');
  });
});
