# scribe backlog

Parked ideas and known limitations, moved out of `TODO.md` on 2026-10-02 so that file holds only what is planned next. Nothing here is scheduled. Each item was checked against the source on that date; pull one back into `TODO.md` when real use shows it matters. What is built, and why, is in `PLAN.md`.

## Navigation

All six items from the first list are done (Phase 4 in `PLAN.md`): mouse selection with copy on release, search, heading outline and `[` / `]`, no-wrap mode with per-block sideways scroll, link hints, and the remembered position. Left out or found on the way:

- [ ] Search matches only within one rendered line: a phrase split by soft-wrap is not found
- [ ] Selection is cleared by every file change or `r`, and by a re-layout that changes the line count or the width (resize, a diagram arriving); map it through source positions instead
- [ ] Keyboard copy without the mouse: a visual mode, `y` on the current search match, and `y` to copy the code block at the top of the screen (the reader has no "focused block" yet, so that needs a rule)
- [ ] Copy as text, not as drawn: a table copies its `│` borders (copy cells as tab-separated values), a blockquote copies its bar, and a wrapped paragraph copies as separate lines instead of one
- [ ] No-wrap mode applies to code blocks and tables only; diagram text listings and long URLs in prose still wrap
- [ ] Hints and search do not look inside diagram images (placeholder rows have no text)
- [ ] Numbered search results stop at 999 matches (no numbers, `n` / `N` only). If that bites, number only the matches on screen past that count, or let a refined query bring it under
- [ ] Optional: let a search number be typed short (`7` + Enter instead of `07`) and let Backspace edit a partial number. Today's behaviour is the agreed rule (fixed width, any non-digit key cancels), so this is a change of decision, not a defect
- [ ] Open linked markdown files in scribe itself instead of handing them to the desktop app (link hints open only web and mail links and local documents or images; everything else is refused with a reason)

## Diagrams

- [ ] Full-screen diagram view with zoom and pan (`Enter` on a diagram, `+` / `-`, arrows)
- [ ] "Accurate mode": optional rendering through mermaid-cli and Chrome for official mermaid layouts (state diagrams looked tidier there; C4 did not)
- [ ] Optional text-art mode using `renderMermaidASCII` for small diagrams that fit the pane
- [ ] C4: `C4Dynamic`, `C4Deployment` and deployment nodes already parse. Remaining: placement hints (`Rel_U/D/L/R`) are parsed but drawn as plain edges; `RelIndex` order numbers are not shown; `UpdateElementStyle` and the other style macros are silently dropped
- [ ] Sixel and iTerm2 image protocols for terminals without Kitty graphics
- [ ] Diagram cache eviction, on disk and in memory: the cache under `~/.cache/scribe/` only grows, and every resize width creates a new in-memory entry and render job. Evict both, and cancel jobs for widths no longer shown
- [ ] Keep the last good image for a fence that fails to render mid-edit (needs a block identity that survives edits)
- [ ] Class and ER diagrams have no text listing: with `--no-images`, or without Kitty graphics, they show their source
- [ ] Mermaid types the renderer cannot draw (pie, gantt, mindmap, timeline, gitGraph, journey) show highlighted source
- [ ] Other picture blocks: PlantUML, D2, Graphviz `dot` fences

## Code blocks

- [ ] Line numbers in the frame gutter

## Reading

