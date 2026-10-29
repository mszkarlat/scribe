// Parse a file into mdast: markdown, or source code shown whole as one code block.
import { basename } from 'node:path';
import type { Code, Root, RootContent } from 'mdast';
import { unified, type Processor } from 'unified';
import remarkParse from 'remark-parse';
import remarkGfm from 'remark-gfm';
import remarkFrontmatter from 'remark-frontmatter';
import { languageId } from './highlight.js';
import { sanitise } from './style/text.js';

let gfm: Processor<Root> | undefined;
let plain: Processor<Root> | undefined;

/** The string fields a parser fills from the source (after decoding character references). */
const TEXT_FIELDS = ['value', 'alt', 'url', 'title', 'lang', 'meta', 'label', 'identifier'] as const;

/**
 * Parse markdown into mdast. A document is untrusted: characters that could reach the terminal as
 * an escape sequence, reverse displayed text or place an image are removed from the source first
 * (line breaks and tabs stay, so line numbers do not move), and again from every string the parser
 * produced, because a character reference such as `&#x202e;` is decoded only during parsing.
 *
 * GFM's transforms recurse over the tree, and Node 22's stack gives out near 5,000 nested quotes:
 * such a document is parsed as plain CommonMark instead, and if even that fails, shown as text.
 */
export function parseMarkdown(source: string): Root {
  gfm ??= unified().use(remarkParse).use(remarkGfm).use(remarkFrontmatter, ['yaml', 'toml']) as unknown as Processor<Root>;
  plain ??= unified().use(remarkParse) as unknown as Processor<Root>;
  const clean = sanitise(source.replace(/\r\n?/g, '\n'));
  let tree: Root;
  try { tree = gfm.parse(clean) as Root; }
  catch (err) {
    if (!(err instanceof RangeError)) throw err;
    try { tree = plain.parse(clean) as Root; }
    catch { tree = { type: 'root', children: [{ type: 'paragraph', children: [{ type: 'text', value: clean }] }] }; }
  }
  for (const n of walk(tree)) {
    const any = n as unknown as Record<string, unknown>;
    for (const f of TEXT_FIELDS) if (typeof any[f] === 'string') any[f] = sanitise(any[f] as string);
  }
  return tree;
}

/** Extensions read as markdown. Any other file is shown as code (plain text when its language is unknown). */
const MARKDOWN_EXTENSIONS: ReadonlySet<string> = new Set(['md', 'markdown', 'mdown', 'mkd', 'mkdn']);

/**
 * Files known by their whole name, which have no telling extension: shell startup files (seldom
 * with a `#!` line), and build files.
 */
const CODE_FILE_NAMES: Readonly<Record<string, string>> = {
  '.bashrc': 'bash', '.bash_profile': 'bash', '.bash_login': 'bash', '.bash_logout': 'bash', '.bash_aliases': 'bash',
  '.zshrc': 'zsh', '.zshenv': 'zsh', '.zprofile': 'zsh', '.zlogin': 'zsh', '.zlogout': 'zsh',
  '.profile': 'sh', '.envrc': 'bash',
  Dockerfile: 'docker', Containerfile: 'docker',
  Makefile: 'make', makefile: 'make', GNUmakefile: 'make',
  'CMakeLists.txt': 'cmake',
};

/** A shell named on a `#!` line, directly or through `env` (`#!/bin/sh`, `#!/usr/bin/env -S bash -e`); a BOM may come first. */
const SHEBANG = /^\uFEFF?#![ \t]*(?:\S*\/)?(?:env[ \t]+(?:-\S+[ \t]+)*)?(sh|bash|zsh|dash|ksh)(?![\w./-])/;

/** The fence language of plain text: no highlighting. */
export const PLAIN_TEXT = 'text';

/**
 * The language a file is shown as code in, or null for markdown. The name decides, in order: a
 * known whole name (`.bashrc`, `Makefile`), then markdown extensions, then any extension shiki
 * knows as a language or alias (`.py`, `.yml`, `.rs`). Any other file is shell when its first
 * line is a shell `#!` line, and plain text otherwise.
 */
export function codeLanguage(path: string, source: string): string | null {
  const name = basename(path);
  const byName = CODE_FILE_NAMES[name];
  if (byName) return byName;
  const dot = name.lastIndexOf('.');
  const ext = dot > 0 ? name.slice(dot + 1).toLowerCase() : '';
  if (MARKDOWN_EXTENSIONS.has(ext)) return null;
  // The extension itself is the fence language: the highlighter resolves aliases such as `yml`.
  if (ext && languageId(ext)) return ext;
  const shell = SHEBANG.exec(source)?.[1];
  if (!shell) return PLAIN_TEXT;
  return shell === 'bash' || shell === 'zsh' ? shell : 'sh';
}

/**
 * A whole file as one code block, so it gets the highlighting, search, selection and
 * no-wrap of a fence, without its frame. The node spans lines 1..N with one row per line, so `e`, change markers and
 * the reading position map row k to line k (no fence lines, see `exactLines`).
 */
export function parseCode(source: string, lang: string): Root {
  const clean = sanitise(source.replace(/\r\n?/g, '\n'));
  // A final newline ends the last line, as the line diff counts it.
  const value = clean.endsWith('\n') ? clean.slice(0, -1) : clean;
  const lines = value === '' ? 1 : value.split('\n').length;
  const position = { start: { line: 1, column: 1 }, end: { line: lines, column: 1 } };
  // `bare`: shown without the frame and label a fence gets (see `renderCode`).
  return { type: 'root', children: [{ type: 'code', lang, meta: null, value, position, data: { bare: true } as Code['data'] }], position };
}

/** Parse a file by its kind: markdown, or source code and plain text (see `codeLanguage`). */
export function parseFile(path: string, source: string): Root {
  const lang = codeLanguage(path, source);
  return lang ? parseCode(source, lang) : parseMarkdown(source);
}

/** Every node of the tree, parents before children, without recursion (nesting is unbounded). */
export function* walk(tree: Root): Generator<RootContent> {
  const stack: RootContent[] = [...tree.children].reverse();
  while (stack.length) {
    const n = stack.pop()!;
    yield n;
    if ('children' in n) for (let i = n.children.length - 1; i >= 0; i--) stack.push(n.children[i] as RootContent);
  }
}

/** Every fence language used in the document, for on-demand highlighter loading. */
export function fenceLanguages(tree: Root): string[] {
  const langs = new Set<string>();
  for (const n of walk(tree)) if (n.type === 'code' && n.lang) langs.add(n.lang);
  return [...langs];
}
