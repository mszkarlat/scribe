// C4 (Context / Container / Component) → flowchart, plus the parsed model for the text listing.

export type C4Kind = 'person' | 'system' | 'container' | 'component';
export type C4Shape = 'box' | 'db' | 'queue';

export interface C4Element {
  alias: string;
  label: string;
  kind: C4Kind;
  shape: C4Shape;
  external: boolean;
  tech?: string;
  desc?: string;
  boundary?: string;
}

export interface C4Boundary { alias: string; label: string; type?: string; parent?: string }

export interface C4Rel { from: string; to: string; label?: string; tech?: string; bidirectional: boolean }

export interface C4Model {
  kind: string;
  title?: string;
  elements: C4Element[];
  boundaries: C4Boundary[];
  rels: C4Rel[];
  /** Macros the translator does not understand; reported, never fatal. */
  unknown: string[];
}

interface Args { positional: string[]; named: Record<string, string> }

/** Split macro arguments on top-level commas. Only `"` quotes; `$name=value` args are collected by name. */
function splitArgs(raw: string): Args {
  const parts: string[] = [];
  let cur = '';
  let quoted = false;
  let depth = 0;
  for (const ch of raw) {
    if (quoted) { if (ch === '"') quoted = false; else cur += ch; continue; }
    if (ch === '"') { quoted = true; continue; }
    if (ch === '(') depth++;
    if (ch === ')') depth--;
    if (ch === ',' && depth === 0) { parts.push(cur); cur = ''; continue; }
    cur += ch;
  }
  parts.push(cur);
  const args: Args = { positional: [], named: {} };
  for (const p of parts) {
    const t = p.trim();
    const named = /^\$(\w+)\s*=\s*(.*)$/.exec(t);
    if (named) args.named[named[1]!] = named[2]!.replace(/^"|"$/g, '');
    else args.positional.push(t);
  }
  return args;
}

const ELEMENT: Record<string, [C4Kind, C4Shape]> = {
  Person: ['person', 'box'],
  System: ['system', 'box'], SystemDb: ['system', 'db'], SystemQueue: ['system', 'queue'],
  Container: ['container', 'box'], ContainerDb: ['container', 'db'], ContainerQueue: ['container', 'queue'],
  Component: ['component', 'box'], ComponentDb: ['component', 'db'], ComponentQueue: ['component', 'queue'],
};
const BOUNDARY = new Set(['Boundary', 'Enterprise_Boundary', 'System_Boundary', 'Container_Boundary', 'Node', 'Deployment_Node', 'Node_L', 'Node_R']);
const IGNORED = /^(UpdateElementStyle|UpdateRelStyle|UpdateLayoutConfig|UpdateBoundaryStyle|AddElementTag|AddRelTag|SetPropertyHeader|WithoutPropertyHeader|AddProperty|SHOW_LEGEND|LAYOUT_\w+|HIDE_STEREOTYPE)$/;

