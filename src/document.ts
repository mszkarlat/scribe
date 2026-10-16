// Parse markdown into mdast.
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
