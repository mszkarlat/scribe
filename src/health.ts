// `scribe --health`: what scribe needs and what it uses, checked one by one. The checks are pure
// decisions on facts gathered in `gatherFacts`, so each rule has a unit test.
import { accessSync, constants, existsSync } from 'node:fs';
import { delimiter, isAbsolute, join } from 'node:path';
import { configPath, DEFAULT_CONFIG, loadConfig } from './config.js';
import { editorProgram, editorString } from './nav/editor.js';
import { clipboardTool } from './nav/clipboard.js';
import { shellCommand } from './nav/shell.js';
import { CapsProbe, type Caps } from './term/caps.js';
import { KeyDecoder } from './term/input.js';
import { renderSegments, seg, type Style } from './style/text.js';
import { C } from './style/theme.js';

/** ok: works. warn: missing, and what is lost. fail: scribe cannot run. look: only your eyes can tell. */
export type Status = 'ok' | 'warn' | 'fail' | 'look';

export interface Check {
  name: string;
  status: Status;
  detail: string;
}

/** Everything the checks decide on, gathered once. */
export interface Facts {
  nodeVersion: string;
  config: { path: string; exists: boolean; error: string | null; icons: boolean };
  /** Where each program was found on PATH; null when it was not. */
  git: string | null;
  editor: { command: string; found: string | null };
  /** null when no clipboard tool applies (another platform, or SCRIBE_CLIPBOARD=osc52). */
  clipboard: { tool: string; found: string | null } | null;
  shell: { command: string; found: string | null };
  /** Why the diagram renderer could not be loaded; null when it loaded. */
  renderer: string | null;
  /** The terminal's answers; null when not run in a terminal. */
  terminal: { name: string | null; caps: Caps } | null;
}

const MIN_NODE = 22;

/** The checks, in the order they are printed. */
export function healthChecks(f: Facts): Check[] {
  const checks: Check[] = [];
  const major = Number(f.nodeVersion.split('.')[0]);
  checks.push(major >= MIN_NODE
    ? { name: 'node', status: 'ok', detail: `v${f.nodeVersion}` }
    : { name: 'node', status: 'fail', detail: `v${f.nodeVersion}: scribe needs ${MIN_NODE} or later` });

  if (f.config.error) checks.push({ name: 'config', status: 'fail', detail: `${f.config.error} (scribe --config opens it)` });
  else if (!f.config.exists) checks.push({ name: 'config', status: 'ok', detail: `none, the defaults apply (scribe --config writes ${f.config.path})` });
  else checks.push({ name: 'config', status: 'ok', detail: f.config.path });

  checks.push(f.git
    ? { name: 'git', status: 'ok', detail: f.git }
    : { name: 'git', status: 'warn', detail: 'not found: ignored files are not greyed, and finding a file walks every folder' });

  checks.push(f.editor.found
    ? { name: 'editor', status: 'ok', detail: `${f.editor.command} (${f.editor.found})` }
    : { name: 'editor', status: 'warn', detail: `"${f.editor.command}" not found: e and --config cannot open files (set $VISUAL or $EDITOR)` });

  if (!f.clipboard) checks.push({ name: 'clipboard', status: 'warn', detail: 'no clipboard tool: copying relies on the terminal accepting OSC 52' });
  else if (!f.clipboard.found) checks.push({ name: 'clipboard', status: 'warn', detail: `${f.clipboard.tool} not found: copying relies on the terminal accepting OSC 52` });
  else checks.push({ name: 'clipboard', status: 'ok', detail: f.clipboard.found });

  checks.push(f.shell.found
    ? { name: 'shell', status: 'ok', detail: f.shell.found }
    : { name: 'shell', status: 'warn', detail: `"${f.shell.command}" not found: ! cannot run commands` });

  checks.push(f.renderer
    ? { name: 'diagrams', status: 'warn', detail: `renderer did not load (${f.renderer}): mermaid diagrams are shown as text` }
    : { name: 'diagrams', status: 'ok', detail: 'renderer loads' });

  if (!f.terminal) {
    checks.push({ name: 'terminal', status: 'warn', detail: 'not run in a terminal: run scribe --health in one to check images and colours' });
  } else {
    const name = f.terminal.name ?? 'terminal';
    const { caps } = f.terminal;
    checks.push(caps.graphics
      ? { name: 'images', status: 'ok', detail: `${name} shows images: mermaid diagrams are drawn` }
      : { name: 'images', status: 'warn', detail: `${name} has no Kitty graphics: mermaid diagrams are shown as text` });
    checks.push(caps.bg
      ? { name: 'background', status: 'ok', detail: `${caps.bg}: the explorer is drawn darker` }
      : { name: 'background', status: 'warn', detail: `${name} does not report its background: the explorer is not drawn darker` });
  }

  checks.push(f.config.icons
    ? { name: 'icons', status: 'look', detail: `this should be a folder:   (a box or nothing: use a Nerd Font, or set icons = false)` }
    : { name: 'icons', status: 'ok', detail: 'off (icons = false)' });
  return checks;
}

