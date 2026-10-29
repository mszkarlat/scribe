// scribe --health: each check's verdict from the facts gathered, the exit status, and PATH lookup.
import { describe, expect, it } from 'vitest';
import { parseArgs } from '../src/args.js';
import { findProgram, healthChecks, healthExitCode, healthReport, type Facts } from '../src/health.js';

const healthy: Facts = {
  nodeVersion: '24.1.0',
  config: { path: '/home/u/.config/scribe/config.toml', exists: true, error: null, icons: true },
  git: '/usr/bin/git',
  editor: { command: 'nvim', found: '/usr/bin/nvim' },
  clipboard: { tool: 'pbcopy', found: '/usr/bin/pbcopy' },
  shell: { command: '/bin/zsh', found: '/bin/zsh' },
  renderer: null,
  terminal: { name: 'ghostty', caps: { graphics: true, cellW: 8, cellH: 16, fg: '#ffffff', bg: '#1a1b26' } },
};

const status = (f: Facts, name: string) => healthChecks(f).find(c => c.name === name)?.status;

describe('scribe --health', () => {
  it('is its own mode', () => {
    expect(parseArgs(['--health'])).toEqual({ kind: 'health' });
  });

  it('passes a healthy setup, asking only to look at the sample icon', () => {
    const checks = healthChecks(healthy);
    expect(checks.filter(c => c.status !== 'ok').map(c => c.name)).toEqual(['icons']);
    expect(healthExitCode(checks)).toBe(0);
  });

  it('fails only on what stops scribe: an old node or a broken config', () => {
    expect(status({ ...healthy, nodeVersion: '20.11.0' }, 'node')).toBe('fail');
    expect(healthExitCode(healthChecks({ ...healthy, nodeVersion: '20.11.0' }))).toBe(1);
    const broken = { ...healthy, config: { ...healthy.config, error: 'unknown setting "colour"' } };
    expect(status(broken, 'config')).toBe('fail');
  });

  it('warns, naming what is lost, for each missing optional piece', () => {
    const missing: Facts = {
      ...healthy,
      git: null,
      editor: { command: 'nvim', found: null },
      clipboard: null,
      shell: { command: '/bin/fish', found: null },
      renderer: 'cannot load native module',
      terminal: { name: 'iTerm.app', caps: { graphics: false, cellW: 8, cellH: 16, fg: null, bg: null } },
    };
    const checks = healthChecks(missing);
    for (const name of ['git', 'editor', 'clipboard', 'shell', 'diagrams', 'images', 'background']) {
      expect(checks.find(c => c.name === name)?.status, name).toBe('warn');
    }
    expect(healthExitCode(checks)).toBe(0);
    expect(status({ ...healthy, terminal: null }, 'terminal')).toBe('warn');
    expect(status({ ...healthy, config: { ...healthy.config, icons: false } }, 'icons')).toBe('ok');
  });

  it('prints one line per check, uncoloured when asked', () => {
    const report = healthReport(healthChecks(healthy), false);
    expect(report.split('\n')).toHaveLength(healthChecks(healthy).length);
    expect(report).toContain('  ✓ git         /usr/bin/git');
    expect(report).not.toContain('\x1b[');
  });

  it('finds a program on PATH, or by its own path, only when it can be run', () => {
    const runnable = new Set(['/opt/bin/git', '/usr/local/bin/hx']);
    const env = { PATH: 'relative:/usr/bin:/opt/bin' };
    expect(findProgram('git', env, p => runnable.has(p))).toBe('/opt/bin/git');
    expect(findProgram('/usr/local/bin/hx', env, p => runnable.has(p))).toBe('/usr/local/bin/hx');
    expect(findProgram('nvim', env, p => runnable.has(p))).toBeNull();
    expect(findProgram('git', {}, p => runnable.has(p))).toBeNull();
  });
});
