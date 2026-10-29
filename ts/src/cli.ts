// scribe FILE — terminal markdown reader; other files are shown whole as (highlighted) code.
// scribe DIR (or no argument) — browse a folder: an explorer on the left, the file on the right.
// cat FILE | scribe (or scribe -) — markdown read from stdin, not watched.
import { readFile, stat } from 'node:fs/promises';
import { resolve as resolvePath } from 'node:path';
import type { Root } from 'mdast';
import { createRequire } from 'node:module';
import { parseFile, parseMarkdown, fenceLanguages } from './document.js';
import { Highlighter } from './highlight.js';
import { layout } from './layout/index.js';
import { Viewer } from './viewer.js';
import { leaveAllScreens } from './term/screen.js';
import { fstatSync, openSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { ReadStream as TtyReadStream } from 'node:tty';
import { watchFile, type Watcher } from './watch.js';
import type { Caps } from './term/caps.js';
import { DiagramService } from './diagram/service.js';
import { DiagramCache, cacheDir } from './diagram/cache.js';
import { loadSavedPosition, savePosition } from './nav/state.js';
import { MAX_WIDTH, parseArgs, USAGE, type Args } from './args.js';
import { sanitise } from './style/text.js';
import { Explorer } from './explorer/pane.js';
import { fromSource, loadFile, notice, type Loaded } from './explorer/load.js';
import { headSource } from './explorer/status.js';
import { readRegular } from './readfile.js';
import { configPath, createConfigFile, loadConfig, type Config } from './config.js';
import { editorCommand } from './nav/editor.js';
import { gatherFacts, healthChecks, healthExitCode, healthReport } from './health.js';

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

function parseArgsOrExit(argv: string[]): Args | 'health' {
  const r = parseArgs(argv);
  if (r.kind === 'help') { console.log(USAGE); process.exit(0); }
  if (r.kind === 'version') {
    const pkg = packageJson();
    console.log(`scribe ${pkg.version}`); process.exit(0);
  }
  if (r.kind === 'error') { console.error(`${sanitise(r.message)}\n\n${USAGE}`); process.exit(2); }
  if (r.kind === 'config') editConfig();
  if (r.kind === 'health') return 'health';
  return r.args;
}

/**
 * `scribe --config`: open the config file in the editor, writing the commented defaults first when
 * there is none, then exit with the editor's status. The config is not loaded: a broken one can be fixed.
 */
function editConfig(): never {
  const path = configPath(process.env);
  if (createConfigFile(path)) console.error(`wrote ${path}`);
  const cmd = editorCommand(process.env, path, 1);
  const run = spawnSync(cmd.file, cmd.argv, { stdio: 'inherit' });
  if (run.error) die(`could not start editor "${cmd.name}": ${run.error.message}`);
  if (run.status === 127) die(`editor not found: "${cmd.editor}" (set $VISUAL or $EDITOR)`);
  process.exit(run.status ?? 1);
}

/**
 * Something is piped in (`cat f | scribe`) or redirected from a file (`scribe < f.md`). A terminal,
 * /dev/null, or a socket a launcher left open (an editor's `:!scribe`, a task runner) is not: reading
 * one would show nothing, or wait for an end that never comes.
 */
function stdinHasInput(): boolean {
  let s: ReturnType<typeof fstatSync>;
  try { s = fstatSync(0); }
  catch (err) {
    if ((err as NodeJS.ErrnoException).code === 'EBADF') return false; // stdin closed
    throw err;
  }
  return s.isFIFO() || s.isFile();
}

/** All of stdin, once it ends. Keys are then read from /dev/tty (see `keyInput`). */
async function readStdin(): Promise<string> {
  const chunks: Buffer[] = [];
  for await (const chunk of process.stdin) chunks.push(chunk as Buffer);
  return Buffer.concat(chunks).toString('utf8');
}

/** The config file, or exit with status 2 naming what is wrong in it: a broken config is never ignored. */
function loadConfigOrExit(): Config {
  try { return loadConfig(configPath(process.env)); }
  catch (err) { die((err as Error).message, 2); }
}

/** `scribe --health`: print each check, then exit 1 when scribe cannot run, else 0. */
async function health(): Promise<never> {
  const checks = healthChecks(await gatherFacts(process.env));
  console.log(`scribe ${packageJson().version}\n${healthReport(checks, process.stdout.isTTY)}`);
  process.exit(healthExitCode(checks));
}

async function main(): Promise<void> {
  const parsed = parseArgsOrExit(process.argv.slice(2));
  if (parsed === 'health') return health();
  const config = loadConfigOrExit();
  // A flag can only turn a preference off; the config file can turn it off for every run.
  const args: Args = {
    ...parsed,
    mouse: parsed.mouse && config.mouse,
    watch: parsed.watch && config.watch,
    restore: parsed.restore && config.restore,
    images: parsed.images && config.images,
  };
  if (args.stdin && process.stdin.isTTY) die('- reads stdin, but stdin is a terminal: pipe something in (cat FILE.md | scribe)', 2);
  // `-`, or no argument with something piped in, reads stdin.
  const fromStdin = args.stdin || (!args.file && !process.stdin.isTTY && stdinHasInput());
  // No argument in a terminal browses the working folder; otherwise there is nothing to show.
  if (!args.file && !fromStdin && !(process.stdin.isTTY && process.stdout.isTTY)) { console.error(USAGE); process.exit(2); }
  const target = args.file ?? '.';
  /** What error messages call the document. */
  const docName = fromStdin ? 'stdin' : target;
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
  let folder = false;
  if (!fromStdin) {
    try { folder = (await stat(target)).isDirectory(); } catch { /* reported by the read below */ }
  }
  if (args.diff && !folder) die(`--diff needs a folder (it lists the files changed against git): ${docName} is not one`, 2);
  if (folder && !process.stdout.isTTY) die(`${target} is a folder: browsing a folder needs a terminal (give a file to print it)`, 2);

  // The file shown: in browse mode it changes as the explorer's cursor moves.
  let cur: { path: string | null } & Loaded;
  let explorer: Explorer | undefined;
  if (folder) {
    explorer = new Explorer(resolvePath(target), { icons: config.icons });
    const first = explorer.initialFile();
    if (first) explorer.select(first);
    cur = first ? { path: first, ...await loadFile(first) }
      : { path: null, ...notice(explorer.rows.length ? 'pick a file in the explorer' : 'this folder is empty') };
  } else if (fromStdin) {
    let source: string;
    try { source = await readStdin(); }
    catch (err) { die(`cannot read stdin: ${(err as Error).message}`); }
    // No name to go by: stdin is markdown.
    cur = { path: null, tree: parseMarkdown(source), source, text: true };
  } else {
    let source: string;
    try { source = await readFile(target, 'utf8'); }
    catch (err) { die(`cannot read ${target}: ${(err as Error).message}`); }
    cur = { path: target, tree: parseFile(target, source), source, text: true };
  }
  mark('parse');
  const langsOf = (tree: Root) => fenceLanguages(tree).map(l => hl.resolve(l)).filter((x): x is string => !!x);

  if (!process.stdout.isTTY) {
    // A reader that stops early (`| head`) closes the pipe: end quietly, as any filter does.
    process.stdout.on('error', (err: NodeJS.ErrnoException) => { if (err.code === 'EPIPE') process.exit(0); throw err; });
    await hlInit;
    await hl.ensure(langsOf(cur.tree));
    const color = args.color ?? false;
    const columns = Number(process.env['COLUMNS']);
    // --width is taken as given; otherwise the terminal's width, capped by the config's max-width.
    const available = Number.isInteger(columns) && columns > 0 ? Math.min(columns, MAX_WIDTH) : 80;
    const width = args.width ?? Math.min(available, config.maxWidth ?? Infinity);
    mark('languages');
    let lines: ReturnType<typeof layout>;
    try { lines = layout(cur.tree, { width, color, highlight: hl.highlight }); }
    catch (err) { die(`cannot lay out ${docName}: ${(err as Error).message}`); }
    mark('layout');
    process.stdout.write(lines.map(l => l.text).join('\n') + '\n');
    printTimings();
    return;
  }

  // Declared before the viewer starts: `e` and `r` can be pressed before the watcher exists.
  let watcher: Watcher | null = null;
  let closing: Promise<void> | null = null;
  // New contents of the file shown, from `r`, from the editor, or from the watcher: parse, tell the
  // watcher (so the same content is not reported again as "updated"), and load any new fence
  // languages. The key paths run only on a key press, so `highlightPass` below is defined by then.
  const adopt = (next: string) => {
    if (cur.path === null) throw new Error('no file open');
    cur = { ...cur, tree: parseFile(cur.path, next), source: next, text: true };
    watcher?.prime(next);
    void highlightPass();
    return cur.tree;
  };
  const reload = async () => {
    const path = cur.path;
    if (path === null) throw new Error('no file open');
    // A notice (a large file, say) is loaded afresh, without the size limit.
    if (!cur.text) { await show(path, { maxBytes: Infinity, again: true }); return null; }
    // Browse mode can show any path: one that is no longer a regular file is shown afresh as a notice.
    const r = explorer ? await readRegular(path) : { kind: 'text' as const, source: await readFile(path, 'utf8') };
    if (cur.path !== path) return null; // another file was opened meanwhile
    if (r.kind !== 'text') { await show(path, { again: true }); return null; }
    const next = r.source;
    return { tree: adopt(next), source: next };
  };
  const initial = args.restore && cur.text && cur.path ? loadSavedPosition(cur.path) : null;
  /** Where the file shown was opened: a position is written only if it moved from there. */
  let openedAt = initial;
  const savePositionNow = () => {
    if (!args.restore || cur.path === null || !cur.text) return;
    const pos = viewer.topPosition();
    if (explorer && pos === null && openedAt === null) return; // browsing past a file writes nothing
    savePosition(cur.path, pos);
  };

  // Browse mode: the explorer's cursor landed on a file. Loads are not serialised, so only the
  // newest may show (a slow read landing last would show a file the cursor already left).
  let loadGen = 0;
  let watchTimer: NodeJS.Timeout | null = null;
  // A file deleted in the work tree, listed by `d` / `D`: shown as HEAD has it, read-only (not
  // watched, no position remembered).
  const loadFromDiskOrHead = async (path: string, maxBytes?: number): Promise<Loaded> => {
    const change = explorer?.changeOf(path);
    if (!explorer || change?.kind !== 'D' || change.headPath === undefined) return loadFile(path, maxBytes);
    try {
      const source = await headSource(explorer.tree.root, change.headPath);
      return { ...fromSource(path, source, Buffer.byteLength(source)), text: false };
    } catch (err) {
      return notice(`deleted, and cannot be read from HEAD: ${(err as Error).message}`);
    }
  };
  const show = async (path: string, opts: { maxBytes?: number; again?: boolean } = {}) => {
    // Bumped first: asking for the file already shown cancels a load of another one in flight.
    const mine = ++loadGen;
    if (path === cur.path && !opts.again) return;
    const next = await loadFromDiskOrHead(path, opts.maxBytes);
    try { await hlInit; await hl.ensure(langsOf(next.tree)); } catch { /* shown plain; the pass below reports it */ }
    if (mine !== loadGen || viewer.isClosed) return;
    const at = args.restore && next.text ? loadSavedPosition(path) : null;
    savePositionNow();
    if (!viewer.open(path, next.tree, next.source, at, next.text)) return;
    cur = { path, ...next };
    openedAt = at;
    stopWatching();
    // Moving through a folder opens many files a second: watch only the one the cursor stops on.
    if (cur.text) { watchTimer = setTimeout(startWatching, 250); watchTimer.unref(); }
    if (at) viewer.notify(`back at line ${at.line}, where you left off`);
    if (explorer?.changeOf(path)?.kind === 'D') viewer.notify('deleted in the work tree: shown as of the last commit', 4000);
  };

  // Languages a view needs beyond the document's fences (markdown shown as source in d).
  const loadLanguages = async (ids: string[]) => {
    try {
      await hlInit;
      const resolved = ids.map(l => hl.resolve(l)).filter((x): x is string => !!x);
      if (await hl.ensure(resolved)) viewer.refresh();
    } catch (err) {
      viewer.notify(`syntax highlighting failed: ${(err as Error).message}`, 4000);
    }
  };
  const viewer = new Viewer(cur.path, cur.tree, {
    mouse: args.mouse, input: keyInput, highlight: hl.highlight, initial, source: cur.source,
    ...(fromStdin ? {} : { reload }),
    // Back from the editor on a notice (a binary, a large file): load it afresh, as it is now.
    edited: next => {
      if (cur.text || cur.path === null) return adopt(next);
      void show(cur.path, { maxBytes: Infinity, again: true });
      return null;
    },
    explorer, select: path => void show(path),
    wrap: config.wrap, maxWidth: config.maxWidth, explorerWidth: config.explorerWidth, keys: config.keys,
    languages: ids => void loadLanguages(ids),
  });
  const done = viewer.run();
  mark('first paint');
  if (args.diff) void viewer.startInDiff();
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
      if (await hl.ensure(langsOf(cur.tree))) {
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

  // Live reload: a half-written file must never blank the screen, so parse failures keep the last
  // render. Each watcher reports only while it is the current one: a read it started before
  // another file was opened must not put the old file's text on screen.
  function startWatching(): void {
    if (!args.watch || viewer.isClosed || watcher || cur.path === null || !cur.text) return;
    const w: Watcher = watchFile(cur.path, {
      onChange: (next) => {
        if (watcher !== w) return;
        try { viewer.update(adopt(next), next); } catch { /* keep the last render */ }
      },
      onError: (message) => { if (watcher === w) viewer.notify(message, 4000); },
    });
    watcher = w;
    w.prime(cur.source);
  }
  function stopWatching(): void {
    if (watchTimer) { clearTimeout(watchTimer); watchTimer = null; }
    const w = watcher;
    watcher = null;
    if (w) closing = Promise.all([closing, w.close()]).then(() => undefined);
  }
  startWatching();

  await done;
  explorer?.stopListing();
  // Save before the slower closes below, so nothing can lose the position.
  savePositionNow();
  stopWatching();
  await closing;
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
