# scribe backlog

Parked ideas and known limitations. Nothing here is scheduled; pull an item into `PLAN.md` when real use shows it matters. The list was written for the TypeScript version and carried over to the Rust one on 2026-10-29 (the TS code is at the `archive/ts-reference` tag): the port kept its behaviour, so each limitation is expected to hold in Rust too, but only the items marked so were checked again. File names point at the Rust modules.

## Next, after the port

- [ ] Memory on very large files (PLAN.md S5): a 64 MB code file peaks at 2.3 GB (37× the file; the target is under 4×) because every row keeps styled segments. Store rows as runs over the source text (PLAN.md §1, the run-based row) and style only the rows drawn
- [ ] Highlighting re-lays out the whole document when a chunk lands on screen: the first chunk of a huge code file holds keys for one layout (64 MB: ~1 s), and a large markdown file re-lays out when its code blocks finish colouring (8 MB: `j` p95 171 ms). Restyle the affected rows in place instead (off-screen chunks of a code file already wait, since M9)
- [ ] `d` / `D` refresh live while git's state changes: watch the work tree, `.git/index` and `.git/HEAD`, debounced, so a commit or an agent's new file shows without `r` (PLAN.md §6)
- [ ] Publish the first release: the cargo-dist config and release workflow are in the repository; the `v0.1.0` tag, the GitHub release and the `mszkarlat/homebrew-tap` repository are not made yet

## Navigation

All six items from the first list are done (Phase 4 in `PLAN.md`): mouse selection with copy on release, search, heading outline and `[` / `]`, no-wrap mode with per-block sideways scroll, link hints, and the remembered position. Left out or found on the way:

- [ ] Search matches only within one rendered line: a phrase split by soft-wrap is not found
- [ ] Selection is cleared by every file change or `r`, and by a re-layout that changes the line count or the width (resize, a diagram arriving); map it through source positions instead
- [ ] After a file change that adds a match above the screen, the current search match is looked up by its old ordinal in the new list, so the highlight moves back by one; carry the match by position instead
- [ ] In no-wrap mode the sideways offset of a wide block is keyed by its first source line and not remapped through the change hunks: an edit above the block loses or misplaces its offset
- [ ] Two instances quitting at the same moment lose one remembered position (read-modify-write of `positions.json` without a lock; the file itself stays intact)
- [ ] Keyboard copy without the mouse: a visual mode, `y` on the current search match, and `y` to copy the code block at the top of the screen (the reader has no "focused block" yet, so that needs a rule)
- [ ] Copy as text, not as drawn: a table copies its `│` borders (copy cells as tab-separated values), a blockquote copies its bar, and a wrapped paragraph copies as separate lines instead of one
- [ ] No-wrap mode applies to code blocks and tables only; diagram text listings and long URLs in prose still wrap
- [ ] Hints and search do not look inside diagram images (placeholder rows have no text)
- [ ] Numbered search results stop at 999 matches (no numbers, `n` / `N` only). If that bites, number only the matches on screen past that count, or let a refined query bring it under
- [ ] Optional: let a search number be typed short (`7` + Enter instead of `07`) and let Backspace edit a partial number. Today's behaviour is the agreed rule (fixed width, any non-digit key cancels), so this is a change of decision, not a defect
- [ ] Open linked markdown and text files in scribe itself instead of handing them to the desktop app: the registered app is whatever the system has (an editor, or a markdown app with its own HTML handling), and on Linux generic `xdg-open` may type a `.txt` file by content and give an HTML body to the browser as `file://` (link hints open only web and mail links and local documents or images; everything else is refused with a reason)

## Diagrams

- [ ] Full-screen diagram view with zoom and pan (`Enter` on a diagram, `+` / `-`, arrows)
- [ ] "Accurate mode": optional rendering through mermaid-cli and Chrome for official mermaid layouts (state diagrams looked tidier there; C4 did not)
- [ ] Optional text-art mode using `renderMermaidASCII` for small diagrams that fit the pane
- [ ] C4: `C4Dynamic`, `C4Deployment` and deployment nodes already parse. Remaining: placement hints (`Rel_U/D/L/R`) are parsed but drawn as plain edges; `RelIndex` order numbers are not shown; `UpdateElementStyle` and the other style macros are silently dropped
- [ ] Sixel and iTerm2 image protocols for terminals without Kitty graphics
- [x] Diagram cache eviction on disk (2026-10-16: pruned to 256 images / 200 MB, least recently used first)
- [ ] A render that is running when its width is superseded (a drag-resize) still finishes before the current width's render starts; only queued renders are dropped
- [ ] Keep the last good image for a fence that fails to render mid-edit (needs a block identity that survives edits)
- [ ] Class and ER diagrams have no text listing: with `--no-images`, or without Kitty graphics, they show their source
- [ ] Mermaid types the renderer cannot draw (pie, gantt, mindmap, timeline, gitGraph, journey) show highlighted source
- [ ] Other picture blocks: PlantUML, D2, Graphviz `dot` fences

