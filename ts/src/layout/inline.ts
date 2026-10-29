// Phrasing content (mdast) → styled segments.
import type { Definition, PhrasingContent } from 'mdast';
import { merge, sanitise, seg, type Segment, type Style, PLAIN } from '../style/text.js';
import { theme } from '../style/theme.js';

export interface InlineContext {
  /** Link/image reference definitions, keyed by normalised identifier. */
  definitions: Map<string, Definition>;
  /** Footnote identifier → display number, assigned on first reference. */
  footnotes: Map<string, number>;
  /** Current nesting of phrasing nodes; past `MAX_DEPTH` the rest is rendered as plain text. */
  depth: number;
}

/** Deeper than any real document, shallower than the call stack: `*` 5,000 times would overflow it. */
export const MAX_DEPTH = 100;

/** Every text value under `node`, in order, found without recursion (for nesting too deep to render). */
export function deepText(node: object): string {
  const stack: object[] = [node];
  const parts: string[] = [];
  while (stack.length) {
    const n = stack.pop() as { value?: unknown; alt?: unknown; children?: object[] };
    if (typeof n.value === 'string') parts.push(n.value);
    else if (typeof n.alt === 'string') parts.push(n.alt);
    if (n.children) for (let i = n.children.length - 1; i >= 0; i--) stack.push(n.children[i]!);
  }
  return parts.join('');
}

export function footnoteNumber(ctx: InlineContext, identifier: string): number {
  let n = ctx.footnotes.get(identifier);
  if (n === undefined) { n = ctx.footnotes.size + 1; ctx.footnotes.set(identifier, n); }
  return n;
}

const isBlank = (c: string | undefined): boolean => c === ' ' || c === '\t';

/**
 * Soft line breaks become one space, with the blanks around them dropped. Done by hand: a regex
 * such as `[ \t]*\n[ \t]*` is quadratic in a run of blanks that has no newline after it, and a
 * paragraph of 100k spaces then froze every layout for seconds.
 */
function normaliseText(s: string): string {
  s = sanitise(s);
  if (s.includes('\n')) {
    const parts = s.split('\n');
    for (let i = 0; i < parts.length; i++) {
      const p = parts[i]!;
      let a = 0, b = p.length;
      if (i > 0) while (a < b && isBlank(p[a])) a++;
      if (i < parts.length - 1) while (b > a && isBlank(p[b - 1])) b--;
      parts[i] = p.slice(a, b);
    }
    s = parts.join(' ');
  }
  return s.includes('\t') ? s.replace(/\t/g, ' ') : s;
}

export function renderInline(nodes: readonly PhrasingContent[], style: Style, ctx: InlineContext): Segment[] {
  const out: Segment[] = [];
  for (const n of nodes) renderNode(n, style, ctx, out);
  return out;
}

function renderNode(node: PhrasingContent, style: Style, ctx: InlineContext, out: Segment[]): void {
  switch (node.type) {
    case 'text':
      out.push(seg(normaliseText(node.value), style));
      return;
    case 'emphasis':
      renderChildren(node.children, merge(style, theme.emphasis), ctx, out);
      return;
    case 'strong':
      renderChildren(node.children, merge(style, theme.strong), ctx, out);
      return;
    case 'delete':
      renderChildren(node.children, merge(style, theme.strike), ctx, out);
      return;
    case 'inlineCode':
      // A code span may cross a line ending in the source; it is one space in the span (CommonMark 6.1).
      out.push(seg(sanitise(node.value).replace(/[\t\n]/g, ' '), merge(style, theme.inlineCode)));
      return;
    case 'break':
      out.push(seg('\n', PLAIN));
      return;
    case 'html':
      out.push(seg(normaliseText(node.value), merge(style, theme.html)));
      return;
    case 'link':
      renderLink(node.children, node.url, style, ctx, out);
      return;
    case 'linkReference': {
      // micromark only emits a reference when its definition exists; the fallback is for hand-built trees.
      const def = ctx.definitions.get(node.identifier.toLowerCase());
      if (def) renderLink(node.children, def.url, style, ctx, out);
      else renderChildren(node.children, style, ctx, out);
      return;
    }
    case 'image':
      renderImage(node.alt ?? '', node.url, style, out);
      return;
    case 'imageReference': {
      const def = ctx.definitions.get(node.identifier.toLowerCase());
      if (def) renderImage(node.alt ?? '', def.url, style, out);
      else out.push(seg(`![${normaliseText(node.alt ?? '')}]`, style));
      return;
    }
    case 'footnoteReference':
      out.push(seg(`[${footnoteNumber(ctx, node.identifier)}]`, merge(style, theme.footnoteRef)));
      return;
    default: {
      // Unknown phrasing node: keep its text so nothing is silently dropped.
      const any = node as { children?: PhrasingContent[]; value?: string };
      if (any.children) renderChildren(any.children, style, ctx, out);
      else if (typeof any.value === 'string') out.push(seg(normaliseText(any.value), style));
    }
  }
}

function renderChildren(children: readonly PhrasingContent[], style: Style, ctx: InlineContext, out: Segment[]): void {
  if (ctx.depth >= MAX_DEPTH) {
    for (const c of children) out.push(seg(normaliseText(deepText(c)), style));
    return;
  }
  ctx.depth++;
  try { for (const c of children) renderNode(c, style, ctx, out); } finally { ctx.depth--; }
}

function renderLink(children: readonly PhrasingContent[], url: string, style: Style, ctx: InlineContext, out: Segment[]): void {
  const start = out.length;
  const href = url ? { href: url } : {};
  renderChildren(children, merge(style, { ...theme.link, ...href }), ctx, out);
  const label = out.slice(start).map(s => s.text).join('');
  // An autolink's text is its url, less the `mailto:` or (for `www.` links) the `http://` GFM adds.
  const shown = url.replace(/^mailto:/, '').replace(/^http:\/\/(?=www\.)/, '');
  if (label.trim() === shown || label.trim() === url || !url) return;
  out.push(seg(` (${url})`, merge(style, { ...theme.url, ...href })));
}

function renderImage(alt: string, url: string, style: Style, out: Segment[]): void {
  // Inside a link (a badge), the link is what opens, not the image file.
  const href = style.href ? {} : url ? { href: url } : {};
  out.push(seg(`▣ ${normaliseText(alt) || 'image'}`, merge(style, { ...theme.image, ...href })));
  if (url) out.push(seg(` (${url})`, merge(style, { ...theme.url, ...href })));
}

/** The readable text of phrasing content: link text without its URL, image alt, code spans. */
export function plainText(nodes: readonly PhrasingContent[]): string {
  let out = '';
  for (const n of nodes) {
    const any = n as { type: string; value?: string; alt?: string | null; children?: PhrasingContent[] };
    if (any.type === 'break') out += ' ';
    else if (any.type === 'image' || any.type === 'imageReference') out += any.alt ?? '';
    else if (any.type === 'footnoteReference' || any.type === 'html') continue;
    else if (any.children) out += plainText(any.children);
    else if (typeof any.value === 'string') out += any.value;
  }
  return sanitise(out).replace(/\s+/g, ' ').trim();
}
