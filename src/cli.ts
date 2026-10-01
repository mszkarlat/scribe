// scribe FILE.md — terminal markdown reader.
import { readFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { parseMarkdown, fenceLanguages } from './document.js';
import { Highlighter } from './highlight.js';
import { layout } from './layout/index.js';
import { Viewer } from './viewer.js';
import { watchFile } from './watch.js';
import type { Caps } from './term/caps.js';
import { DiagramService } from './diagram/service.js';
import { DiagramCache, cacheDir } from './diagram/cache.js';
import { loadPosition, savePosition } from './nav/state.js';

const USAGE = `usage: scribe [options] FILE.md

  --width N      wrap width when output is not a terminal (default: $COLUMNS or 80)
  --no-mouse     leave the mouse to the terminal (its own selection; no wheel scrolling)
  --no-watch     do not reload when the file changes on disk
  --no-restore   do not reopen at, or remember, the last position in this file
  --no-images    show mermaid diagrams as text listings instead of images
  --no-cache     do not read or write the diagram cache in ~/.cache/scribe
  --color        keep ANSI colour when piping
  --no-color     strip colour (also honours $NO_COLOR)
  --timing       print startup timings to stderr on exit
  -v, --version  print the version
  -h, --help     show this help

keys: j/k scroll, d/u half page, space/b page, g/G top/bottom, / search, n/N next/previous match,
      o outline, [/] previous/next heading, f follow a link, w no-wrap, h/l scroll sideways,
      F follow mode, r reload, ? help, q quit; drag with the mouse to select and copy

position: remembered per file in $XDG_STATE_HOME/scribe/ (default ~/.local/state/scribe/)
clipboard: OSC 52, plus pbcopy / wl-copy / xclip; SCRIBE_CLIPBOARD=osc52 uses OSC 52 only`;

interface Args {
  file: string | null;
  width: number | null;
  mouse: boolean;
  watch: boolean;
  restore: boolean;
  images: boolean;
  cache: boolean;
  color: boolean | null;
  timing: boolean;
}

function parseArgs(argv: string[]): Args {
  const a: Args = { file: null, width: null, mouse: true, watch: true, restore: true, images: true, cache: true, color: null, timing: false };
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
    if (arg === '--no-watch') { a.watch = false; continue; }
    if (arg === '--no-restore') { a.restore = false; continue; }
    if (arg === '--no-images') { a.images = false; continue; }
    if (arg === '--no-cache') { a.cache = false; continue; }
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
  const initialLine = args.restore ? loadPosition(path) : null;
  const viewer = new Viewer(path, tree, { mouse: args.mouse, highlight: hl.highlight, reload, initialLine });
  const done = viewer.run();
  mark('first paint');
  if (initialLine) viewer.notify(`back at line ${initialLine}, where you left off`);

  // Diagrams: images when the terminal answers the Kitty graphics query, text listings otherwise.
  // Started before the highlight pass, whose synchronous grammar compile blocks the event loop.
  let diagrams: DiagramService | null = null;
  const applyCaps = (caps: Caps) => {
    if (diagrams) return;
    if (args.images && caps.graphics) {
      diagrams = new DiagramService({
        cellW: caps.cellW,
        cellH: caps.cellH,
        colors: { bg: caps.bg ?? '#0d1117', fg: caps.fg ?? '#e6edf3' },
        onReady: () => { viewer.relayout(); viewer.paint(); },
        cache: new DiagramCache(cacheDir(), args.cache),
      });
      viewer.setDiagrams(diagrams, 'source');
    } else {
      viewer.setDiagrams(null, 'listing');
    }
  };
  viewer.onLateCaps(applyCaps);
  const capsDone = viewer.caps.then(caps => { mark('caps probe'); applyCaps(caps); return caps; });

  // Highlight languages the document uses; re-paint if anything new was loaded.
  const highlightPass = async () => {
    await hlInit;
    if (await hl.ensure(langs())) {
      await new Promise(resolve => setImmediate(resolve)); // let pending input (probe replies, keys) through first
      viewer.relayout();
      viewer.paint();
    }
  };
  await highlightPass();
  mark('highlight paint');
  const caps = await capsDone;

  // Live reload: a half-written file must never blank the screen, so parse failures keep the last render.
  const watcher = args.watch
    ? watchFile(path, {
        onChange: (next) => {
          try { tree = parseMarkdown(next); } catch { return; }
          viewer.update(tree);
          void highlightPass();
        },
        onMissing: () => viewer.notify('file missing, keeping last render'),
      })
    : null;
  watcher?.prime(source);

  await done;
  // Save before the slower closes below, so nothing can lose the position.
  if (args.restore) savePosition(path, viewer.topSourceLine());
  await watcher?.close();
  await (diagrams as DiagramService | null)?.close();
  if (args.timing) console.error(`terminal: graphics=${caps.graphics} cell=${caps.cellW}x${caps.cellH} fg=${caps.fg} bg=${caps.bg}`);
  printTimings();
}

main().catch(err => {
  console.error(`scribe: ${(err as Error).stack ?? err}`);
  process.exit(1);
});