- [ ] Multiple files with `:n` / `:p` or tabs
- [ ] Show markdown images (`![alt](file.png)`) inline as Kitty images; today only a marker and the alt text are shown
- [ ] `--theme` flag with a glow-style 24-bit dark palette and a light palette (the default is the terminal's own 16 colours)
- [ ] Math blocks (`$$`) shown formatted rather than raw
- [ ] Emoji shortcodes (`:tada:`)
- [ ] Wikilinks and Obsidian callouts

## Editing

Going from reading to editing and back without leaving scribe. Step 1, the hand-off to your editor on `e`, is done (PLAN.md Phase 5). What follows is its follow-ups and the optional built-in mode.

- [ ] Step 1 follow-ups:
  - a `LESSEDIT`-style template (say `SCRIBE_EDIT='myed -l %l %f'`) for editors outside the built-in table (VS Code family, subl, zed, helix get `FILE:LINE`; everything else `+LINE FILE`). It would also cover editor wrappers, which are not recognised today: `env FOO=1 code`, `command code` and `sudo -e` get `+LINE FILE`
  - row-exact lines outside code blocks: paragraphs, list items and table rows record only their block's range, so `e` opens at the block's first line; carrying a source line per wrapped row in the layout would make every row exact
  - after the editor exits, scribe returns to where the reader was, not to where the editor's cursor ended (editors do not report it; a `+LINE` written back via a temp file is possible for vim/nvim only)
  - `e` on a mermaid image or listing opens at the fence's first line; no line-for-line mapping
- [ ] Step 2, built-in edit mode, only if step 1 is not enough (its key is open: `e` is now the hand-off): a key switches the pane to the raw markdown source (highlighted) with a cursor at the line being read; ordinary editing keys; `Esc` returns to the rendered view at the line being edited
- [ ] Decide before step 2: does `Esc` save, or is saving explicit (`Ctrl-S`) with a prompt on unsaved changes; what happens when the file changes on disk while the buffer is dirty (an agent writing the same file is the normal case here)
- [ ] Possible middle ground: edit only the block under the cursor in place (a paragraph, a list item, a table cell), which avoids building whole-file navigation

## Live reload

Change markers, jump-to-change mode (`C`) and `{` / `}` are done (Phase 6 in `PLAN.md`). Left out:

- [ ] Row-exact change markers outside code blocks: a paragraph, list item, table or front matter is marked whole, because wrapped rows record only their block's range (same limit as `e`; see Editing)
- [ ] Optionally accumulate markers across several writes until dismissed (today each change replaces them, so quick successive writes show only the last difference)
- [ ] Mark changes inside a block more finely: highlight the changed words, not only the margin
- [ ] A change that renders nothing (blank lines, a link definition) is shown like a deletion at the row below it; it could instead get its own glyph or no marker
- [ ] Footnotes are rendered at the end of the document, so `{` / `}` order follows rows, not source lines
- [ ] Reload when included images change (only meaningful once images are shown inline; see Reading)
- [ ] Watch a whole directory and switch files as they are created (agent runs writing digests)

## Platform

- [ ] tmux passthrough for images (`allow-passthrough on`), and re-upload on pane focus
- [ ] SSH: detect a remote session and prefer the text fallback unless the outer terminal is known
- [ ] Windows support: the editor is run through `sh -c`, links go to `xdg-open`, there is no clipboard tool, and the font lookup has one Windows path
- [ ] Homebrew tap or a single-file build (Node SEA) so it installs without npm
- [ ] Run Spike A (`spikes/kitty-scroll.mjs`) in a bare Ghostty window; images are confirmed only inside herdr so far

## From the code review (2026-10-01, lower priority)

Viewer:
- [ ] An edit made during the startup window (before the watcher is created) is missed until the next edit
- [ ] Wrap the watcher callback in try/catch so a layout exception becomes a status message, not an unhandled rejection
- [ ] Overlapping reads in the watcher: a slow older read can land after a newer one; the empty-file retry flag is not reset on the missing-file branch
- [ ] Fatal errors are printed inside the alternate screen and erased by the exit handler; leave the screen first

Diagrams:
- [ ] After a worker crash the queued diagrams stay `failed` and are never retried (the worker itself is restarted on the next cache miss); a worker that exits without an `error` event leaves its jobs pending forever, since there is no `exit` handler
- [ ] Add a renderer version to the cache key so translator, theme or font fixes invalidate `~/.cache/scribe/`
- [ ] Flowchart listing should show dotted and bidirectional edge styles; state listing should group composite states
- [ ] `}}` closes only one C4 boundary; non-hex theme colours produce NaN in the SVG inliner; `color-mix()` with the percentage on the second argument is not mixed

## From the code review (2026-10-02, lower priority)

The ten main findings of this review are fixed (PLAN.md, "Review fixes (2026-10-02)"). Left over:

- [ ] A combining mark after a wide character is lost when a style change sits between them (`src/style/cells.ts`)
- [ ] A large selection sent only by OSC 52 (`SCRIBE_CLIPBOARD=osc52`, or no clipboard tool) can be dropped by the terminal or multiplexer while the status still says `copied`
- [ ] A code range can have start > end on a row truncated by very deep nesting (`src/layout/index.ts`)
- [ ] SIGHUP (terminal closed) or a crash saves no position
- [ ] A terminal reply split right after its first ESC, with the halves more than 50 ms apart, still reads as Escape plus typed text (indistinguishable from a real Escape; replies split by the kernel arrive back to back)
- [ ] A held sequence dropped after 500 ms whose tail arrives later still has that tail typed (same class as the 50 ms limit above; needs a link slower than half a second mid-sequence)
- [ ] Alt-`]`, Alt-`_`, Alt-`P`, Alt-`^`, Alt-`X` start a terminal string to the key decoder: keys typed in the next 500 ms are dropped with it (Alt keys do nothing in scribe, so only the keys after one are lost)

## Engineering

- [ ] Incremental layout: re-layout only the blocks whose source changed on reload
- [ ] Startup: defer shiki until the first code block is on screen; cache compiled grammars so the highlighted second paint lands faster
- [ ] CI: run `npm test` and `npm run typecheck` on push (there is no CI configuration), and run `spikes/startup-bench.sh` over the fixture corpus there
- [ ] Add a LICENSE file: `package.json` says MIT and there is none
- [ ] Rust pivot evaluation if the performance budget in `PLAN.md` section 6 is missed
