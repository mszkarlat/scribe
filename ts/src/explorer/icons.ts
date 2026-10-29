// Nerd Font icons for the explorer's rows (the `icons` setting): a glyph and its colour, picked by
// exact name, then by extension. The glyphs need a Nerd Font in the terminal; without one they are boxes.
import { C } from '../style/theme.js';
import type { Color } from '../style/text.js';
import type { TreeRow } from './tree.js';

export interface Icon {
  glyph: string;
  /** null: drawn in the row's own colour. */
  color: Color | null;
}

const FOLDER: Icon = { glyph: '', color: C.blue };
const FOLDER_OPEN: Icon = { glyph: '', color: C.blue };
const FILE: Icon = { glyph: '\u{f0214}', color: null };
const ERROR: Icon = { glyph: '', color: C.yellow };

const TS: Icon = { glyph: '', color: C.blue };
const JS: Icon = { glyph: '', color: C.yellow };
const REACT: Icon = { glyph: '', color: C.cyan };
const JSON_ICON: Icon = { glyph: '', color: C.yellow };
const MARKDOWN: Icon = { glyph: '', color: C.brightWhite };
const TEXT: Icon = { glyph: '\u{f0219}', color: C.white };
const CONFIG: Icon = { glyph: '', color: C.brightBlack };
const SHELL: Icon = { glyph: '', color: C.green };
const IMAGE: Icon = { glyph: '', color: C.magenta };
const ARCHIVE: Icon = { glyph: '', color: C.yellow };
const LOCK: Icon = { glyph: '', color: C.brightBlack };
const GIT: Icon = { glyph: '', color: C.red };
const DOCKER: Icon = { glyph: '', color: C.blue };
const NPM: Icon = { glyph: '', color: C.red };
const LICENSE: Icon = { glyph: '', color: C.yellow };
const MAKE: Icon = { glyph: '', color: C.red };
const KEY: Icon = { glyph: '', color: C.yellow };

/** Folders with their own glyph, as LazyVim's tree draws them. Maps, not objects: a file named `constructor` must not find Object.prototype's. */
const FOLDERS = new Map<string, Icon>(Object.entries({
  '.git': { glyph: '', color: C.red },
  '.github': { glyph: '', color: C.brightWhite },
  node_modules: { glyph: '', color: C.green },
  '.config': { glyph: '', color: C.blue },
}));

/** Whole file names (lower case), checked before the extension. */
const NAMES = new Map<string, Icon>(Object.entries({
  'package.json': NPM,
  'package-lock.json': LOCK,
  'yarn.lock': LOCK,
  'pnpm-lock.yaml': LOCK,
  'cargo.lock': LOCK,
  'tsconfig.json': TS,
  dockerfile: DOCKER,
  'docker-compose.yml': DOCKER,
  'docker-compose.yaml': DOCKER,
  makefile: MAKE,
  license: LICENSE,
  'license.md': LICENSE,
  'license.txt': LICENSE,
  '.gitignore': GIT,
  '.gitattributes': GIT,
  '.gitmodules': GIT,
  '.env': KEY,
  '.bashrc': SHELL,
  '.zshrc': SHELL,
  '.profile': SHELL,
}));

/** Extensions (lower case, without the dot). */
const EXTENSIONS = new Map<string, Icon>(Object.entries({
  ts: TS, mts: TS, cts: TS,
  js: JS, mjs: JS, cjs: JS,
  tsx: REACT, jsx: REACT,
  json: JSON_ICON, jsonc: JSON_ICON,
  md: MARKDOWN, markdown: MARKDOWN, mdx: MARKDOWN,
  txt: TEXT, rst: TEXT,
  toml: CONFIG, ini: CONFIG, conf: CONFIG, cfg: CONFIG,
  yml: { glyph: '', color: C.magenta }, yaml: { glyph: '', color: C.magenta },
  sh: SHELL, bash: SHELL, zsh: SHELL, fish: SHELL,
  py: { glyph: '', color: C.yellow },
  rs: { glyph: '', color: C.red },
  go: { glyph: '', color: C.cyan },
  c: { glyph: '', color: C.blue },
  h: { glyph: '', color: C.magenta },
  cpp: { glyph: '', color: C.blue }, hpp: { glyph: '', color: C.magenta },
  java: { glyph: '', color: C.red },
  rb: { glyph: '', color: C.red },
  php: { glyph: '', color: C.magenta },
  lua: { glyph: '', color: C.blue },
  swift: { glyph: '', color: C.red },
  vim: { glyph: '', color: C.green },
  sql: { glyph: '', color: C.white },
  html: { glyph: '', color: C.red },
  css: { glyph: '', color: C.blue },
  scss: { glyph: '', color: C.magenta },
  png: IMAGE, jpg: IMAGE, jpeg: IMAGE, gif: IMAGE, webp: IMAGE, svg: IMAGE, ico: IMAGE,
  pdf: { glyph: '', color: C.red },
  zip: ARCHIVE, tar: ARCHIVE, gz: ARCHIVE, tgz: ARCHIVE, '7z': ARCHIVE,
  lock: LOCK,
}));

/** The icon for a row: a folder's by name or open state, a file's by name, then extension, else a plain file. */
export function iconFor(row: TreeRow): Icon {
  if (row.kind === 'error') return ERROR;
  // A chain of folders (`a/b`) is known by its last.
  if (row.kind === 'dir') return FOLDERS.get(row.name.slice(row.name.lastIndexOf('/') + 1)) ?? (row.open ? FOLDER_OPEN : FOLDER);
  const name = row.name.toLowerCase();
  const byName = NAMES.get(name);
  if (byName) return byName;
  const dot = name.lastIndexOf('.');
  if (dot <= 0) return FILE;
  return EXTENSIONS.get(name.slice(dot + 1)) ?? FILE;
}
