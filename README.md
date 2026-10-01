# scribe

A terminal markdown reader in the spirit of [glow](https://github.com/charmbracelet/glow), with three things glow lacks: rendered mermaid diagrams, code blocks that read as blocks, and live reload of the file on disk. Colours come from your terminal's own palette, so it matches any Ghostty theme.

Status: all three planned phases are implemented: the reader, live reload with follow mode, and mermaid diagrams as images. What is left is in `TODO.md`.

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
| `F` | follow mode: jump to the end on every change; scrolling up pauses it |
| `r` | reload the file now |
| `?` | help |
| `q` `Esc` `Ctrl-C` | quit |

The file is watched: edits from an editor or an agent show up in place with an `updated HH:MM:SS` marker, and your position is kept.

Mermaid fences (flowcharts, state, sequence, class, ER, and C4 context/container/component diagrams) render as images through the Kitty graphics protocol in terminals that support it, such as Ghostty and herdr with `kitty_graphics = true`, coloured with the terminal's own foreground and background. Elsewhere, or with `--no-images`, they become a structured text listing: transitions grouped by state, elements grouped by boundary, one line per message. Rendered images are cached under `~/.cache/scribe/`.

Options: `--width N` (piped output), `--no-mouse`, `--no-watch`, `--no-images`, `--no-cache`, `--color` / `--no-color`, `--timing`.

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

Layout: `src/document.ts` parses (remark + GFM + front matter), `src/layout/` turns mdast into pre-rendered lines, `src/highlight.ts` maps shiki's TextMate scopes onto the 16 terminal colours, `src/viewer.ts` is the pager, `src/term/` handles the screen, keys and the capability probe, and `src/diagram/` turns mermaid fences into Kitty images (with a C4-to-flowchart translator and text listings as the fallback).
