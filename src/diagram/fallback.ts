// Structured text listings for diagrams: always correct, never tangled box art.
import { parseMermaid } from 'beautiful-mermaid';
import { seg, type Segment, PLAIN } from '../style/text.js';
import { theme } from '../style/theme.js';
import { detectDiagram, type Detected } from './detect.js';
import { parseC4, type C4Model } from './c4.js';

const head = (s: string): Segment => seg(s, { bold: true });
const dim = (s: string): Segment => seg(s, theme.url);
const arrow = (): Segment => seg(' → ', theme.codeContinuation);

export interface Listing { title: string; lines: Segment[][] }

/** A listing for the diagram, or null when the type has no listing (show the source instead). */
export function diagramListing(source: string, detected: Detected = detectDiagram(source)): Listing | null {
  try {
    switch (detected.type) {
      case 'state': return { title: 'state diagram', lines: stateListing(source) };
      case 'flowchart': return { title: 'flowchart', lines: flowchartListing(source) };
      case 'c4': return { title: `${detected.c4Kind ?? 'C4'} diagram`, lines: c4Listing(parseC4(source)) };
      case 'sequence': return { title: 'sequence diagram', lines: sequenceListing(source) };
      default: return null;
    }
  } catch {
    return null;
  }
}

const stateName = (id: string) => (/^_(start|end)\d*$/.test(id) ? '[*]' : id);

function stateListing(source: string): Segment[][] {
  const g = parseMermaid(source);
  const out: Segment[][] = [];
  const bySource = new Map<string, typeof g.edges>();
  for (const e of g.edges) {
    const list = bySource.get(e.source) ?? [];
    list.push(e);
    bySource.set(e.source, list);
  }
  const order = [...g.nodes.keys()].filter(id => bySource.has(id));
  for (const id of bySource.keys()) if (!order.includes(id)) order.push(id);
  const targetW = Math.max(0, ...g.edges.map(e => stateName(e.target).length));
  order.forEach((id, i) => {
    if (i > 0) out.push([]);
    const node = g.nodes.get(id);
    out.push([head(stateName(id)), ...(node && node.label !== id && !/^_(start|end)\d*$/.test(id) ? [dim(`  ${node.label}`)] : [])]);
    for (const e of bySource.get(id)!) {
      out.push([seg('  ', PLAIN), arrow(), seg(stateName(e.target).padEnd(targetW), PLAIN), ...(e.label ? [dim(`  ${e.label}`)] : [])]);
    }
  });
  const isolated = [...g.nodes.values()].filter(n => !bySource.has(n.id) && !g.edges.some(e => e.target === n.id));
  if (isolated.length) { out.push([]); out.push([head('States without transitions')]); for (const n of isolated) out.push([seg(`  ${n.label}`, PLAIN)]); }
  return out;
}

function flowchartListing(source: string): Segment[][] {
  const g = parseMermaid(source);
  const out: Segment[][] = [];
  const inSubgraph = new Set<string>();
  const emitSubgraph = (sg: (typeof g.subgraphs)[number], indent: string) => {
    out.push([seg(indent, PLAIN), head(sg.label || sg.id)]);
    for (const id of sg.nodeIds) { inSubgraph.add(id); const n = g.nodes.get(id); out.push([seg(`${indent}  ${id}`, PLAIN), ...(n && n.label !== id ? [dim(`  ${n.label}`)] : [])]); }
    for (const child of sg.children) emitSubgraph(child, indent + '  ');
  };
  for (const sg of g.subgraphs) { emitSubgraph(sg, ''); out.push([]); }
  const rest = [...g.nodes.values()].filter(n => !inSubgraph.has(n.id));
  if (rest.length) {
    out.push([head('Nodes')]);
    for (const n of rest) out.push([seg(`  ${n.id}`, PLAIN), ...(n.label !== n.id ? [dim(`  ${n.label}`)] : [])]);
    out.push([]);
  }
  out.push([head('Edges')]);
  const w = Math.max(0, ...g.edges.map(e => e.source.length));
  for (const e of g.edges) out.push([seg(`  ${e.source.padEnd(w)}`, PLAIN), arrow(), seg(e.target, PLAIN), ...(e.label ? [dim(`  ${e.label}`)] : [])]);
  return out;
}

