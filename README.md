# scribe

A terminal markdown reader in the spirit of [glow](https://github.com/charmbracelet/glow), with three things glow lacks: rendered mermaid diagrams, code blocks that read as blocks, and live reload of the file on disk. Colours come from your terminal's own palette, so it matches any Ghostty theme.

Status: the reader, live reload with follow mode, mermaid diagrams as images, and navigation (mouse selection with copy, search, outline, link hints, no-wrap mode, remembered position) are implemented. What is left is in `TODO.md`.

## Use

```
npm install
npm run build
npm link            # gives you a `scribe` command
scribe FILE.md
scribe FILE.md | less -R    # or pipe: prints plain text when stdout is not a terminal
```

| Key | Action |
|---|---|
| `j` `k` `↓` `↑` | line |
| `d` `u` | half page |
| `space` `b` `PgDn` `PgUp` | page |
| `g` `G` `Home` `End` | top, bottom |
| `/` `n` `N` | search (smart case: a capital letter makes it case-sensitive); next, previous match |
| `o` | outline: list the headings, Enter jumps to one |
| `[` `]` | previous, next heading |
| `f` | number the links on screen; type a number to open it (in-page links jump) |
| `w` | no-wrap mode: code blocks and tables keep their width instead of wrapping |
| `h` `l` `←` `→` | in no-wrap mode, scroll the topmost wide block on screen sideways |
| mouse drag | select text; it is copied to the clipboard on release. Double-click: word, triple-click: line |
| `F` | follow mode: jump to the end on every change; scrolling up pauses it |
| `r` | reload the file now |
| `?` | help |
| `Esc` | clear the selection or search; with neither, quit |
| `q` `Ctrl-C` | quit |

The file is watched: edits from an editor or an agent show up in place with an `updated HH:MM:SS` marker, and your position is kept.

Mermaid fences (flowcharts, state, sequence, class, ER, and C4 context/container/component diagrams) render as images through the Kitty graphics protocol in terminals that support it, such as Ghostty and herdr with `kitty_graphics = true`, coloured with the terminal's own foreground and background. Elsewhere, or with `--no-images`, they become a structured text listing: transitions grouped by state, elements grouped by boundary, one line per message. Rendered images are cached under `~/.cache/scribe/`.

Copying uses OSC 52 and also `pbcopy` (macOS) or `wl-copy` / `xclip` (Linux) when present, because multiplexers often block OSC 52. Set `SCRIBE_CLIPBOARD=osc52` to use OSC 52 only. Selecting inside a code block copies the code without its frame. Each wide block keeps its own sideways offset in no-wrap mode; a horizontal wheel scrolls the block under the pointer.

scribe reopens each file where you left it: the top line is stored per absolute path in `$XDG_STATE_HOME/scribe/positions.json` (default `~/.local/state/scribe/`).

Options: `--width N` (piped output), `--no-mouse` (leave the mouse to the terminal: its own selection, no wheel scrolling), `--no-watch`, `--no-restore` (do not reopen at or save the position), `--no-images`, `--no-cache`, `--color` / `--no-color`, `--timing`.

## Develop

```
npm test                 # invariants over the CommonMark and GFM corpora, snapshots, perf budget
npm run typecheck
npm run dev -- FILE.md   # run from source with tsx
python3 test/tui-smoke.py            # drives the viewer in a pseudo-terminal
sh spikes/startup-bench.sh           # Spike B: time to first paint
node spikes/kitty-scroll.mjs         # Spike A: images in Ghostty / herdr (run by hand)
scribe spikes/visual-check.md        # one document that shows every rendering case, with what to expect
```

Layout: `src/document.ts` parses (remark + GFM + front matter), `src/layout/` turns mdast into pre-rendered lines, `src/highlight.ts` maps shiki's TextMate scopes onto the 16 terminal colours, `src/viewer.ts` is the pager, `src/nav/` holds the navigation pieces (selection, search, outline, link hints, row overlays, clipboard, saved positions), `src/style/cells.ts` edits rendered lines cell by cell, `src/term/` handles the screen, keys and the capability probe, and `src/diagram/` turns mermaid fences into Kitty images (with a C4-to-flowchart translator and text listings as the fallback).
