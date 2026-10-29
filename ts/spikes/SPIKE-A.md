# Spike A: images inside herdr

Question: do Kitty-protocol images placed with Unicode placeholders scroll with text, and does herdr pass them through?

Run (after `npm run build`):

```
node spikes/kitty-scroll.mjs
```

once in a bare Ghostty window and once in a herdr pane with `kitty_graphics = true`. Scroll the image half off the top and bottom of the screen with `j`/`k`. Press `q`; the script prints what the terminal answered to the graphics query and the cell-size query.

## Results

| Where | Graphics query | Cell size | Image visible | Scrolls with text | Partial visibility | Notes |
|---|---|---|---|---|---|---|
| Bare Ghostty | | | | | | not yet run separately |
| herdr pane, `kitty_graphics = true` | `OK` | 10×21 px | yes | yes | yes | run 2026-09-30, `TERM=xterm-256color TERM_PROGRAM=herdr`; "seems to work" |
| herdr pane, default config | | | | | | |

Outcome: herdr passes Unicode-placeholder images through and answers both queries, so Phase 3 ships images inside herdr, with the text listing only as the `--no-images` fallback. The cell size (10×21) is what Phase 3 uses to scale diagrams to the pane.

Exit criterion from `PLAN.md`: a written note of what worked where. If herdr fails, Phase 3 ships the text fallback inside herdr and images only in bare Ghostty.
