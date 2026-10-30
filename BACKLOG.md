# scribe backlog

Known limitations and parked ideas. Every item was checked against the code on 2026-10-30; fixed and stale ones were removed. Risks come first, most severe on top.

## Risks

- [ ] **A terminal reply split by more than 50 ms is typed as keys** (`term/input.rs`). Only the startup probe asks the terminal anything, but if a reply's first ESC arrives apart from the rest (an ssh retransmit), its bytes run as keys: an OSC 11 reply on a light theme types `e` and starts the editor; an OSC 10 reply types `f` then a digit and opens a link from the document without asking; a DA1 reply types `c` and overwrites the clipboard. Fix: ignore keys while a probe reply is outstanding, or treat the bytes after a lone ESC during the probe as a reply.
- [ ] **Alt-`]`, Alt-`_`, Alt-`P`, Alt-`^`, Alt-`X` swallow every key until the next Esc**, including `q` and Ctrl-C (they start a terminal string to the decoder). Alt-`[` and Alt-`O` swallow one key.
- [ ] **X10 mouse reports are typed as keys**: a terminal that honours `?1002h` but not `?1006h` sends `ESC [ M` plus three bytes, read as keys (a click in column 81 types `q` and quits, column 70 types `f`, column 1 opens `!`). Such terminals are unconfirmed. Fix: skip the three bytes after `ESC [ M`.
- [ ] **A file untracked with `git rm --cached` and ignored** is listed in `d` / `D` as `D`, which is right for the commit, but the status line says "deleted in the work tree" and `e` refuses to open it, although it is on disk. Keep `D`; fix the message and `e`.
- [ ] **Memory on very large files** (PLAN.md S5): a 64 MB code file peaks at 2.3 GB (37× the file; target under 4×), piped 1.3 GB, because every row keeps styled segments. Store rows as runs over the source text and style only the rows drawn.
- [ ] **Highlighting re-lays out the whole document** when a chunk lands on screen: keys wait for one layout on the first chunk of a huge code file (64 MB: ~1 s), and a markdown file with many code blocks re-lays out as they colour (4 MB: `j` p95 58 ms, search 197 ms; 8 MB: `j` p95 493 ms). Restyle the affected rows in place; incremental layout on reload is the same work.
- [ ] **Highlight cache thrash (unverified)**: `ui/highlights.rs` keeps 1,024 blocks, oldest out first. A document with more distinct code blocks may keep evicting, re-requesting and re-laying out. Write a test.
- [ ] **Live reload got slower**: an append on disk to the frame showing it takes 32–38 ms (`bench/bench.py --only reload`), against 3.2 ms on 2026-10-29 with the same fixture; the S8 target is 30 ms. Not caused by the fixture change (the old fixture measures 38 ms too). Likely one of the 2026-10-30 review fixes to the watcher (stale events, vim-style saves); bisect from `3d0a33b` to now.
- [ ] Any change in the shown file's folder (a `.swp` write) re-reads the whole file; identical content is dropped, so only the cost shows (a 64 MB file next to a busy folder). Stat first.
- [ ] The file named on the command line is read as given, so `scribe /dev/zero` reads until memory runs out. Kept on purpose for `scribe <(cmd)`; every other read goes through `read_regular`.
- [ ] With neither `$XDG_CACHE_HOME` nor `$HOME` set, the diagram cache and positions file fall back to the working folder, where a planted PNG could replace a diagram. Use no disk cache then.
- [ ] Not stripped from documents: zero-width characters, U+FEFF, U+00AD, and the bidi marks U+200E, U+200F, U+061C. They ride along in copied code.
- [ ] The path handed to `open` is checked, then opened a moment later; an attacker with write access to the folder could swap it in between.

## Correctness, lower risk

