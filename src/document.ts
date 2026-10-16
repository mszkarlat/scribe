// Load and parse a markdown file into mdast.
import { readFile } from 'node:fs/promises';
import type { Root, RootContent } from 'mdast';
import { unified, type Processor } from 'unified';
import remarkParse from 'remark-parse';
import remarkGfm from 'remark-gfm';
import remarkFrontmatter from 'remark-frontmatter';
import { sanitise } from './style/text.js';

let processor: Processor<Root> | undefined;

/**
 * Parse markdown into mdast. Control characters are removed from the source first (line breaks
 * and tabs stay, so line numbers do not move): a document is untrusted, and a raw escape sequence
 * in a link destination or a fence label would otherwise reach the terminal as written.
 */
export function parseMarkdown(source: string): Root {
  processor ??= unified().use(remarkParse).use(remarkGfm).use(remarkFrontmatter, ['yaml', 'toml']) as unknown as Processor<Root>;
  return processor.parse(sanitise(source.replace(/\r\n?/g, '\n'))) as Root;
}

export interface Document {
  path: string;
  source: string;
  tree: Root;
}

export async function loadDocument(path: string): Promise<Document> {
  const source = await readFile(path, 'utf8');
  return { path, source, tree: parseMarkdown(source) };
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
