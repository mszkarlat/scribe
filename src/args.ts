// Command-line arguments: parsed into a result, never exiting, so the rules have unit tests.
export const USAGE = `usage: scribe [options] FILE
       scribe [options] [FOLDER]
       cat FILE | scribe [options] [-]

  FOLDER (or no argument: the working folder) is browsed: an explorer on the left lists every
  file and folder, and the file under its cursor is shown on the right as it moves

  FILE ending in .md (or .markdown) is rendered as markdown. Any other file is shown whole as code,
  highlighted in the language its extension names (.py, .ts, .json, .yml, .sh ...); Dockerfile,
  Makefile and startup files such as .bashrc by name; shell for a shell #! line; plain text otherwise

  - (or no argument with something piped in) reads markdown from stdin; it is not watched

  --diff         start a folder in d: the files changed against git's HEAD, each with its changes marked
  --width N      wrap width when output is not a terminal (default: $COLUMNS or 80)
  --no-mouse     leave the mouse to the terminal (its own selection; no wheel scrolling)
  --no-watch     do not reload when the file changes on disk
  --no-restore   do not reopen at, or remember, the last position in this file
  --no-images    show mermaid diagrams as text listings instead of images
  --no-cache     do not read or write the diagram cache ($XDG_CACHE_HOME/scribe, default ~/.cache/scribe)
  --color        keep ANSI colour when piping
  --no-color     strip colour when piping (the default)
  --timing       print startup timings to stderr on exit
  --health       check what scribe uses (git, editor, clipboard, the terminal's images and colours, icons)
  --config       open the config file in $VISUAL / $EDITOR (written first, all defaults, when there is none)
  --             end of options (for a file name that starts with -)
  -v, --version  print the version
  -h, --help     show this help

keys: j/k scroll, d/u or J/K half page, space/b page, g/G top/bottom, / search, n/N next/previous match,
      o outline, [/] previous/next heading, f follow a link, w no-wrap, h/l scroll sideways,
      F follow mode, z jump-to-change mode, c copy the whole file, { / } previous/next change, e edit in $VISUAL /
      $EDITOR (default vi) at the line being read, r reload, ? help, q quit; drag with the mouse
      to select and copy. Lines changed on disk are marked in the left margin until Esc
explorer (browsing a folder): Tab moves the keys between it and the file, t hides or shows it;
      in it j/k move (showing each file), →/Enter/space open a folder (Enter or space again closes it), ← closes it or goes up,
      l picks a folder to browse (cd), h browses the folder above (cd ..), r reads
      the folders again, / n N search names in open folders; o or p finds a file anywhere in the folder

config: $XDG_CONFIG_HOME/scribe/config.toml (default ~/.config/scribe/config.toml; scribe --config
      opens it): mouse, images, watch, restore, wrap, icons (true or false), max-width = N columns,
      and [keys] remaps (x = "q")
position: remembered per file in $XDG_STATE_HOME/scribe/ (default ~/.local/state/scribe/)
clipboard: OSC 52, plus pbcopy / wl-copy / xclip; SCRIBE_CLIPBOARD=osc52 uses OSC 52 only`;

export interface Args {
  file: string | null;
  /** Read the document from stdin (`-`, or no file with stdin piped in: the caller decides that). */
  stdin: boolean;
  width: number | null;
  mouse: boolean;
  watch: boolean;
  restore: boolean;
  images: boolean;
  cache: boolean;
  color: boolean | null;
  timing: boolean;
  /** `--diff`: open the folder in `d` (changed files, marked against HEAD). Only for a folder: the caller checks. */
  diff: boolean;
}

export type Parsed =
  | { kind: 'run'; args: Args }
  | { kind: 'help' }
  | { kind: 'version' }
  /** `--config`: open the config file in the editor. */
  | { kind: 'config' }
  /** `--health`: check what scribe needs and uses, and print it. */
  | { kind: 'health' }
  /** A usage error: print `message` to stderr and exit with status 2. */
  | { kind: 'error'; message: string };

/** The widest layout accepted: past this a rule or a frame row is pure padding, and 10 M columns took 20 s and 800 MB. */
export const MAX_WIDTH = 10_000;

/** A width is a positive integer; anything else (missing, empty, `abc`, `0`, `2.5`) is an error. */
function width(value: string | undefined): number | string {
  if (value === undefined) return 'option --width needs a value (a positive whole number of columns)';
  if (!/^[1-9][0-9]*$/.test(value)) return `invalid --width value "${value}": expected a positive whole number of columns`;
  return Math.min(Number(value), MAX_WIDTH);
}

/**
 * Parse argv (without node and the script). `--` ends the options: what follows is the file, even
 * if it starts with `-`. One file only: a second one is an error rather than silently replacing
 * the first. A missing file is left to the caller (it prints the usage).
 */
export function parseArgs(argv: readonly string[]): Parsed {
  const a: Args = { file: null, stdin: false, width: null, mouse: true, watch: true, restore: true, images: true, cache: true, color: null, timing: false, diff: false };
  let options = true;
  /** One input only: a second one is an error naming both. */
  const second = (next: string): string | null => {
    const had = a.stdin ? '-' : a.file;
    return had === null ? null : `only one file can be shown (got "${had}" and "${next}")`;
  };
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i]!;
    // `-` is stdin; after `--` it is a file named `-`.
    const isStdin = options && arg === '-';
    if (isStdin || !options || !arg.startsWith('-')) {
      const err = second(arg);
      if (err) return { kind: 'error', message: err };
      if (isStdin) a.stdin = true;
      else a.file = arg;
      continue;
    }
    if (arg === '--') { options = false; continue; }
    if (arg === '-h' || arg === '--help') return { kind: 'help' };
    if (arg === '-v' || arg === '--version') return { kind: 'version' };
    if (arg === '--config') return { kind: 'config' };
    if (arg === '--health') return { kind: 'health' };
    if (arg === '--width' || arg.startsWith('--width=')) {
      const value = arg === '--width' ? argv[++i] : arg.slice('--width='.length);
      const w = width(value);
      if (typeof w === 'string') return { kind: 'error', message: w };
      a.width = w;
      continue;
    }
    if (arg === '--no-mouse') { a.mouse = false; continue; }
    if (arg === '--no-watch') { a.watch = false; continue; }
    if (arg === '--no-restore') { a.restore = false; continue; }
    if (arg === '--no-images') { a.images = false; continue; }
    if (arg === '--no-cache') { a.cache = false; continue; }
    if (arg === '--color') { a.color = true; continue; }
    if (arg === '--no-color') { a.color = false; continue; }
    if (arg === '--timing') { a.timing = true; continue; }
    if (arg === '--diff') { a.diff = true; continue; }
    return { kind: 'error', message: `unknown option: ${arg}` };
  }
  return { kind: 'run', args: a };
}
