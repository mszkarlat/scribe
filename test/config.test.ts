// The config file: preferences, a width cap and key remaps, checked strictly.
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { homedir, tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { CONFIG_TEMPLATE, configPath, DEFAULT_CONFIG, loadConfig, parseConfig, SETTINGS } from '../src/config.js';
import { parseArgs } from '../src/args.js';
import { parseMarkdown } from '../src/document.js';
import { Viewer } from '../src/viewer.js';

describe('config file', () => {
  it('lives under $XDG_CONFIG_HOME when it is absolute, else ~/.config', () => {
    expect(configPath({ XDG_CONFIG_HOME: '/x/conf' })).toBe('/x/conf/scribe/config.toml');
    expect(configPath({ XDG_CONFIG_HOME: 'relative' })).toBe(join(homedir(), '.config', 'scribe', 'config.toml'));
    expect(configPath({})).toBe(join(homedir(), '.config', 'scribe', 'config.toml'));
  });

  it('reads preferences, max-width and key remaps', () => {
    const c = parseConfig('mouse = false\nwrap = false\nicons = false\nmax-width = 100\n\n[keys]\nx = "q"\nspace = "d"\nescape = "q"\n');
    expect(c).toMatchObject({ mouse: false, wrap: false, icons: false, images: true, watch: true, restore: true, maxWidth: 100 });
    expect([...c.keys]).toEqual([['x', 'q'], [' ', 'd'], ['escape', 'q']]);
    expect(parseConfig('')).toEqual(DEFAULT_CONFIG);
  });

  it('rejects unknown settings, wrong types and things that are not keys', () => {
    expect(() => parseConfig('mosue = false')).toThrow(/unknown setting "mosue"/);
    expect(() => parseConfig('mouse = "no"')).toThrow(/mouse must be true or false/);
    for (const w of ['0', '-5', '2.5', '"80"']) expect(() => parseConfig(`max-width = ${w}`), w).toThrow(/max-width/);
    expect(parseConfig('explorer-width = 40').explorerWidth).toBe(40);
    for (const w of ['0', '2.5', '"wide"']) expect(() => parseConfig(`explorer-width = ${w}`), w).toThrow(/explorer-width/);
    expect(() => parseConfig('keys = "q"')).toThrow(/keys must be a table/);
    expect(() => parseConfig('[keys]\nxy = "q"')).toThrow(/"xy" is not a key/);
    expect(() => parseConfig('[keys]\nx = 1')).toThrow(/keys.x must be a key name/);
    expect(() => parseConfig('[keys]\n5 = "q"')).toThrow(/digits/);
    expect(() => parseConfig('mouse = ')).toThrow();
  });

  describe('on disk', () => {
    let dir = '';
    afterEach(() => { if (dir) rmSync(dir, { recursive: true, force: true }); });
    it('is the defaults when missing, and an error naming the file when broken', () => {
      dir = mkdtempSync(join(tmpdir(), 'scribe-config-'));
      const path = join(dir, 'config.toml');
      expect(loadConfig(path)).toBe(DEFAULT_CONFIG);
      writeFileSync(path, 'max-width = "wide"\n');
      expect(() => loadConfig(path)).toThrow(`${path}: max-width must be a positive whole number of columns`);
    });

    it('scribe --config writes the commented defaults once, then opens the file in the editor, even a broken one', () => {
      expect(parseArgs(['--config'])).toEqual({ kind: 'config' });
      expect(parseConfig(CONFIG_TEMPLATE)).toEqual(DEFAULT_CONFIG); // all commented out: changes nothing
      for (const name of SETTINGS) expect(CONFIG_TEMPLATE).toContain(`# ${name === 'keys' ? '[keys]' : `${name} =`}`);
      dir = mkdtempSync(join(tmpdir(), 'scribe-config-'));
      const path = join(dir, 'scribe', 'config.toml');
      const cli = join(import.meta.dirname, '..', 'src', 'cli.ts');
      // The editor records the file it was given.
      const editor = `sh -c 'echo "$2" > ${join(dir, 'opened')}' sh`;
      const run = () => spawnSync(process.execPath, ['--import', 'tsx', cli, '--config'], {
        encoding: 'utf8', env: { ...process.env, XDG_CONFIG_HOME: dir, VISUAL: editor },
      });
      const first = run();
      expect(first.status).toBe(0);
      expect(first.stderr).toContain(`wrote ${path}`);
      expect(readFileSync(path, 'utf8')).toBe(CONFIG_TEMPLATE);
      expect(readFileSync(join(dir, 'opened'), 'utf8').trim()).toBe(path);
      writeFileSync(path, 'colour = true\n'); // broken: scribe itself would refuse to start
      const second = run();
      expect(second.status).toBe(0);
      expect(second.stderr).not.toContain('wrote');
      expect(readFileSync(path, 'utf8')).toBe('colour = true\n');
    });

    it('is read by scribe: piped output keeps to max-width, and a broken file stops it with status 2', () => {
      dir = mkdtempSync(join(tmpdir(), 'scribe-config-'));
      mkdirSync(join(dir, 'scribe'));
      const cli = join(import.meta.dirname, '..', 'src', 'cli.ts');
      const run = () => spawnSync(process.execPath, ['--import', 'tsx', cli, '-'], {
        input: 'word '.repeat(40), encoding: 'utf8', env: { ...process.env, XDG_CONFIG_HOME: dir, COLUMNS: '80' },
      });
      writeFileSync(join(dir, 'scribe', 'config.toml'), 'max-width = 30\n');
      const ok = run();
      expect(ok.status).toBe(0);
      expect(Math.max(...ok.stdout.split('\n').map(l => l.length))).toBeLessThanOrEqual(30);
      writeFileSync(join(dir, 'scribe', 'config.toml'), 'colour = true\n');
      const bad = run();
      expect(bad.status).toBe(2);
      expect(bad.stderr).toContain('unknown setting "colour"');
    }, 30_000);
  });
});

describe('the viewer with a config', () => {
  const doc = Array.from({ length: 5 }, () => 'word '.repeat(60)).join('\n\n');
  const make = (opts: object) => {
    const v = new Viewer('t.md', parseMarkdown(doc), { mouse: false, ...opts });
    v.relayout();
    return v as unknown as { lines: { width: number }[]; wrap: boolean; quit(): void; handle(k: object): void };
  };

  it('lays prose out no wider than max-width, and the pane when it is narrower', () => {
    const wide = make({ maxWidth: 60 });
    expect(Math.max(...wide.lines.map(l => l.width))).toBeLessThanOrEqual(60);
    const narrow = make({ maxWidth: 10_000 });
    expect(Math.max(...narrow.lines.map(l => l.width))).toBeGreaterThan(60);
  });

  it('starts in no-wrap mode with wrap = false', () => {
    expect(make({ wrap: false }).wrap).toBe(false);
    expect(make({}).wrap).toBe(true);
  });

  it('acts on a remapped key as on the key it stands for, but not with Ctrl', () => {
    const v = make({ keys: new Map([['x', 'q']]) });
    const quit = vi.spyOn(v, 'quit').mockImplementation(() => undefined);
    v.handle({ kind: 'key', name: 'x', ctrl: true });
    expect(quit).not.toHaveBeenCalled();
    v.handle({ kind: 'key', name: 'x' });
    expect(quit).toHaveBeenCalledOnce();
  });
});
