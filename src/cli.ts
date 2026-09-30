// scribe FILE.md — terminal markdown reader.
import { readFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { parseMarkdown, fenceLanguages } from './document.js';
import { Highlighter } from './highlight.js';
import { layout } from './layout/index.js';
import { Viewer } from './viewer.js';

const USAGE = `usage: scribe [options] FILE.md

  --width N      wrap width when output is not a terminal (default: $COLUMNS or 80)
  --no-mouse     do not enable mouse wheel scrolling
  --color        keep ANSI colour when piping
  --no-color     strip colour (also honours $NO_COLOR)
  --timing       print startup timings to stderr on exit
  -v, --version  print the version
  -h, --help     show this help

keys: j/k scroll, d/u half page, space/b page, g/G top/bottom, r reload, ? help, q quit`;

interface Args {
  file: string | null;
  width: number | null;
  mouse: boolean;
  color: boolean | null;
  timing: boolean;
}

function parseArgs(argv: string[]): Args {
  const a: Args = { file: null, width: null, mouse: true, color: null, timing: false };
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i]!;
    if (arg === '-h' || arg === '--help') { console.log(USAGE); process.exit(0); }
    if (arg === '-v' || arg === '--version') {
      const pkg = createRequire(import.meta.url)('../../package.json') as { version: string };
      console.log(`scribe ${pkg.version}`); process.exit(0);
    }
    if (arg === '--width') { a.width = Number(argv[++i]); continue; }
    if (arg.startsWith('--width=')) { a.width = Number(arg.slice(8)); continue; }
    if (arg === '--no-mouse') { a.mouse = false; continue; }
    if (arg === '--color') { a.color = true; continue; }
    if (arg === '--no-color') { a.color = false; continue; }
    if (arg === '--timing') { a.timing = true; continue; }
    if (arg.startsWith('-') && arg !== '-') { console.error(`unknown option: ${arg}\n\n${USAGE}`); process.exit(2); }
    a.file = arg;
  }
  return a;
}

async function main(): Promise<void> {
  const args = parseArgs(process.argv.slice(2));
  if (!args.file) { console.error(USAGE); process.exit(2); }
  const path = args.file;
  const times: [string, number][] = [];
  const mark = (label: string) => times.push([label, performance.now()]);
  mark('modules loaded');
  const printTimings = () => {
    if (!args.timing) return;
    let prev = 0;
    for (const [label, t] of times) { console.error(`${label.padEnd(16)} ${t.toFixed(0).padStart(5)} ms  (+${(t - prev).toFixed(0)})`); prev = t; }
  };

  const hl = new Highlighter();
  const hlInit = hl.init();
  let source: string;
  try { source = await readFile(path, 'utf8'); }
  catch (err) { console.error(`scribe: cannot read ${path}: ${(err as Error).message}`); process.exit(1); }
  let tree = parseMarkdown(source);
  mark('parse');
  const langs = () => fenceLanguages(tree).map(l => hl.resolve(l)).filter((x): x is string => !!x);

  if (!process.stdout.isTTY) {
    await hlInit;
    await hl.ensure(langs());
    const color = args.color ?? false;
    const width = args.width ?? (Number(process.env['COLUMNS']) || 80);
    mark('languages');
    const lines = layout(tree, { width, color, highlight: hl.highlight });
    mark('layout');
    process.stdout.write(lines.map(l => l.text).join('\n') + '\n');
    printTimings();
    return;
  }

  const reload = async () => { tree = parseMarkdown(await readFile(path, 'utf8')); return tree; };
  const viewer = new Viewer(path, tree, { mouse: args.mouse, highlight: hl.highlight, reload });
  const done = viewer.run();
  mark('first paint');

  // Second paint once the document's languages are loaded (highlighting lands after first paint).
  await hlInit;
  const loaded = await hl.ensure(langs());
  if (loaded) { viewer.relayout(); viewer.paint(); }
  mark('highlight paint');

  await done;
  printTimings();
}

main().catch(err => {
  console.error(`scribe: ${(err as Error).stack ?? err}`);
  process.exit(1);
});
