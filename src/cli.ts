// scribe FILE.md — terminal markdown reader.
import { readFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { parseMarkdown, fenceLanguages } from './document.js';
import { Highlighter } from './highlight.js';
import { layout } from './layout/index.js';
import { Viewer } from './viewer.js';
import { watchFile, type Watcher } from './watch.js';
import type { Caps } from './term/caps.js';
import { DiagramService } from './diagram/service.js';
import { DiagramCache, cacheDir } from './diagram/cache.js';
import { loadSavedPosition, savePosition } from './nav/state.js';
import { parseArgs, USAGE, type Args } from './args.js';

function parseArgsOrExit(argv: string[]): Args {
  const r = parseArgs(argv);
  if (r.kind === 'help') { console.log(USAGE); process.exit(0); }
  if (r.kind === 'version') {
    const pkg = createRequire(import.meta.url)('../../package.json') as { version: string };
    console.log(`scribe ${pkg.version}`); process.exit(0);
  }
  if (r.kind === 'error') { console.error(`${r.message}\n\n${USAGE}`); process.exit(2); }
  return r.args;
}

async function main(): Promise<void> {
  const args = parseArgsOrExit(process.argv.slice(2));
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

  // Declared before the viewer starts: `e` and `r` can be pressed before the watcher exists.
  let watcher: Watcher | null = null;
  let shown = source;
  // `r`: re-read and parse, tell the watcher (so the same content is not reported again as
  // "updated"), and load any new fence languages. Called only on a key press, so `highlightPass`
  // below is defined by then.
  const reload = async () => {
    const next = await readFile(path, 'utf8');
    tree = parseMarkdown(next);
    shown = next;
    watcher?.prime(next);
    void highlightPass();
    return { tree, source: next };
  };
  // After the editor exits: parse what it wrote, tell the watcher (so the change is not reported a
  // second time as "updated"), and load any new fence languages. Called only on a key press, so
  // `highlightPass` below is defined by then.
  const edited = (next: string) => {
    const t = parseMarkdown(next);
    tree = t;
    shown = next;
    watcher?.prime(next);
    void highlightPass();
    return t;
  };
  const initial = args.restore ? loadSavedPosition(path) : null;
  const viewer = new Viewer(path, tree, { mouse: args.mouse, highlight: hl.highlight, reload, initial, edited, source });
  const done = viewer.run();
  mark('first paint');
  if (initial) viewer.notify(`back at line ${initial.line}, where you left off`);

  // Diagrams: images when the terminal answers the Kitty graphics query, text listings otherwise.
  // Started before the highlight pass, whose synchronous grammar compile blocks the event loop.
  let diagrams: DiagramService | null = null;
  const applyCaps = (caps: Caps) => {
    // After quit nothing new may start: a worker would keep the process alive.
    if (diagrams || viewer.isClosed) return;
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
  // Every await before `done` races it: a quit during startup (q, Ctrl-C, SIGINT, SIGTERM)
  // goes straight to the save below. The probe's timers are unref'd and stdin is paused on quit,
  // so awaiting the probe alone could let the event loop empty and Node exit without saving.
  const quit = done.then(() => null);
  if (await Promise.race([highlightPass().then(() => true), quit])) mark('highlight paint');
  const caps = await Promise.race([capsDone, quit]);

  // Live reload: a half-written file must never blank the screen, so parse failures keep the last render.
  watcher = args.watch && !viewer.isClosed
    ? watchFile(path, {
        onChange: (next) => {
          try { tree = parseMarkdown(next); } catch { return; }
          shown = next;
          viewer.update(tree, next);
          void highlightPass();
        },
        onMissing: () => viewer.notify('file missing, keeping last render'),
      })
    : null;
  watcher?.prime(shown);

  await done;
  // Save before the slower closes below, so nothing can lose the position.
  if (args.restore) savePosition(path, viewer.topPosition());
  await watcher?.close();
  await (diagrams as DiagramService | null)?.close();
  if (args.timing) {
    console.error(caps
      ? `terminal: graphics=${caps.graphics} cell=${caps.cellW}x${caps.cellH} fg=${caps.fg} bg=${caps.bg}`
      : 'terminal: quit before the capability probe finished');
  }
  printTimings();
}

main().catch(err => {
  console.error(`scribe: ${(err as Error).stack ?? err}`);
  process.exit(1);
});
