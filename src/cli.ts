// scribe FILE — terminal markdown reader; other files are shown whole as (highlighted) code.
import { readFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { parseFile, fenceLanguages } from './document.js';
import { Highlighter } from './highlight.js';
import { layout } from './layout/index.js';
import { Viewer } from './viewer.js';
import { leaveAllScreens } from './term/screen.js';
import { openSync } from 'node:fs';
import { ReadStream as TtyReadStream } from 'node:tty';
import { watchFile, type Watcher } from './watch.js';
import type { Caps } from './term/caps.js';
import { DiagramService } from './diagram/service.js';
import { DiagramCache, cacheDir } from './diagram/cache.js';
import { loadSavedPosition, savePosition } from './nav/state.js';
import { MAX_WIDTH, parseArgs, USAGE, type Args } from './args.js';
import { sanitise } from './style/text.js';

/** Print a failure and exit. File names and system messages quote the file name: no byte of it reaches the terminal raw. */
function die(message: string, code = 1): never {
  console.error(sanitise(`scribe: ${message}`));
  process.exit(code);
}

/** The package manifest, from the build (dist/src/cli.js) or from the source (src/cli.ts under tsx). */
function packageJson(): { version: string } {
  const req = createRequire(import.meta.url);
  try { return req('../../package.json') as { version: string }; } catch { return req('../package.json') as { version: string }; }
}

/**
 * The stream keys are read from. When stdin is not a terminal (`scribe f.md < /dev/null`, or
 * under xargs) the keys and the probe replies still come from the terminal, so read /dev/tty as
 * less does; without one there is nobody to read keys from.
 */
function keyInput(): NodeJS.ReadStream {
  if (process.stdin.isTTY) return process.stdin;
  try { return new TtyReadStream(openSync('/dev/tty', 'r')); }
  catch { die('stdin is not a terminal and /dev/tty cannot be opened; pipe the output instead (scribe FILE.md | less -R)', 2); }
}

function parseArgsOrExit(argv: string[]): Args {
  const r = parseArgs(argv);
  if (r.kind === 'help') { console.log(USAGE); process.exit(0); }
  if (r.kind === 'version') {
    const pkg = packageJson();
    console.log(`scribe ${pkg.version}`); process.exit(0);
  }
  if (r.kind === 'error') { console.error(`${sanitise(r.message)}\n\n${USAGE}`); process.exit(2); }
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
  catch (err) { die(`cannot read ${path}: ${(err as Error).message}`); }
  let tree = parseFile(path, source);
  mark('parse');
  const langs = () => fenceLanguages(tree).map(l => hl.resolve(l)).filter((x): x is string => !!x);

  if (!process.stdout.isTTY) {
    // A reader that stops early (`| head`) closes the pipe: end quietly, as any filter does.
    process.stdout.on('error', (err: NodeJS.ErrnoException) => { if (err.code === 'EPIPE') process.exit(0); throw err; });
    await hlInit;
    await hl.ensure(langs());
    const color = args.color ?? false;
    const columns = Number(process.env['COLUMNS']);
    const width = args.width ?? (Number.isInteger(columns) && columns > 0 ? Math.min(columns, MAX_WIDTH) : 80);
    mark('languages');
    let lines: ReturnType<typeof layout>;
    try { lines = layout(tree, { width, color, highlight: hl.highlight }); }
    catch (err) { die(`cannot lay out ${path}: ${(err as Error).message}`); }
    mark('layout');
    process.stdout.write(lines.map(l => l.text).join('\n') + '\n');
    printTimings();
    return;
  }

  // Declared before the viewer starts: `e` and `r` can be pressed before the watcher exists.
  let watcher: Watcher | null = null;
  let shown = source;
  // New contents from `r`, from the editor, or from the watcher: parse, tell the watcher (so the
  // same content is not reported again as "updated"), and load any new fence languages. The key
  // paths run only on a key press, so `highlightPass` below is defined by then.
  const adopt = (next: string) => {
    tree = parseFile(path, next);
    shown = next;
    watcher?.prime(next);
    void highlightPass();
    return tree;
  };
  const reload = async () => {
    const next = await readFile(path, 'utf8');
    return { tree: adopt(next), source: next };
  };
  const initial = args.restore ? loadSavedPosition(path) : null;
  const viewer = new Viewer(path, tree, { mouse: args.mouse, input: keyInput(), highlight: hl.highlight, reload, initial, edited: adopt, source });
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
        onReady: () => viewer.refresh(),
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
    try {
      await hlInit;
      if (await hl.ensure(langs())) {
        await new Promise(resolve => setImmediate(resolve)); // let pending input (probe replies, keys) through first
        viewer.refresh();
      }
    } catch (err) {
      viewer.notify(`syntax highlighting failed: ${(err as Error).message}`, 4000);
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
          try { viewer.update(adopt(next), next); } catch { /* keep the last render */ }
        },
        onError: (message) => viewer.notify(message, 4000),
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

/** Printed on the normal screen, or the exit hook would wipe it with the alternate one. Also for a throw inside a key handler or a timer, which bypasses `main`. */
const crash = (err: unknown) => {
  leaveAllScreens();
  die(String((err as Error).stack ?? err));
};
process.on('uncaughtException', crash);
process.on('unhandledRejection', crash);
main().catch(crash);