## Code blocks

- [ ] Line numbers in the frame gutter (most useful for whole-file code views such as shell scripts)

## Other files

- [x] More languages by extension: any extension shiki knows, plus Dockerfile, Makefile and CMakeLists.txt by name (2026-10-21)
- [x] A file over 128 KB was shown plain; the Rust version highlights any size on its own thread (2026-10-29)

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

Change markers, jump-to-change mode (`J`, was `C`) and `{` / `}` are done (Phase 6 in `PLAN.md`). Left out:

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
- [ ] Confirm the images in a bare Ghostty window; they were checked inside herdr and Ghostty with herdr

## From the code review (2026-10-01, lower priority)

Viewer: the four items listed here (the startup-window edit, layout exceptions in the watcher callback, overlapping reads, fatal errors under the alternate screen) were fixed in the 2026-10-16 review.

Diagrams (the worker crash and cache version items were fixed on 2026-10-16):
- [ ] Flowchart listing should show dotted and bidirectional edge styles; state listing should group composite states
- [ ] `}}` closes only one C4 boundary; `color-mix()` with the percentage on the second argument is not mixed (non-hex colours no longer produce NaN: `blend` returns them unchanged)

## From the code review (2026-10-02, lower priority)

The ten main findings of this review are fixed (PLAN.md, "Review fixes (2026-10-02)"). Left over:

- [ ] A combining mark after a wide character is lost when a style change sits between them (`src/style/cells.rs`)
- [ ] A large selection sent only by OSC 52 (`SCRIBE_CLIPBOARD=osc52`, or no clipboard tool) can be dropped by the terminal or multiplexer while the status still says `copied` (a clipboard tool that is missing or fails is reported since 2026-10-16)
- [ ] A code range can have start > end on a row truncated by very deep nesting (`src/layout/mod.rs`)
- [ ] A crash saves no position (SIGHUP does, since 2026-10-16)
- [ ] A terminal reply split right after its first ESC, with the halves more than 50 ms apart, still reads as Escape plus typed text (indistinguishable from a real Escape; replies split by the kernel arrive back to back)
- [ ] A held sequence dropped after 500 ms whose tail arrives later still has that tail typed (same class as the 50 ms limit above; needs a link slower than half a second mid-sequence)
- [ ] Alt-`]`, Alt-`_`, Alt-`P`, Alt-`^`, Alt-`X` start a terminal string to the key decoder: keys typed in the next 500 ms are dropped with it (Alt keys do nothing in scribe, so only the keys after one are lost)
- [ ] A terminal that honours `?1002h` but not `?1006h` sends X10 mouse reports (`ESC [ M` plus three raw bytes), which decode as a dropped reply followed by typed keys; such terminals are rare and unconfirmed
- [ ] An arrow key split across reads with more than 50 ms between the halves (a slow ssh link) decodes as Escape plus typed text

## Engineering

- [ ] Parsing has no time limit: remark was super-linear on a list nested 2,000 deep or 100k flat items; comrak has not been timed on that corpus yet. Time it, and cap the document size or parse off the main thread if it is slow
- [ ] Mermaid fences ignore no-wrap mode: the source still wraps with `↳` while other code blocks keep their width

- [ ] Incremental layout: re-layout only the blocks whose source changed on reload
- [x] CI: `.github/workflows/ci.yml` runs fmt, clippy, the tests, a release build and the pseudo-terminal smoke test on ubuntu and macOS; the benchmark suite (`bench/bench.py`) is not run there

## Security, deferred (review of 2026-10-16)

- [ ] The path handed to `open` is checked and then opened a moment later; a local attacker racing in a writable directory could swap it for a directory or bundle in between (re-check right before the spawn, or accept)
- [ ] Transmit only the images near the viewport: every image the layout shows is sent in one frame, so a document with dozens of multi-megabyte diagrams builds a very large string at paint (bounded today by the 8 MB per-image cap)
- [ ] A FIFO or device named as the document, or swapped in under the watcher, blocks a read for ever (`stat` and refuse anything but a regular file). Browse mode and `r` while browsing already refuse them (`explorer/load.rs`)
- [ ] Invisible characters (zero-width joiners, U+FEFF, U+00AD) still pass through and ride along in copied code; cosmetic, since the bidi controls are now stripped

