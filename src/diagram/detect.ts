// Identify the diagram type from a mermaid fence.
export type DiagramType = 'flowchart' | 'state' | 'sequence' | 'class' | 'er' | 'c4' | 'unknown';

export interface Detected { type: DiagramType; header: string; c4Kind?: string }

/** First meaningful line: skips blank lines, `%%` comments and a leading `---` config block. */
export function headerLine(source: string): string {
  const lines = source.split('\n');
  let i = 0;
  while (i < lines.length && lines[i]!.trim() === '') i++;
  if (lines[i]?.trim() === '---') {
    i++;
    while (i < lines.length && lines[i]!.trim() !== '---') i++;
    i++;
  }
  for (; i < lines.length; i++) {
    const t = lines[i]!.trim();
    if (t && !t.startsWith('%%')) return t;
  }
  return '';
}

export function detectDiagram(source: string): Detected {
  const header = headerLine(source);
  const word = header.split(/[\s:;]/)[0] ?? '';
  const c4 = /^C4(Context|Container|Component|Dynamic|Deployment)$/.exec(word);
  if (c4) return { type: 'c4', header, c4Kind: c4[1]! };
  if (/^(graph|flowchart)$/.test(word)) return { type: 'flowchart', header };
  if (/^stateDiagram(-v2)?$/.test(word)) return { type: 'state', header };
  if (word === 'sequenceDiagram') return { type: 'sequence', header };
  if (word === 'classDiagram') return { type: 'class', header };
  if (word === 'erDiagram') return { type: 'er', header };
  return { type: 'unknown', header };
}

/** Whether beautiful-mermaid can draw this type directly (C4 goes through the translator first). */
export function renderable(type: DiagramType): boolean {
  return type === 'flowchart' || type === 'state' || type === 'sequence' || type === 'class' || type === 'er' || type === 'c4';
}
