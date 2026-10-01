// beautiful-mermaid's SVG uses CSS custom properties and color-mix(); resvg understands neither.
// Resolve them to literal colours and drop the web-font import.

function closeParen(s: string, open: number): number {
  let d = 0;
  for (let i = open; i < s.length; i++) {
    if (s[i] === '(') d++;
    else if (s[i] === ')' && --d === 0) return i;
  }
  return -1;
}

function splitTop(s: string): string[] {
  const out: string[] = [];
  let d = 0;
  let cur = '';
  for (const c of s) {
    if (c === '(') d++;
    if (c === ')') d--;
    if (c === ',' && d === 0) { out.push(cur.trim()); cur = ''; } else cur += c;
  }
  out.push(cur.trim());
  return out;
}

function hex(c: string): [number, number, number] {
  c = c.trim().replace('#', '');
  if (c.length === 3) c = [...c].map(x => x + x).join('');
  return [0, 2, 4].map(i => parseInt(c.slice(i, i + 2), 16)) as [number, number, number];
}

function mix(a: string, p: number, b: string): string {
  const ha = hex(a);
  const hb = hex(b);
  return '#' + ha.map((v, i) => Math.round(v * p + hb[i]! * (1 - p)).toString(16).padStart(2, '0')).join('');
}

function resolve(v: string, vars: Record<string, string>): string {
  for (let guard = 0; guard < 50; guard++) {
    let i = v.lastIndexOf('var(');
    if (i >= 0) {
      const e = closeParen(v, i + 3);
      const [name, ...fb] = splitTop(v.slice(i + 4, e));
      const val = vars[name!] ?? fb.join(',');
      v = v.slice(0, i) + (val || 'none') + v.slice(e + 1);
      continue;
    }
    i = v.lastIndexOf('color-mix(');
    if (i >= 0) {
      const e = closeParen(v, i + 9);
      const [, a, b] = splitTop(v.slice(i + 10, e));
      const m = /^(\S+)\s+([\d.]+)%$/.exec(a ?? '');
      const mixed = m && b ? mix(m[1]!, Number(m[2]) / 100, b.split(/\s+/)[0]!) : (a ?? '#888888');
      v = v.slice(0, i) + mixed + v.slice(e + 1);
      continue;
    }
    break;
  }
  return v;
}

export function inlineSvgVariables(svg: string): string {
  const vars: Record<string, string> = {};
  const root = /<svg[^>]*style="([^"]*)"/.exec(svg)?.[1] ?? '';
  for (const d of root.split(';')) {
    const m = /^\s*(--[\w-]+)\s*:\s*(.+)$/.exec(d);
    if (m) vars[m[1]!] = m[2]!.trim();
  }
  const style = /<style>([\s\S]*?)<\/style>/.exec(svg)?.[1] ?? '';
  for (const m of style.matchAll(/(--[\w-]+)\s*:\s*([^;]+);/g)) vars[m[1]!] = resolve(m[2]!.trim(), vars);
  let out = svg.replace(/@import[^;]+;/g, '');
  out = out.replace(/="([^"]*(?:var\(|color-mix\()[^"]*)"/g, (_, v: string) => `="${resolve(v, vars)}"`);
  out = out.replace(/:\s*([^;{}]*(?:var\(|color-mix\()[^;{}]*);/g, (_, v: string) => `: ${resolve(v, vars)};`);
  return out;
}

/** Extend the viewBox downwards so its aspect ratio equals `aspect` (width / height). */
export function fitViewBoxAspect(svg: string, aspect: number): string {
  const size = svgSize(svg);
  const wantedH = size.width / aspect;
  if (wantedH <= size.height + 0.01) return svg;
  const vb = /viewBox="([^"]*)"/.exec(svg);
  if (!vb) return svg;
  const [x, y] = vb[1]!.split(/\s+/).map(Number);
  let out = svg.replace(vb[0], `viewBox="${x ?? 0} ${y ?? 0} ${size.width} ${wantedH}"`);
  out = out.replace(/(<svg[^>]*\s)height="[^"]*"/, `$1height="${wantedH}"`);
  return out;
}

/** Natural size of the SVG in CSS px, from its viewBox. */
export function svgSize(svg: string): { width: number; height: number } {
  const vb = /viewBox="([^"]*)"/.exec(svg)?.[1]?.split(/\s+/).map(Number);
  if (vb && vb.length === 4 && vb[2]! > 0 && vb[3]! > 0) return { width: vb[2]!, height: vb[3]! };
  const w = Number(/\swidth="([\d.]+)"/.exec(svg)?.[1] ?? 0);
  const h = Number(/\sheight="([\d.]+)"/.exec(svg)?.[1] ?? 0);
  return { width: w || 800, height: h || 600 };
}
