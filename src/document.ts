// Parse a file into mdast: markdown, or source code shown whole as one code block.
import { basename } from 'node:path';
import type { Root, RootContent } from 'mdast';
import { unified, type Processor } from 'unified';
import remarkParse from 'remark-parse';
import remarkGfm from 'remark-gfm';
import remarkFrontmatter from 'remark-frontmatter';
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

/** Extensions shown as source code rather than markdown, with the fence language they highlight as. */
const CODE_EXTENSIONS: Readonly<Record<string, string>> = { sh: 'sh', bash: 'bash', zsh: 'zsh' };

/** A shell named on a `#!` line, directly or through `env` (`#!/bin/sh`, `#!/usr/bin/env -S bash -e`); a BOM may come first. */
const SHEBANG = /^\uFEFF?#![ \t]*(?:\S*\/)?(?:env[ \t]+(?:-\S+[ \t]+)*)?(sh|bash|zsh|dash|ksh)(?![\w./-])/;

/**
 * The language a file is shown as code in, or null for markdown. The extension decides; a file
 * with none (`deploy`, `.envrc`) is code only when its first line is a shell `#!` line.
 */
export function codeLanguage(path: string, source: string): string | null {
  const name = basename(path);
  const dot = name.lastIndexOf('.');
  if (dot > 0) return CODE_EXTENSIONS[name.slice(dot + 1).toLowerCase()] ?? null;
  const shell = SHEBANG.exec(source)?.[1];
  if (!shell) return null;
  return shell === 'bash' || shell === 'zsh' ? shell : 'sh';
}

/**
 * A whole file as one code block, so it gets the highlighting, frame, search, selection and
 * no-wrap of a fence. The node spans lines 1..N with one row per line, so `e`, change markers and
 * the reading position map row k to line k (no fence lines, see `exactLines`).
 */
export function parseCode(source: string, lang: string): Root {
  const clean = sanitise(source.replace(/\r\n?/g, '\n'));
  // A final newline ends the last line, as the line diff counts it.
  const value = clean.endsWith('\n') ? clean.slice(0, -1) : clean;
  const lines = value === '' ? 1 : value.split('\n').length;
  const position = { start: { line: 1, column: 1 }, end: { line: lines, column: 1 } };
  return { type: 'root', children: [{ type: 'code', lang, meta: null, value, position }], position };
}

/** Parse a file by its kind: source code (see `codeLanguage`) or markdown. */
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