function c4Listing(model: C4Model): Segment[][] {
  const out: Segment[][] = [];
  if (model.title) { out.push([head(model.title)]); out.push([]); }
  const kindLabel = (el: C4Model['elements'][number]) => [el.kind, el.shape !== 'box' ? el.shape : '', el.external ? 'external' : ''].filter(Boolean).join(', ');
  const emit = (boundary: string | undefined, indent: string) => {
    for (const el of model.elements.filter(e => e.boundary === boundary)) {
      out.push([seg(indent, PLAIN), seg(el.label, { bold: true }), dim(`  (${kindLabel(el)}${el.tech ? `, ${el.tech}` : ''})`)]);
      if (el.desc) out.push([seg(`${indent}  ${el.desc}`, PLAIN)]);
    }
    for (const b of model.boundaries.filter(b => b.parent === boundary)) {
      out.push([seg(indent, PLAIN), head(b.label), dim(b.type ? `  [${b.type}]` : '  [boundary]')]);
      emit(b.alias, indent + '  ');
    }
  };
  emit(undefined, '');
  if (model.rels.length) {
    out.push([]);
    out.push([head('Relationships')]);
    const name = (alias: string) => model.elements.find(e => e.alias === alias)?.label ?? alias;
    const w = Math.max(0, ...model.rels.map(r => name(r.from).length));
    for (const r of model.rels) {
      const text = [r.label, r.tech ? `[${r.tech}]` : ''].filter(Boolean).join(' ');
      out.push([seg(`  ${name(r.from).padEnd(w)}`, PLAIN), seg(r.bidirectional ? ' ↔ ' : ' → ', theme.codeContinuation), seg(name(r.to), PLAIN), ...(text ? [dim(`  ${text}`)] : [])]);
    }
  }
  if (model.unknown.length) {
    out.push([]);
    out.push([head('Not understood')]);
    for (const u of model.unknown) out.push([dim(`  ${u}`)]);
  }
  return out;
}

// An actor is words separated by single runs of spaces: `[\w"' ]+?` followed by `\s*` could both
// take the spaces, and a long line with no arrow then backtracked quadratically (seconds per re-layout).
// The arrow head is one token for the same reason: `[>x)]+` overlapped the `x` of the next actor.
const ACTOR = `[\\w"']+(?: +[\\w"']+)*`;
const MESSAGE = new RegExp(`^\\s*(${ACTOR})\\s*(-{1,2}(?:>>|[>x)]))\\s*([+-]?)\\s*(${ACTOR})\\s*:\\s*(.*)$`);

function sequenceListing(source: string): Segment[][] {
  const out: Segment[][] = [];
  const participants: string[] = [];
  const messages: Segment[][] = [];
  for (const raw of source.split('\n')) {
    const line = raw.replace(/%%.*$/, '').trim();
    const p = /^(participant|actor)\s+(\w+)(?:\s+as\s+(.*))?$/.exec(line);
    if (p) { participants.push(p[3] ? `${p[2]}  (${p[3]})` : p[2]!); continue; }
    const m = MESSAGE.exec(line);
    if (m) {
      const dotted = m[2]!.startsWith('--');
      messages.push([seg(`  ${m[1]!.trim()}`, PLAIN), seg(dotted ? ' ⇢ ' : ' → ', theme.codeContinuation), seg(m[4]!.trim(), PLAIN), dim(`  ${m[5]!.trim()}`)]);
      continue;
    }
    const block = /^(loop|alt|else|opt|par|and|critical|break|rect|end|note\b.*|Note\b.*)/.exec(line);
    if (block) messages.push([dim(`  ${line}`)]);
  }
  if (participants.length) { out.push([head('Participants')]); for (const p of participants) out.push([seg(`  ${p}`, PLAIN)]); out.push([]); }
  out.push([head('Messages')]);
  out.push(...messages);
  return out;
}