/** 1 when scribe cannot run (any check failed), else 0. */
export function healthExitCode(checks: readonly Check[]): 0 | 1 {
  return checks.some(c => c.status === 'fail') ? 1 : 0;
}

const MARKS: Record<Status, { mark: string; style: Style }> = {
  ok: { mark: '✓', style: { fg: C.green } },
  warn: { mark: '!', style: { fg: C.yellow, bold: true } },
  fail: { mark: '✗', style: { fg: C.red, bold: true } },
  look: { mark: '?', style: { fg: C.cyan, bold: true } },
};

/** The report: one line per check, its mark coloured when `color`. */
export function healthReport(checks: readonly Check[], color: boolean): string {
  const nameW = Math.max(...checks.map(c => c.name.length));
  return checks.map(c => {
    const { mark, style } = MARKS[c.status];
    return renderSegments([seg(`  ${mark} `, style), seg(`${c.name.padEnd(nameW)}  ${c.detail}`)], color);
  }).join('\n');
}

/** Where `program` is: itself when it has a slash, else the first executable on PATH; null when nowhere. */
export function findProgram(program: string, env: NodeJS.ProcessEnv, isExecutable: (path: string) => boolean = executable): string | null {
  if (program.includes('/')) return isExecutable(program) ? program : null;
  for (const dir of (env['PATH'] ?? '').split(delimiter)) {
    if (!dir || !isAbsolute(dir)) continue;
    const path = join(dir, program);
    if (isExecutable(path)) return path;
  }
  return null;
}

function executable(path: string): boolean {
  try {
    accessSync(path, constants.X_OK);
    return true;
  } catch {
    return false; // not there, or not runnable: either way, not found
  }
}

/** Ask the terminal what it can do, as the viewer does at startup (answered, or timed out). */
async function probeTerminal(): Promise<Caps> {
  const probe = new CapsProbe();
  const decoder = new KeyDecoder();
  const input = process.stdin;
  const onData = (chunk: Buffer): void => {
    for (const key of decoder.feed(chunk.toString('utf8'))) {
      if (key.kind === 'reply') probe.reply(key.seq);
    }
  };
  input.setRawMode(true);
  input.on('data', onData);
  try {
    process.stdout.write(probe.query());
    await probe.done;
  } finally {
    input.off('data', onData);
    input.setRawMode(false);
    input.pause();
  }
  return probe.result;
}

/** Look everything up: the config, the programs, the renderer, and the terminal when there is one. */
export async function gatherFacts(env: NodeJS.ProcessEnv): Promise<Facts> {
  const path = configPath(env);
  let error: string | null = null;
  let icons = DEFAULT_CONFIG.icons;
  try {
    icons = loadConfig(path).icons;
  } catch (err) {
    error = (err as Error).message;
  }
  const editor = editorString(env);
  const tool = clipboardTool(env);
  const shell = shellCommand(env).file;
  let renderer: string | null = null;
  try {
    await import('@resvg/resvg-js');
  } catch (err) {
    renderer = (err as Error).message.split('\n')[0] ?? 'unknown error';
  }
  const inTerminal = process.stdin.isTTY && process.stdout.isTTY;
  return {
    nodeVersion: process.versions.node,
    config: { path, exists: existsSync(path), error, icons },
    git: findProgram('git', env),
    editor: { command: editor, found: findProgram(editorProgram(editor), env) },
    clipboard: tool ? { tool: tool[0], found: findProgram(tool[0], env) } : null,
    shell: { command: shell, found: findProgram(shell, env) },
    renderer,
    terminal: inTerminal ? { name: env['TERM_PROGRAM'] ?? null, caps: await probeTerminal() } : null,
  };
}