export function parseC4(source: string): C4Model {
  const model: C4Model = { kind: 'C4', elements: [], boundaries: [], rels: [], unknown: [] };
  const stack: string[] = [];
  const lines = source.split('\n');
  let pending: string | null = null; // a `{` may sit on the next line
  for (const raw of lines) {
    const line = raw.replace(/%%.*$/, '').trim();
    if (!line) continue;
    if (/^C4\w+$/.test(line)) { model.kind = line; continue; }
    const title = /^title\s+(.*)$/.exec(line);
    if (title) { model.title = title[1]!.trim(); continue; }
    if (line === '{') { if (pending) stack.push(pending); pending = null; continue; }
    if (line === '}' || line === '}}') { stack.pop(); pending = null; continue; }
    pending = null;
    const m = /^(\w+)\s*\((.*)\)\s*(\{)?\s*$/.exec(line);
    if (!m) { model.unknown.push(line); continue; }
    const name = m[1]!;
    const { positional: args, named } = splitArgs(m[2]!);
    const opens = !!m[3];
    const base = name.replace(/_Ext$/, '');
    const external = name.endsWith('_Ext');
    const boundary = stack[stack.length - 1];
    if (ELEMENT[base]) {
      const [kind, shape] = ELEMENT[base]!;
      const el: C4Element = { alias: args[0] ?? `el${model.elements.length}`, label: args[1] ?? named['label'] ?? args[0] ?? '', kind, shape, external };
      const tech = kind === 'person' || kind === 'system' ? named['techn'] : (args[2] ?? named['techn']);
      const desc = kind === 'person' || kind === 'system' ? (args[2] ?? named['descr']) : (args[3] ?? named['descr']);
      if (tech) el.tech = tech;
      if (desc) el.desc = desc;
      if (boundary) el.boundary = boundary;
      model.elements.push(el);
    } else if (BOUNDARY.has(name)) {
      const b: C4Boundary = { alias: args[0] ?? `b${model.boundaries.length}`, label: args[1] ?? named['label'] ?? args[0] ?? '' };
      const type = args[2] ?? named['type'];
      if (type) b.type = type;
      if (boundary) b.parent = boundary;
      model.boundaries.push(b);
      if (opens) stack.push(b.alias); else pending = b.alias;
    } else if (/^(Bi)?Rel(_Back)?(_[UDLR]|_Up|_Down|_Left|_Right|_Neighbor)?(_Back)?$/.test(name) || name === 'RelIndex') {
      const a = name === 'RelIndex' ? args.slice(1) : args;
      const back = /_Back/.test(name);
      const rel: C4Rel = { from: back ? a[1]! : a[0]!, to: back ? a[0]! : a[1]!, bidirectional: name.startsWith('BiRel') };
      const label = a[2] ?? named['label'];
      const tech = a[3] ?? named['techn'];
      if (label) rel.label = label;
      if (tech) rel.tech = tech;
      if (rel.from && rel.to) model.rels.push(rel);
    } else if (!IGNORED.test(name)) {
      model.unknown.push(line);
    }
  }
  return model;
}

// beautiful-mermaid decodes no entity codes, and a `]` or `)` inside a label ends the node syntax,
// so conflicting characters become look-alikes that Helvetica can draw.
const esc = (s: string) => s.replace(/"/g, "'").replace(/\[/g, '‹').replace(/]/g, '›');
const escDb = (s: string) => esc(s).replace(/\(/g, '‹').replace(/\)/g, '›');

/** Wrap a description so nodes stay compact. */
function wrapText(s: string, max = 28): string[] {
  const words = s.split(/\s+/);
  const lines: string[] = [];
  let cur = '';
  for (const w of words) {
    if (cur && cur.length + 1 + w.length > max) { lines.push(cur); cur = w; }
    else cur = cur ? `${cur} ${w}` : w;
  }
  if (cur) lines.push(cur);
  return lines;
}

function nodeLabel(el: C4Element): string {
  const parts = [esc(el.label)];
  // No brackets or parentheses here: they would end the node's label syntax.
  const meta = [el.kind === 'person' ? 'person' : el.kind !== 'system' ? el.kind : '', el.tech, el.external ? 'external' : '']
    .filter(Boolean).join(' · ');
  if (meta) parts.push(`‹${meta.replace(/[[\]()"]/g, ' ')}›`);
  if (el.desc) parts.push(...wrapText(esc(el.desc)));
  return parts.join('<br/>');
}

function nodeSyntax(el: C4Element): string {
  if (el.shape === 'db') return `${el.alias}[("${escDb(nodeLabel(el))}")]`;
  if (el.shape === 'queue') return `${el.alias}[["${nodeLabel(el)}"]]`;
  return `${el.alias}["${nodeLabel(el)}"]`;
}

export interface C4Colors { bg: string; fg: string }

function hexToRgb(c: string): [number, number, number] {
  const h = c.replace('#', '');
  const f = h.length === 3 ? [...h].map(x => x + x).join('') : h;
  return [0, 2, 4].map(i => parseInt(f.slice(i, i + 2), 16) || 0) as [number, number, number];
}

/** Blend `a` towards `b` by `p` (0..1). */
function blend(a: string, b: string, p: number): string {
  const ra = hexToRgb(a);
  const rb = hexToRgb(b);
  return '#' + ra.map((v, i) => Math.round(v + (rb[i]! - v) * p).toString(16).padStart(2, '0')).join('');
}

/** Translate a C4 model into flowchart source that beautiful-mermaid can draw. */
export function c4ToFlowchart(model: C4Model, colors?: C4Colors): string {
  const out: string[] = ['graph TD'];
  const byBoundary = new Map<string | undefined, C4Element[]>();
  for (const el of model.elements) {
    const list = byBoundary.get(el.boundary) ?? [];
    list.push(el);
    byBoundary.set(el.boundary, list);
  }
  const emitBoundary = (parent: string | undefined, indent: string) => {
    for (const el of byBoundary.get(parent) ?? []) out.push(`${indent}${nodeSyntax(el)}`);
    for (const b of model.boundaries.filter(b => b.parent === parent)) {
      const label = b.type ? `${b.label} [${b.type}]` : b.label;
      out.push(`${indent}subgraph ${b.alias}["${esc(label)}"]`);
      emitBoundary(b.alias, indent + '  ');
      out.push(`${indent}end`);
    }
  };
  emitBoundary(undefined, '  ');
  for (const r of model.rels) {
    const text = [r.label, r.tech ? `[${r.tech}]` : ''].filter(Boolean).join(' ');
    const arrow = r.bidirectional ? '<-->' : '-->';
    out.push(text ? `  ${r.from} ${arrow}|${esc(text).replace(/\|/g, '/')}| ${r.to}` : `  ${r.from} ${arrow} ${r.to}`);
  }
  const externals = model.elements.filter(e => e.external).map(e => e.alias);
  if (externals.length) {
    // External elements: muted, like the greyed boxes in C4 diagrams. Uses colours when known.
    const bg = colors?.bg ?? '#0d1117';
    const fg = colors?.fg ?? '#e6edf3';
    out.push(`  classDef external fill:${blend(bg, fg, 0.06)},stroke:${blend(bg, fg, 0.35)},color:${blend(fg, bg, 0.3)}`);
    out.push(`  class ${externals.join(',')} external`);
  }
  return out.join('\n');
}
