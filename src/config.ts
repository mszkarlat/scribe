// The config file: $XDG_CONFIG_HOME/scribe/config.toml (default ~/.config/scribe/config.toml).
// Preferences that are also flags (a flag can only turn one off), a width cap, and key remaps.
import { readFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { isAbsolute, join } from 'node:path';
import { parse } from 'smol-toml';
import { MAX_WIDTH } from './args.js';

export interface Config {
  mouse: boolean;
  images: boolean;
  watch: boolean;
  restore: boolean;
  /** Start with long lines wrapped (`w` toggles it). */
  wrap: boolean;
  /** The widest the document is laid out, in columns; null fills the pane. */
  maxWidth: number | null;
  /** Remapped keys: the key pressed → the built-in key it acts as. */
  keys: ReadonlyMap<string, string>;
}

export const DEFAULT_CONFIG: Config = {
  mouse: true, images: true, watch: true, restore: true, wrap: true, maxWidth: null, keys: new Map(),
};

const SWITCHES = ['mouse', 'images', 'watch', 'restore', 'wrap'] as const;
const SETTINGS = [...SWITCHES, 'max-width', 'keys'];

/** Keys with a name, as the input reader names them; any other key is one printable character. */
const NAMED_KEYS = new Set(['up', 'down', 'left', 'right', 'home', 'end', 'pgup', 'pgdn', 'delete', 'escape', 'enter', 'tab', 'backspace']);

/** Where the config file is: under $XDG_CONFIG_HOME when it is an absolute path (as the spec says), else ~/.config. */
export function configPath(env: NodeJS.ProcessEnv): string {
  const xdg = env['XDG_CONFIG_HOME'];
  const base = xdg && isAbsolute(xdg) ? xdg : join(homedir(), '.config');
  return join(base, 'scribe', 'config.toml');
}

/** The config at `path`: the defaults when there is no file. A file that cannot be read or is not valid throws, naming it. */
export function loadConfig(path: string): Config {
  let text: string;
  try {
    text = readFileSync(path, 'utf8');
  } catch (err) {
    if ((err as NodeJS.ErrnoException).code === 'ENOENT') return DEFAULT_CONFIG;
    throw new Error(`cannot read ${path}: ${(err as Error).message}`);
  }
  try {
    return parseConfig(text);
  } catch (err) {
    throw new Error(`${path}: ${(err as Error).message}`);
  }
}

/** Parse and check a config file's text. Unknown settings are errors, so a typo is never silently ignored. */
export function parseConfig(text: string): Config {
  const table = parse(text);
  const config: Config = { ...DEFAULT_CONFIG };
  for (const name of Object.keys(table)) {
    if (!SETTINGS.includes(name)) throw new Error(`unknown setting "${name}" (known: ${SETTINGS.join(', ')})`);
  }
  for (const name of SWITCHES) {
    const value = table[name];
    if (value === undefined) continue;
    if (typeof value !== 'boolean') throw new Error(`${name} must be true or false`);
    config[name] = value;
  }
  const maxWidth = table['max-width'];
  if (maxWidth !== undefined) {
    if (typeof maxWidth !== 'number' || !Number.isInteger(maxWidth) || maxWidth < 1) throw new Error('max-width must be a positive whole number of columns');
    config.maxWidth = Math.min(maxWidth, MAX_WIDTH);
  }
  const keys = table['keys'];
  if (keys !== undefined) config.keys = parseKeys(keys);
  return config;
}

/** `[keys]`: each entry is `pressed = "acts-as"`, for example `x = "q"` makes x quit. */
function parseKeys(value: unknown): Map<string, string> {
  if (typeof value !== 'object' || value === null || Array.isArray(value) || value instanceof Date) {
    throw new Error('keys must be a table: [keys], then lines such as x = "q"');
  }
  const out = new Map<string, string>();
  for (const [pressed, actsAs] of Object.entries(value as Record<string, unknown>)) {
    if (typeof actsAs !== 'string') throw new Error(`keys.${pressed} must be a key name in quotes, such as "q"`);
    out.set(keyName(pressed), keyName(actsAs));
  }
  return out;
}

/** A key as the input reader names it: one printable character, `space`, or a named key. */
function keyName(name: string): string {
  if (name === 'space') return ' ';
  if (/^[0-9]$/.test(name)) throw new Error(`key "${name}": digits type search-result numbers and cannot be remapped`);
  if (NAMED_KEYS.has(name)) return name;
  if ([...name].length === 1 && /^\P{C}$/u.test(name) && name !== ' ') return name;
  throw new Error(`"${name}" is not a key: use one character, space, or one of ${[...NAMED_KEYS].join(', ')}`);
}
