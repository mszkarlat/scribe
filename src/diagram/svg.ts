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

/** `#rgb` or `#rrggbb` as components, or null for anything else (`red`, `rgb(...)`, garbage). */
export function hexToRgb(c: string): [number, number, number] | null {
  const m = /^#?([0-9a-f]{3}|[0-9a-f]{6})$/i.exec(c.trim());
  if (!m) return null;
  const h = m[1]!.length === 3 ? [...m[1]!].map(x => x + x).join('') : m[1]!;
  return [0, 2, 4].map(i => parseInt(h.slice(i, i + 2), 16)) as [number, number, number];
}

/** Blend `a` towards `b` by `p` (0..1). A colour that is not hex leaves `a` as it is. */
export function blend(a: string, b: string, p: number): string {
  const ra = hexToRgb(a);
  const rb = hexToRgb(b);
  if (!ra || !rb) return a;
  return '#' + ra.map((v, i) => Math.round(v + (rb[i]! - v) * p).toString(16).padStart(2, '0')).join('');
}

function resolve(v: string, vars: Record<string, string>): string {
  for (let guard = 0; guard < 50; guard++) {
    let i = v.lastIndexOf('var(');
    if (i >= 0) {
      const e = closeParen(v, i + 3);
      if (e < 0) break; // unclosed: not CSS we can resolve (and slicing past it would double the string)
      const [name, ...fb] = splitTop(v.slice(i + 4, e));
      const val = vars[name!] ?? fb.join(',');
      v = v.slice(0, i) + (val || 'none') + v.slice(e + 1);
      continue;
    }
    i = v.lastIndexOf('color-mix(');
    if (i >= 0) {
      const e = closeParen(v, i + 9);
      if (e < 0) break;
      const [, a, b] = splitTop(v.slice(i + 10, e));
      const m = /^(\S+)\s+([\d.]+)%$/.exec(a ?? '');
      const mixed = m && b ? blend(m[1]!, b.split(/\s+/)[0]!, 1 - Number(m[2]) / 100) : (a ?? '#888888');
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
  // Only where CSS lives: attribute values and <style> blocks. Label text may say "var(" or
  // "@import" too, and a label must never splice the markup after it.
  let out = svg.replace(/="([^"]*(?:var\(|color-mix\()[^"]*)"/g, (_, v: string) => `="${resolve(v, vars)}"`);
  out = out.replace(/<style>[\s\S]*?<\/style>/g, block => block
    .replace(/@import\s+(?:url\([^)]*\)|"[^"]*"|'[^']*')[^;]*;/g, '') // a web font: resvg cannot fetch it
    .replace(/:\s*([^;{}]*(?:var\(|color-mix\()[^;{}]*);/g, (_, v: string) => `: ${resolve(v, vars)};`));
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
