// Load and parse a markdown file into mdast.
import { readFile } from 'node:fs/promises';
import type { Root, RootContent } from 'mdast';
import { unified, type Processor } from 'unified';
import remarkParse from 'remark-parse';
import remarkGfm from 'remark-gfm';
import remarkFrontmatter from 'remark-frontmatter';

let processor: Processor<Root> | undefined;

export function parseMarkdown(source: string): Root {
  processor ??= unified().use(remarkParse).use(remarkGfm).use(remarkFrontmatter, ['yaml', 'toml']) as unknown as Processor<Root>;
  return processor.parse(source.replace(/\r\n?/g, '\n')) as Root;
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

/** Every fence language used in the document, for on-demand highlighter loading. */
export function fenceLanguages(tree: Root): string[] {
  const langs = new Set<string>();
  const visit = (n: RootContent | Root) => {
    if (n.type === 'code' && n.lang) langs.add(n.lang);
    if ('children' in n) for (const c of n.children as RootContent[]) visit(c);
  };
  visit(tree);
  return [...langs];
}
