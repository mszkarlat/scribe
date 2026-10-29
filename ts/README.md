# scribe

A terminal markdown reader in the spirit of [glow](https://github.com/charmbracelet/glow), with three things glow lacks: rendered mermaid diagrams, code blocks that read as blocks, and live reload of the file on disk. Colours come from your terminal's own palette, so it matches any Ghostty theme.

The file name decides how a file is shown. Files ending in `.md` (or `.markdown`, `.mdown`, `.mkd`, `.mkdn`) are rendered as markdown. Any other file is shown whole as code, without the frame a code block gets, with search, selection, no-wrap, live reload, change markers and `e` working line by line: highlighted in the language its extension names, for any extension shiki knows (`.py`, `.ts`, `.rs`, `.go`, `.json`, `.yml`, `.toml`, `.sh` and some 240 more); `Dockerfile`, `Makefile`, `CMakeLists.txt` and shell startup files (`.bashrc`, `.bash_profile`, `.zshrc`, `.zshenv`, `.profile`, `.envrc` and the like) by their name; files whose first line is a shell `#!` line as shell; as plain text otherwise.

Give a folder instead (`scribe docs/`), or no argument at all for the working folder, to browse it: an explorer on the left lists every file and folder, hidden ones included (in a git repo, what `.gitignore` ignores is greyed), and the file under its cursor is shown on the right as you move, so you can flip through a folder with `j` / `k`. The explorer is drawn a shade darker than the document, from the background colour the terminal reports (when it reports none, or it is black, the two match). Binary files, files over 2 MB (press `r` to show one anyway) and files that cannot be read show a one-line notice instead.

Pipe markdown in (`cat FILE.md | scribe`, or `scribe -`) to read it from stdin. It is always read as markdown, the keys come from the terminal, and there is no file behind it: it is not watched, `r` and `e` say so, and no position is remembered. With no argument, stdin is read only when it is a pipe or a file (`scribe < notes.md`); `/dev/null` or a socket a program left open prints the usage instead of waiting, and `scribe -` reads any stdin. `scribe -- -` reads a file named `-`.

Status: the reader, live reload with follow mode, change markers and jump-to-change mode, mermaid diagrams as images, and navigation (mouse selection with copy, search with numbered results, outline, link hints, no-wrap mode, remembered position), and a hand-off to your editor (`e`) are implemented. What is planned next is in [TODO.md](https://github.com/mszkarlat/scribe/blob/main/TODO.md); parked ideas and known limitations are in [BACKLOG.md](https://github.com/mszkarlat/scribe/blob/main/BACKLOG.md).

## Install

Needs Node 22 or newer, on macOS or Linux (links open with `open` or `xdg-open`, the editor runs through `sh`, and keys come from `/dev/tty`). The package is `scribe-md`; the command it installs is `scribe`.

```
npm install -g scribe-md
scribe FILE.md
scribe --color FILE.md | less -R    # or pipe: prints text when stdout is not a terminal (colour only with --color)
curl -s https://example.com/README.md | scribe    # markdown from stdin
```

To try it without installing: `npx scribe-md FILE.md`.

## Use

| Key | Action |
|---|---|
| `j` `k` `↓` `↑` | line |
| `J` `K` | half page |
| `space` `b` `PgDn` `PgUp` | page |
| `g` `G` `Home` `End` | top, bottom |
| `/` `n` `N` | search (ignores case); next, previous match |
| `1`-`999` | while a search is active every match shows its number just before it (the match stays readable); type it to jump there (`7`, `07` or `007`, as drawn: no Enter). With 1,000 or more matches there are no numbers |
| `o` | outline: list the headings, Enter jumps to one (in browse mode, while the file has the keys) |
| `[` `]` | previous, next heading |
| `f` | number the links on screen; type a number to open it (in-page links jump). Web and mail links open in the browser; local files only when they are documents or images (markdown, text, PDF, PNG/JPEG/GIF/WebP, JSON/YAML/TOML) and really are such a file: symlinks are resolved and checked, directories, app bundles and missing files are refused with the reason. HTML, SVG and CSV are not opened (they can run scripts or formulas) |
| `w` | no-wrap mode: code blocks and tables keep their width instead of wrapping |
| `h` `l` `←` `→` | in no-wrap mode, scroll the topmost wide block on screen sideways |
| `c` | copy the whole file to the clipboard, as it is on disk (the markdown source, not the rendered text) |
| mouse drag | select text; it is copied to the clipboard on release. Double-click: word, triple-click: line |
| `F` | follow mode: jump to the end on every change; scrolling up pauses it. Turns `z` off |
| `z` | jump-to-change mode (badge `JUMP`): on every change, scroll to the first changed place unless part of it is already on screen. Turns `F` off |
| `{` `}` | previous, next changed place (wraps around), in any mode, while change markers are shown |
| `e` | edit the file in `$VISUAL` / `$EDITOR` (default `vi`) at the line being read (the last clicked line if it is on screen, else the top line); back in scribe on exit, reloaded, at the same place |
| `r` | reload the file now |
| `m` | browsing a folder: show or hide an info strip at the foot of the explorer, with the details of the row under the cursor as you move: name (and where a symlink points), permissions, owner and group, size (`1.5 KB`, `3.2 MB`, `1.0 GB`: never four digits; a folder: how many entries it has) and when it was last changed. With the explorer hidden (or a single file), the same details in one `ls -la` line in the status bar |
| `!` | run a shell command without leaving scribe: type it at the `$ ` prompt and press `Enter`. `Tab` completes the last word: a program on `$PATH` as the first word, else a file or folder name (folders end in `/`; when several match, they are filled in as far as they agree and listed beside the prompt). It runs with `sh` in the folder under the explorer's cursor (a file's own folder), else the shown file's folder, and `$f` is the path under the cursor (else the shown file), so `rm -r "$f"` deletes the highlighted row and `git log --oneline -5 -- "$f"` shows its history. `$f` is set in the environment, never pasted into the command, so any file name is safe. The command gets no input and no terminal, so one that asks a question (`rm -i`, `sudo`, an editor) fails at once; `Esc` or `Ctrl-C` stops a running one. A one-line result shows in the status bar, more in a panel (its last lines; any key closes it). Then the folders are read again and the file is reloaded if it changed. A command that ends in another folder (`cd ..`, `cd ~/other`, `cd src && make`) makes the explorer browse that folder instead, opened at its README; `cd -` goes back to the folder browsed before. `Enter` with nothing typed opens your full `$SHELL` instead; `exit` comes back |
| `?` | help |
| `Esc` | cancel a partly typed match number; else end a content search (`s`); else clear the selection or search; else leave `d` / `D` (every file listed again); else clear the change markers; also closes the help, the outline, link hints and the `/` prompt. It never quits: with nothing to dismiss it shows `press q to quit` |
| `q` `Ctrl-C` | quit |

When browsing a folder:

A folder that holds only one folder is shown on one row with it (`src/explorer`), as far as the chain goes, as in VS Code. A name too long for the explorer is cut in the middle (`a-very-lo…me.tsx`), so a file keeps its extension, and rows deeper than two levels are indented one cell a level instead of two.

| Key | Action |
|---|---|
| `Tab` | move the keys between the explorer and the file (a click in either does the same); the divider between them turns cyan while the file has the keys |
| `t` | hide or show the explorer (it also hides itself when the window is under 50 columns) |
| `<` `>` | narrow or widen the explorer, 4 columns a press (at least 12, and the file keeps at least 30); it starts at a quarter of the window, or at `explorer-width` from the config |
| `o` `p` | find a file by name anywhere in the folder (`o` while the explorer has the keys; with the file's keys `o` is the outline): type to narrow, `↑` `↓` to pick, `Enter` to open it (and reveal it in the explorer). In a git repo the files are git's, so what `.gitignore` ignores (`node_modules`, build output) is left out; elsewhere `.git` and `node_modules` are skipped. At most 50,000 files are listed; `r` in the explorer lists them again |
| `j` `k` `J` `K` `g` `G` … | in the explorer: move the cursor; the file under it is shown at once |
| `→` `Enter` `space` | in the explorer: open a folder (`→` on an open folder steps into it, `Enter` or `space` closes it); on a file, move the keys to it |
| `←` | in the explorer: close a folder, or go up to the folder holding the cursor |
| `l` | in the explorer: `cd` into a folder: a box lists every folder below the browsed one (those holding a file `o` would list), narrowed as you type; `Enter` browses the one picked, opened at its README. `cd -` at `!` comes back |
| `h` | in the explorer: `cd ..`: browse the folder above the browsed one, opened at its README |
| `r` | in the explorer: read the folders again (new and deleted files), and reload the file |
| `d` | the diff within the file: as `D`, and the margin marks everything the file shown differs from `HEAD` by (whole file read, every edit marked), not only the last change: an agent's file reviewed in one pass however many times it wrote it. When the agent saves again the green flash shows that save alone; `{` / `}` step through every change against `HEAD`, as do the `↑ prev` / `↓ next` arrows clicked under the explorer's "File Diff" banner, which counts the file's changes (`File Diff (5)`, `(2/5)` once stepped to the second). A new file is marked whole; a deleted file is shown as of the last commit. The file reads as a diff: each line `HEAD` has and the file lost is back in red, marked `-`, just above where it was, and each new or modified line is marked with a green `+`; search and copy take the red lines too, and `e` on one (clicked, or at the top of the screen) opens the editor where it was. Markdown is shown as its source while `d` is on (highlighted, one row per line, so there are no headings for the outline and no links to hint), and rendered again once you leave it. `D` keeps the list and drops these markers; `d` again, or `Esc`, lists every file. `scribe --diff DIR` starts here |
| `D` | the entire file: show only the files that differ from git's last commit (`HEAD`), each shown whole, with no markers against `HEAD`. Staged, unstaged and untracked changes all count, so an agent's new files are listed too. Each file ends in a coloured letter (`M` modified, `A` added, `D` deleted, `R` renamed); deleted files stay listed, dimmed. The file shown stays if it has changes, else the first changed file is shown. `r` lists the changes again, picking a file with `p` that has none lists every file, and `D` again or `Esc` turns it off. Outside a git repo it says so |
| `/` `s` | content search (`/` while the explorer has the keys, `s` from either side): type a text and, once typing pauses, the explorer lists only the files that contain it (plain text, ignoring case), each ending in how many of its lines do. `j` / `k` flip through them; each opens at its first match, and the file's search is set to the same text, so `n` / `N` and match numbers step through it. `Enter` searches at once and closes the prompt; `Esc` closes it, the list staying. In `d` / `D` only the changed files are searched, and the search stays when they are left. Git searches the files, so what `.gitignore` ignores and binary files are skipped; outside a git repo it says so. A markdown file is searched as source but shown rendered, so text only in its source (a link's URL, front matter, `**` markup) is counted but not found on the page. `r` searches again. `Esc` ends it (every file listed again), a second `Esc` clears the file's search |

Every other key acts on the file shown, whichever side has the keys. A search stays when another file is shown, so a term can be followed from file to file. Positions are remembered per file as usual.

The file is watched: edits from an editor or an agent show up in place with an `updated HH:MM:SS` marker, and your position is kept: the same code line stays at the top, or the same row inside a paragraph, table or diagram (the same, too, after a resize, `w`, a reload or a diagram arriving). In follow mode every re-layout keeps the end in view.

Every change (a save on disk, `r`, or coming back from `e`) is compared line by line with what was on screen, and the rows it touched flash green for a moment, then keep a marker in the left margin: a green `▎` for added or modified lines, a red `▔` on the row just below lines that were only deleted (`▁` on the last row when the end of the file was deleted). Code blocks are marked line by line; a paragraph, list item, table, quote, front matter or diagram is marked whole. The status says what changed and where, for example `updated 12:03:07, 3 lines changed below`. Markers stay until the next change replaces them or `Esc` clears them; the first load shows none. `{` / `}` step between them, the change stepped to drawn on a faint tint of the terminal's background (grey when the terminal does not report it), until the next step or change, and jump mode (`z`) scrolls to them on every change.

Mermaid fences (flowcharts, state, sequence, class, ER, and C4 context/container/component diagrams) render as images through the Kitty graphics protocol in terminals that support it, such as Ghostty and herdr with `kitty_graphics = true`, coloured with the terminal's own foreground and background. Elsewhere in the viewer, or with `--no-images`, flowcharts, state, sequence and C4 diagrams become a structured text listing (transitions grouped by state, elements grouped by boundary, one line per message); class and ER diagrams, and piped output, show the fence's source. Rendered images are cached under `$XDG_CACHE_HOME/scribe/`, which defaults to `~/.cache/scribe/`.

Copying uses OSC 52 and also `pbcopy` (macOS) or, on Linux, `wl-copy` under Wayland (`$WAYLAND_DISPLAY`) or `xclip` under X (`$DISPLAY`), because multiplexers often block OSC 52. Set `SCRIBE_CLIPBOARD=osc52` to use OSC 52 only. Selecting inside a code block copies the code without its frame. Each wide block keeps its own sideways offset in no-wrap mode; a horizontal wheel scrolls the block under the pointer.

scribe reopens each file where you left it, with the same precision (the exact code line, or the row inside a block, scaled if the window width changed): it is stored per absolute path in `$XDG_STATE_HOME/scribe/positions.json` (default `~/.local/state/scribe/`), also when you quit straight after starting.

Options: `--diff` (start a folder in `d`, the changed files with every change against `HEAD` marked; a file is an error), `--width N` (piped output; the default is `$COLUMNS` or 80, and 10,000 is the most), `--no-mouse` (leave the mouse to the terminal: its own selection, no wheel scrolling), `--no-watch`, `--no-restore` (do not reopen at or save the position), `--no-images`, `--no-cache`, `--color` / `--no-color`, `--timing`, `-h` / `--help`, `-v` / `--version`. `--` ends the options (for a file named `-x.md`). A bad `--width` value, an unknown option or a second file name is an error (exit status 2); a file that cannot be read exits with status 1. When stdin is not a terminal (`scribe f.md < /dev/null`, or under `xargs`) keys are read from `/dev/tty`.

### Config file

`~/.config/scribe/config.toml` (under `$XDG_CONFIG_HOME` when that is set) holds what you want every time. `scribe --config` opens it in `$VISUAL` / `$EDITOR`, first writing one with every setting commented out at its default when there is none (it never overwrites one, and opens a broken one too, so it can be fixed). `scribe --health` checks what scribe uses: node, the config, `git`, your editor, the clipboard tool, `$SHELL`, the diagram renderer and, run in a terminal, whether it shows images and reports its background colour; it prints a sample icon to show whether your font has them, and exits with status 1 only when scribe cannot run. Every setting is optional:

```toml
mouse = true      # false: as --no-mouse
images = true     # false: as --no-images
watch = true      # false: as --no-watch
restore = true    # false: as --no-restore
wrap = true       # false: start in no-wrap mode (w still toggles it)
max-width = 100   # lay the document out at most this many columns wide (default: fill the pane)
icons = true      # false: no file-type icons in the explorer (they need a Nerd Font)
explorer-width = 30  # the explorer's width in columns at start (default: a quarter of the window); < and > change it

[keys]            # a key = the built-in key it acts as
x = "q"           # x quits
space = "J"       # space scrolls half a page
```

A flag can only turn a preference off, so `--no-mouse` wins over `mouse = true`. `max-width` applies to piped output too, unless `--width` is given. The explorer draws a coloured [Nerd Font](https://www.nerdfonts.com) icon before each name, picked by file name or extension. Ghostty, WezTerm and kitty include the icons; in other terminals (iTerm2, Terminal.app) choose a Nerd Font, or set `icons = false`, if they show as boxes. In `[keys]` a key is one character, `space`, or one of `up`, `down`, `left`, `right`, `home`, `end`, `pgup`, `pgdn`, `delete`, `escape`, `enter`, `tab`, `backspace`. A remap applies to the document's and the explorer's keys, not while typing a search or in the outline, `q` keeps working, and `x` loses whatever it did before. Ctrl and Alt combinations are never remapped (Ctrl-C always quits). Digits cannot be remapped, since they type search-result numbers. A setting scribe does not know, or a value of the wrong kind, stops it with the file and the reason (exit status 2), so a typo never goes unnoticed.

## Develop

```
npm install
npm run build
npm link                 # a `scribe` command that runs this checkout
npm test                 # invariants over the CommonMark and GFM corpora, snapshots, perf budget
npm run typecheck
npm run dev -- FILE.md   # run from source with tsx
npm run smoke                        # builds, then drives the viewer in a pseudo-terminal (python3)
sh spikes/startup-bench.sh           # Spike B: piped render time (module load, parse, languages, layout)
node spikes/kitty-scroll.mjs         # Spike A: images in Ghostty / herdr (run by hand)
scribe spikes/visual-check.md        # one document that shows every rendering case, with what to expect
```

Layout: `src/explorer/` is browse mode (the file tree, the explorer pane, loading a picked file, the find-a-file box with its file lister, and the content search through `git grep`), `src/document.ts` parses (remark + GFM + front matter), `src/layout/` turns mdast into pre-rendered lines, `src/highlight.ts` maps shiki's TextMate scopes onto the 16 terminal colours, `src/viewer.ts` is the pager, `src/nav/` holds the navigation pieces (selection, search, search-result numbers, outline, link hints, row overlays, clipboard, saved positions), `src/style/cells.ts` edits rendered lines cell by cell, `src/term/` handles the screen, keys, the capability probe and running the editor or shell on the terminal, and `src/diagram/` turns mermaid fences into Kitty images (with a C4-to-flowchart translator and text listings as the fallback).
