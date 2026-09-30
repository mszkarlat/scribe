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
| Bare Ghostty | | | | | | |
| herdr pane, `kitty_graphics = true` | | | | | | |
| herdr pane, default config | | | | | | |

Exit criterion from `PLAN.md`: a written note of what worked where. If herdr fails, Phase 3 ships the text fallback inside herdr and images only in bare Ghostty.