- [ ] Terminal: an arrow key split by more than 50 ms reads as Escape, `[`, `A`. crossterm snapshots the terminal mode on each entry to raw mode, so an editor or shell that exits leaving it odd makes that the mode restored on quit; take one snapshot at start. A crash saves no position.
- [ ] Clipboard: with no clipboard tool, OSC 52 sends up to 1 MB and the status says `copied` without confirmation.
- [ ] Positions are keyed by `std::path::absolute` (no symlinks, `..` kept), so `scribe ../docs/x.md` and `scribe x.md` remember separately; and two instances quitting together can lose one entry (no lock).
- [ ] The reading anchor: `top_position()` drops the anchor's `lead` (a blank row at the top reopens one row lower); indented code blocks and unclosed fences map the border and first code row to the same line, so a reload or resize can move the reader a row.
- [ ] Rows outside code blocks map to their block's first line: `e` opens a paragraph at its start, change markers mark a paragraph, list item or table whole, and `{` `}` follow rows (footnotes are last). A change that renders nothing is shown like a deletion.
- [ ] Search matches within one rendered line only: a phrase split by soft-wrap is not found. After a change that adds a match above the screen, the current match moves back by one.
- [ ] Selection is cleared by every file change, `r`, and any re-layout that changes the line count or width.
- [ ] In no-wrap mode a wide block's sideways offset is keyed by its first source line and not remapped through change hunks.
- [ ] Editor wrappers (`env FOO=1 code`, `command code`, `sudo -e`) get `+LINE FILE`, which they misread. A `SCRIBE_EDIT='myed -l %l %f'` template would cover them.
- [ ] A lone CR in a code file starts a new row, so `e`'s line drifts from the editor's (`d` is unaffected).
- [ ] A relative link with `:` before any `/` is read as a scheme; only `http`, `https` and `mailto` are opened, so `https:notes/v2.md` opens a web link.
- [ ] A file name or argument that is not UTF-8 (Linux): arguments are refused, tree entries carry a lossy name and show as missing. Carry `OsString` paths.
- [ ] On Linux, after scribe's binary is replaced while it runs, the diagram worker cannot start (`current_exe` names a deleted file); exec `/proc/self/exe`.
- [ ] A failure while pruning the diagram cache is reported as "not written" although both files were, and stops the rest of the prune.
- [ ] A diagram render running when its width is superseded finishes first (up to the 20 s deadline); a fence shown at two widths in one layout wastes renders.
- [ ] Every image in use is sent in one frame; after `e` that can be many 8 MB images at once. Send only those near the viewport.
- [ ] A combining mark after a wide character is lost when a style change sits between them (`style/cells.rs`).
- [ ] `! server &` without a redirect keeps the prompt "running" until the server exits, and Esc stops the server.
- [ ] Browse mode: follow mode stays on across file switches; under 3 rows the explorer shows only its header; folders are not watched (`r` reads them again); `d` / `D` do not refresh while git's state changes.
- [ ] Widths under 14 columns lay out 14 wide.
- [ ] Help and README miss Backspace and Ctrl-U in the `/` prompt, and `j` `k` `Enter` `q` in the outline.

## Ideas

- Reading: several files (`:n` / `:p` or tabs); inline markdown images as Kitty images; a `--theme` with 24-bit palettes; math blocks; emoji shortcodes; wikilinks and Obsidian callouts; open linked markdown in scribe itself.
- Navigation: keyboard copy (a visual mode, `y` on a search match or code block); copy tables as tab-separated cells and wrapped paragraphs as one line; no-wrap for diagram listings and long URLs; short search numbers (`7` + Enter); numbers past 999 matches; hints and search inside diagrams.
- Code: line numbers in the gutter.
- Find a file: list files in submodules and nested repos; rank names that start with the query first.
- Diagrams: full-screen view with zoom and pan; keep the last good image while an edit fails to render; text listings for class and ER diagrams (they and pie, gantt, mindmap, timeline, gitGraph, journey show plain source); dotted and bidirectional edges in flowchart listings, composite states grouped; C4 `}}` closing one boundary only, `RelIndex` numbers and style macros dropped; Sixel and iTerm2 protocols; tmux passthrough; PlantUML, D2, Graphviz.
- Live reload: accumulate markers across writes; mark changed words; watch a folder and switch to new files.
- Editing: return to the editor's cursor line (vim / nvim only); a built-in edit mode, or editing one block in place. Decide first whether `Esc` saves and what happens when the file changes on disk while the buffer is dirty.
- Platform: detect SSH and prefer text listings; Windows (`sh -c`, `xdg-open`, no clipboard tool, one font path).
- Release: see `TODO.md`.
