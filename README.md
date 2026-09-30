# scribe

A terminal markdown reader in the spirit of [glow](https://github.com/charmbracelet/glow), with three things glow lacks: rendered mermaid diagrams, code blocks that read as blocks, and live reload of the file on disk. Colours come from your terminal's own palette, so it matches any Ghostty theme.

Status: the reader (Phase 1) and live reload with follow mode (Phase 2) are implemented. Diagrams are next; see `PLAN.md` and `TODO.md`.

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

Options: `--width N` (piped output), `--no-mouse`, `--no-watch`, `--color` / `--no-color`, `--timing`.

## Develop

```
npm test                 # invariants over the CommonMark and GFM corpora, snapshots, perf budget
npm run typecheck
npm run dev -- FILE.md   # run from source with tsx
python3 test/tui-smoke.py            # drives the viewer in a pseudo-terminal
sh spikes/startup-bench.sh           # Spike B: time to first paint
node spikes/kitty-scroll.mjs         # Spike A: images in Ghostty / herdr (run by hand)
```

Layout: `src/document.ts` parses (remark + GFM + front matter), `src/layout/` turns mdast into pre-rendered lines, `src/highlight.ts` maps shiki's TextMate scopes onto the 16 terminal colours, `src/viewer.ts` is the pager, `src/term/` handles the screen and keys.
