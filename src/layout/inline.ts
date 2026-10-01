// Phrasing content (mdast) → styled segments.
import type { Definition, PhrasingContent } from 'mdast';
import { merge, sanitise, seg, type Segment, type Style, PLAIN } from '../style/text.js';
import { theme } from '../style/theme.js';

export interface InlineContext {
  /** Link/image reference definitions, keyed by normalised identifier. */
  definitions: Map<string, Definition>;
  /** Footnote identifier → display number, assigned on first reference. */
  footnotes: Map<string, number>;
}

export function footnoteNumber(ctx: InlineContext, identifier: string): number {
  let n = ctx.footnotes.get(identifier);
  if (n === undefined) { n = ctx.footnotes.size + 1; ctx.footnotes.set(identifier, n); }
  return n;
}

function normaliseText(s: string): string {
  return sanitise(s).replace(/[ \t]*\n[ \t]*/g, ' ').replace(/\t/g, ' ');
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
      out.push(seg(sanitise(node.value).replace(/\t/g, ' '), merge(style, theme.inlineCode)));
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
      const def = ctx.definitions.get(node.identifier.toLowerCase());
      if (def) renderLink(node.children, def.url, style, ctx, out);
      else {
        out.push(seg('[', style));
        renderChildren(node.children, style, ctx, out);
        out.push(seg(']', style));
        if (node.referenceType === 'full' && node.label) out.push(seg(`[${node.label}]`, style));
      }
      return;
    }
    case 'image':
      renderImage(node.alt ?? '', node.url, style, out);
      return;
    case 'imageReference': {
      const def = ctx.definitions.get(node.identifier.toLowerCase());
      if (def) renderImage(node.alt ?? '', def.url, style, out);
      else out.push(seg(`![${node.alt ?? ''}]`, style));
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
  for (const c of children) renderNode(c, style, ctx, out);
}

function renderLink(children: readonly PhrasingContent[], url: string, style: Style, ctx: InlineContext, out: Segment[]): void {
  const start = out.length;
  const href = url ? { href: url } : {};
  renderChildren(children, merge(style, { ...theme.link, ...href }), ctx, out);
  const label = out.slice(start).map(s => s.text).join('');
  const shown = url.replace(/^mailto:/, '');
  if (label.trim() === shown || label.trim() === url || !url) return; // autolink: text is the url
  out.push(seg(` (${url})`, merge(style, { ...theme.url, ...href })));
}

function renderImage(alt: string, url: string, style: Style, out: Segment[]): void {
  const href = url ? { href: url } : {};
  out.push(seg(`▣ ${alt || 'image'}`, merge(style, { ...theme.image, ...href })));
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