## From the second code review (2026-10-16, lower priority)

- [ ] Highlighting blocks skipped by the per-layout budget stay plain until the next re-layout; schedule one when the budget was hit
- [ ] A fence that appears twice in one layout at two widths (nested in a list) makes the queue's stale-width drop discard each other's job; it converges, but wastes renders
- [ ] The outline and README key table do not mention Backspace and Ctrl-U in the `/` prompt, or j/k/Enter/q inside the outline
- [ ] `top_position()` drops the anchor's `lead`, so a session that ends with a blank separator row at the top reopens one row lower
- [ ] tests/fixtures holds documents from other projects (architecture.md, readme-*.md); confirm they can be public before the repository is
- [ ] Browse mode: follow mode stays on (or paused) across file switches; decide whether a new file should reset it
- [ ] Browse mode: at a window height of 2 rows or less, the explorer shows only its header (the cursor is not visible)
- [ ] Browse mode: the explorer does not watch folders; `r` in the explorer reads them again
- [ ] Find a file: files inside submodules and nested repos are not listed (git does not list them); walk those folders, or run `git ls-files` in each
- [ ] Find a file: matches are in path order; rank names that start with the query, or match exactly, first
- [ ] `c` sends the whole file as one OSC 52 write: megabytes of base64 for a large file, which tmux and some terminals truncate or stall on (the clipboard tool still gets it). Send OSC 52 only below a size limit when a tool exists

## From the review of 2026-10-30 (Rust, lower priority)

Five Opus reviewers by area and an Argon security review; everything high and medium is fixed (PLAN.md §10, "Review 2026-10-30"). Left, each checked against the code:

- [ ] A file name or argument that is not UTF-8 (Linux): arguments are refused with a message, and tree entries carry a lossy name, so such a file shows as missing. Carry `OsString` paths through `args`, `explorer::tree` and the listings
- [ ] crossterm takes a new snapshot of the terminal mode each time raw mode is entered: an editor or shell that exits leaving the terminal odd (echo off) makes that the mode restored on quit. Take one snapshot when scribe starts
- [ ] Alt-`[`, Alt-`O` and the Alt keys that start a terminal string (`]`, `_`, `P`, `^`, `X`) swallow the keys typed in the next 500 ms; an X10 mouse report (no `?1006`) types its three bytes
- [ ] With neither `$XDG_CACHE_HOME` nor `$HOME` set, the diagram cache and the positions file fall back to the working folder; use no disk cache then
- [ ] On Linux, after scribe's binary is replaced (an upgrade) while it runs, the diagram worker cannot be started (`current_exe` names a deleted file); exec `/proc/self/exe`
- [ ] A panic leaves images placed on the terminal (the panic path writes no delete-all)
- [ ] A failure while pruning the diagram cache is reported as "not written" although both files were written; make pruning best effort
- [ ] Indented code blocks and unclosed fences: the reading anchor maps the borders and the first / last code row to the same line, so a reload or resize can move the reader a row
- [ ] `! server &` without a redirect keeps the prompt "running" until the server exits (the job holds the output pipes), and Esc stops the server with the group
- [ ] Positions are keyed by `std::path::absolute` (keeps `..`, no symlinks): `scribe ../docs/x.md` and `scribe x.md` remember separately; canonicalise. Two instances quitting together can lose one entry (no lock)
- [ ] A file removed from the index with `git rm --cached` and ignored is listed as deleted only, and shown from HEAD instead of from disk; check the disk before treating it as deleted
- [ ] Widths under 14 columns lay out 14 wide (the content width has a floor of 10 plus margins)
- [ ] A lone CR in a code file starts a new row, so rows drift from git's line numbers; drop it (or show it) in `parse_code`
- [ ] Highlighted rows replace the source text without a check; use a row only when its text equals the source line
- [ ] Any change in the shown file's folder (a `.swp` write) makes the watcher read the file again; stat first
- [ ] A relative link with `:` before any `/` (`notes:v2.md`) is read as a URL scheme, and a file named with `?` cannot be linked
- [ ] The file named on the command line is read as given: a FIFO there blocks (before the screen is entered; Ctrl-C works). Kept, since `scribe <(cmd)` passes a pipe

