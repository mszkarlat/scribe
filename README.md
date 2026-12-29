# scribe

A terminal markdown reader in the spirit of [glow](https://github.com/charmbracelet/glow), with three things glow lacks: rendered mermaid diagrams, code blocks that read as blocks, and live reload of the file on disk. Colours come from your terminal's own palette, so it matches any theme. Built to watch and review what a coding agent writes.

- **Markdown** (`.md`, `.markdown`, `.mdown`, `.mkd`, `.mkdn`) is rendered.
- **Any other file** is shown whole as code, highlighted by extension (some 200 languages), by name (`Dockerfile`, `Makefile`, `CMakeLists.txt`, `firestore.rules`, `.bashrc`, `.zshrc`, `.envrc` and the like) or by a shell `#!` line; plain text otherwise. Search, selection, no-wrap, live reload, change markers and `e` work line by line.
- **A folder** (`scribe docs/`, or `scribe` alone for the working folder) is browsed: an explorer on the left, the file under its cursor on the right. Binary files, files over 2 MB (`r` shows one anyway) and unreadable files show a one-line notice.
- **stdin** (`cat FILE.md | scribe`, or `scribe -`) is read as markdown; it is not watched and no position is remembered. With no argument, stdin is read only when it is a pipe or a file. `scribe -- -` reads a file named `-`.

scribe is one Rust binary (about 12 MB) with no runtime to install.

## Install

macOS or Linux; Windows is not supported. The shell installer picks the build for your system (macOS or Linux, arm64 or x86_64); on Linux it needs `xz` and glibc 2.34 or newer (RHEL 9, Debian 12, Ubuntu 22.04 and later):

```
curl -fsSL https://github.com/mszkarlat/scribe/releases/latest/download/scribe-installer.sh | sh
```

It installs to `~/.cargo/bin`. If the shell then says `scribe: command not found`, open a new one, or run this in bash or zsh:

```
source ~/.cargo/env
```

With Homebrew:

```
brew install mszkarlat/tap/scribe
```

With a Rust toolchain, on any glibc:

```
cargo install --git https://github.com/mszkarlat/scribe
```

Then:

```
scribe FILE.md
scribe --color FILE.md | less -R                  # piped: prints text (colour only with --color)
curl -s https://example.com/README.md | scribe    # markdown from stdin
```

## Keys

| Key | Action |
|---|---|
| `j` `k` `↓` `↑` | line |
| `J` `K` | half page |
| `space` `PgDn` `PgUp` `Ctrl-F` `Ctrl-B` | page |
| `g` `G` `Home` `End` | top, bottom |
| `:` number `Enter` | go to a source line: `:50` puts line 50 at the top. Past the end goes to the last line and says so |
| `L` | line numbers on or off for this run. They start on for code files and off for markdown, show source lines, and are never piped or copied |
| `/` `n` `N` | search (ignores case); next, previous match |
| `1`-`999` | while searching, each match shows a number; type it as drawn (`7`, `07`, `007`, no Enter) to jump there. No numbers past 999 matches |
| `O` | outline: Enter jumps to a heading |
| `[` `]` | previous, next heading |
| `f` | number the links on screen; type a number to open one. Web and mail links open in the browser; local files only when they are documents or images (markdown, text, PDF, PNG/JPEG/GIF/WebP, JSON/YAML/TOML), after resolving symlinks. HTML, SVG and CSV are never opened |
| `w` | no-wrap mode: code blocks and tables keep their width |
| `h` `l` `←` `→` | in no-wrap mode, scroll the topmost wide block sideways (browsing, `←` moves to the explorer once no block on screen is scrolled right) |
| `C` | copy the whole file, as on disk |
| mouse drag | select; copied on release. Double-click: word, triple-click: line |
| `F` | follow mode: jump to the end on every change; scrolling up pauses it |
| `z` | jump-to-change mode (`JUMP`): on every change, scroll to the first changed place unless it is on screen |
| `{` `}`, mouse forward / back | previous, next changed place |
| `e` | edit in `$VISUAL` / `$EDITOR` (default `vi`) at the line being read (the last clicked line, else the top line); back at the same place on exit |
| `r` | reload now |
| `m` | browsing: show or hide an info strip with the row's permissions, owner, size, date and symlink target. Without the explorer, the same in one `ls -la` line |
| `!` | run a shell command (see below) |
| `?` | help |
| `Esc` | cancel, in order: a partly typed number, a content search, the selection or search, `c` / `d`, the change markers; also closes boxes and prompts. Never quits |
| `q` `Ctrl-C` | quit |

### Browsing a folder

The explorer lists every file and folder, hidden ones included; in a git repo what `.gitignore` ignores is greyed. A folder holding only one folder shares its row (`src/explorer`), long names are cut in the middle so the extension stays, and it is drawn a shade darker than the document. Files added or deleted show at once (not with `--no-watch`; `r` reads the folders by hand), and opening a folder always reads it fresh.

| Key | Action |
|---|---|
| `Tab` | move the keys between the explorer and the file (a click does the same); `←` in the file moves them to the explorer, `→` on a file moves them back |
| `t` | hide or show the explorer. Under 80 columns it sits above the file, a rule between them, once the window has 21 rows; shorter, it stays beside the file down to 50 columns and hides below |
| `<` `>`, drag the border | narrow or widen the explorer (beside the file only) |
| `o` | find a file by name, or by path when the query holds a `/` (`docs/guide` finds `docs/guide.md`). Files whose folder holds the query come after every name match, so `.androidkeys` lists the files in `.androidkeys/` while `src` still lists `src.rs` before every file under `src/`. The closest match comes first: exact, then start of the name, then shallowest path, so `src` lists `src` before `functions/src`. It searches git's files in a git repo, elsewhere every file outside the `skip-folders` (see Config file); `Tab` in the box switches to all files, ignored and skipped ones too, and back. At most 250,000 files are listed, the shallowest first; the count reads `12/250000 files, capped` when more were left out. A folder that is walked rather than listed by git fills the box as it goes, the count reading `listing…` until the walk ends. The box fills the screen less a small margin; from 124 columns it shows the selected file beside the list, or under it from 27 rows: laid out as it would open, diagrams as text listings, a file over 256 KB not previewed. `Shift-↑` / `Shift-↓` scroll the preview a row, the wheel over it three. In this box and in `p`, `l` and `b`, a click selects a match and a double click picks it, as `Enter` does, and the wheel over the list scrolls it three rows, the selection kept on screen. |
| `p` | find a git project and browse it, as `l` does a folder: its README shown. Lists every folder holding `.git` under `project-roots` (see Config file; default `~`), at any depth, without entering a project (nested repos are not listed), hidden folders, the `skip-folders`, or symlinks. The box fills as the folders are walked, shallowest first; at most 250,000 folders are read, the count reading `12/40 projects, capped` past that. The list is kept, shown at once when the box opens again, and walked again behind it. From 124 columns the preview shows the selected project's top folder as the explorer draws it. Walking `~` on macOS can ask once for access to Desktop, Documents and Downloads. |
| `j` `k` `J` `K` `g` `G` | move the cursor; the file under it is shown at once |
| `→` `Enter` `space` | open or close a folder; on a file, move the keys to it |
| `←` | close a folder, or go to its parent |
| `l` | `cd` into any folder below, picked from a narrowing list, closest first (`Tab` in it: also ignored folders). Before you type, the folders nearest the top come first. In a git repo it lists the folders that hold a file git lists; elsewhere every folder, empty and unreadable ones too, outside the `skip-folders`, symlinks not followed. With room for a preview (as in `o`), it shows the selected folder's top level as the explorer draws it. |
| `h` | `cd ..` |
| `r` | read the folders again and reload the file |
| `c` | list only the files that differ from `HEAD` (staged, unstaged and untracked), each with `M` `A` `D` or `R`; deleted files stay listed, dimmed. `a` or `Esc` lists every file again |
| `d` | as `c`, and the file shown reads as a diff against `HEAD`: lines it lost are back above where they were, in their syntax colours on a faint red row with a red `-` edge, new or changed lines on a faint green row with a green `+` edge (on a terminal that does not report its background, removed lines are red and the rows untinted). The folder name shows the lines added and removed across every changed file (`+12 -3`), the "File Diff" banner the shown file's changes and its lines, or, with the cursor on a folder, that folder's name and the lines across its changed files; `{` `}` or its arrows step through them, and past the first or last change they go straight on to the previous or next file, opened at its last or first change. Markdown is shown as source while `d` is on; with nothing changed, no file is shown. The list follows the disk: a file an agent edits, adds or deletes, or a commit, shows without a key. `scribe --diff DIR` starts here |
| `b` | pick what `c` / `d` show, from the work tree and the last 200 commits (type to narrow by hash, date or subject). `Enter` on a commit shows what it changed: each file as that commit has it, read-only, against its parent. `Space` marks one end of a run and `Enter` picks the other (a dot on each end: both are included), so several commits read as one diff: what an agent did over them. A run that reaches the work tree row ends at the files on disk, uncommitted edits included. The banner reads "Diff a1b2c3d", "Diff a1b2c3d to e4f5a6b" or "Diff a1b2c3d to work tree". The work tree row alone is `d` against `HEAD` again; leaving `c` / `d` or browsing another folder does too. With room for a preview (as in `o`), it lists what `Enter` would compare: each changed file's letter, path and lines added and removed, following the mark |
| `/` `s` | content search (`/` in the explorer, `s` anywhere): the explorer lists only files containing the text, with a count; `j` `k` flip through them, each opened at its first match with `n` `N` set. Needs git; in `c` / `d` only changed files are searched. `Esc` ends it |

Every other key acts on the file shown. A search stays when another file is shown.

In a git folder, a bar under the tree shows which view the explorer is in: `All`, `Changed` or `Diff`. Each view's key is its first letter, shown in bold on the views that are off. Click a view to go to it, or press its key: `a`, `c` or `d`. A key or click on the view that is on changes nothing; `a` or `Esc` goes back to every file. The view that is on keeps the file's background, like an active tab, and the status bar names it in a blue tag: `CHANGED` or `DIFF`, followed by the picked commits (`a1b2c3d`, `a1b2c3d to e4f5a6b`) when they were picked with `b`. The bold letters go when `a`, `c` or `d` is remapped. Below 17 columns the bar shows only the view that is on. In a very short window (8 body rows or fewer) it is hidden.

The status bar has its own shade: the terminal's background moved 15% toward white, or toward black on a light theme. A terminal that does not report its background gets an inverted status bar.

### Running commands

`!` opens a prompt that names the folder the command runs in (`~/code/scribe $ `); `Tab` completes a program or file name. That is the folder you are browsing, wherever the explorer's cursor is, so it follows `l`, `h` and `p`. A file opened with `o` moves it to that file's folder until you show another file; with a single file open it is the file's folder. The command runs with `sh`, with `$f` set (in the environment, never pasted) to the path under the explorer's cursor: `rm -r "$f"` deletes the highlighted row. It gets no terminal, so anything that asks a question fails at once; `Esc` stops it. Output shows in the status bar or a panel; then the folders are read again and the file reloaded if it changed. A command that ends in another folder (`cd ../other`) makes the explorer browse it; `cd -` goes back. `Enter` on an empty prompt opens your `$SHELL` in the same folder.

## Live reload and change markers

The file is watched: changes show in place with an `updated HH:MM:SS` marker, and your position is kept (the same code line, or the same row inside a block), also across a resize, `w` or a diagram arriving.

Every change (a save, `r`, coming back from `e`) flashes the rows it touched green, then leaves a margin marker: green `▎` for added or modified lines, red `▔` below lines that were only deleted. Code is marked line by line; other blocks are marked whole. Markers stay until the next change or `Esc`. `{` `}` step through them, the current one on a faint tint.

## Diagrams

Mermaid fences (flowchart, state, sequence, class, ER, C4 and more) render as images through the Kitty graphics protocol (Ghostty, kitty, herdr with `kitty_graphics = true`), in the terminal's colours, in a helper process so a slow diagram fails alone. Elsewhere, or with `--no-images`, flowcharts, state, sequence and C4 diagrams become a text listing; other types and piped output show the source. Images are cached under `$XDG_CACHE_HOME/scribe/` (default `~/.cache/scribe/`).

## New versions

At most once a day, while you read, scribe asks GitHub for the number of its latest release. When a newer one is out, it says so after you quit, at most once a day, with the command that updates your copy. It updates only when you tell it to:

- **Shell installer:** `scribe update` runs the latest release's installer again, for the folder your copy is in.
- **Homebrew:** `brew upgrade mszkarlat/tap/scribe`.
- **Anything else** (`cargo install`, a build): from the release page.

`scribe update` never replaces a Homebrew or cargo copy: it says which command or link to use. To open a file or folder named `update`, write `scribe ./update`.

The daily request goes through `curl` and carries nothing about you or your files; offline, or without `curl`, nothing is said. `update-check = false` in the config file turns it off. Piped output never checks.

## Clipboard and positions

Copying uses OSC 52 and also `pbcopy`, `wl-copy` (Wayland) or `xclip` (X), since multiplexers often block OSC 52; `SCRIBE_CLIPBOARD=osc52` uses OSC 52 only. Selecting in a code block copies the code without its frame.

scribe reopens each file where you left it, stored in `$XDG_STATE_HOME/scribe/positions.json` (default `~/.local/state/scribe/`).

## Options

`--diff` (start a folder in `d`), `--width N` (piped; default `$COLUMNS` or 80, at most 10,000), `--no-mouse`, `--no-watch`, `--no-restore`, `--no-images`, `--no-cache`, `--color` / `--no-color`, `--timing`, `--config`, `--health`, `-h` / `--help`, `-v` / `--version`. `--` ends the options. A usage error exits with status 2; an unreadable file with 1. Keys are read from the terminal's own device, so piped markdown on stdin and keys never mix.

### Config file

`~/.config/scribe/config.toml` (under `$XDG_CONFIG_HOME` when set). `scribe --config` opens it in your editor, first writing a template with every setting commented out. `scribe --health` checks the config, `git`, the editor, the clipboard tool, `$SHELL`, the diagram font, and whether the terminal shows images and reports its background; it exits 1 only when scribe cannot run. Every setting is optional:

```toml
mouse = true         # false: as --no-mouse
images = true        # false: as --no-images
watch = true         # false: as --no-watch
restore = true       # false: as --no-restore
wrap = true          # false: start in no-wrap mode
max-width = 100      # lay the document out at most this wide (piped too, unless --width)
icons = true         # false: no file icons in the explorer (they need a Nerd Font)
update-check = true  # false: never ask GitHub whether a newer scribe is out
explorer-width = 30  # the explorer's width at start (default: 40, as Neovim's explorer)
skip-folders = ["Library", ".cache", ".cargo", ".rustup", ".npm", ".Trash", "node_modules", "target"]
                     # folder names the finder (o, l) skips outside a git repo, and the project box (p) everywhere; Tab in the finder searches all
project-roots = ["~"]  # where the project box (p) looks for git projects: absolute paths or ~/...

[keys]               # a key = the built-in key it acts as
x = "q"              # x quits
space = "J"          # space scrolls half a page
```

A flag can only turn a preference off. In `[keys]` a key is one character, `space`, or one of `up`, `down`, `left`, `right`, `home`, `end`, `pgup`, `pgdn`, `delete`, `escape`, `enter`, `tab`, `backspace`, `back`, `forward` (the mouse's side buttons); remaps apply outside prompts, `q` keeps working, and Ctrl, Alt and digits are never remapped. An unknown setting or a wrong type stops scribe with the reason (exit status 2).

## Performance

Measured with `bench/bench.py` on an idle M-series MacBook on 2026-10-30 (`bench/results/2026-10-30.json`).

| What | Goal | Measured |
|---|---|---|
| Open a document with three diagrams, to the first frame | under 30 ms | 6 ms |
| Render the same document piped, whole process | under 25 ms | 4 ms |
| Open a 48 KB TypeScript file | under 60 ms; keys never wait for colour | first frame in 6 ms, fully coloured in 134 ms |
| Draw the first new diagram (not cached) | under 300 ms | 59 ms |
| Scroll one line in a 4 MB markdown file | under 2 ms | 0.4 ms typically; **58 ms** at worst while code blocks colour in |
| Show an append to the file on disk | under 30 ms | **32 ms** |
| Open a 64 MB code file | under 1.5 s, scroll under 5 ms, memory under 4× the file | opens in 1.3 s, but scrolling takes up to 1 s while it colours, and memory peaks at **2.3 GB** (36×) |
| Release binary (macOS arm64) | under 15 MB | 12.3 MB |

The bold numbers miss their goal. Above about 1 MB of markdown or 8 MB of code, the first frame takes more than 200 ms or scrolling stutters (over 16 ms).

## Develop

```
cargo build --release              # target/release/scribe
cargo test                         # unit tests, CommonMark/GFM invariants, recorded renders, security checklist
cargo clippy --all-targets -- -D warnings
cargo fmt
test/smoke.sh                      # the viewer in a pseudo-terminal (python3 with pyte)
python3 bench/bench.py --target rust=target/release/scribe
scribe tests/visual-check.md       # every rendering case, with what to expect
```

How the code is laid out is in [ARCHITECTURE.md](ARCHITECTURE.md), with why each choice was made and the security checklist; how it works, with diagrams, in [HOW-IT-WORKS.md](HOW-IT-WORKS.md).

## License

MIT ([LICENSE](LICENSE)), except `tests/fixtures/commonmark-spec.json` and `tests/fixtures/gfm-spec.json`: examples extracted as JSON from the [CommonMark spec](https://spec.commonmark.org/) by John MacFarlane and the [GitHub Flavored Markdown spec](https://github.github.com/gfm/) by GitHub, both under [CC-BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/).
