# scribe implementation plan

A terminal markdown reader in the spirit of glow, with three things glow lacks: rendered mermaid diagrams (including C4 and state diagrams), code blocks that read as blocks, and live reload of the file on disk.

Status: all phases (0 to 3) implemented, 2026-09-30; Phase 4 (navigation) implemented 2026-10-01; Phase 5 (editing handoff, `e`) implemented 2026-10-01; Phase 6 (change markers and jump to change, `C` `{` `}`) implemented 2026-10-01. Spike A passed in a herdr pane (graphics query OK, cell size 10×21 px, image scrolls with text); see `spikes/SPIKE-A.md`. What is planned next is in `TODO.md`; parked ideas and known limitations are in `BACKLOG.md`.

---

## 1. What was decided, and why

These came out of research and the review questions. Change one by editing this section, not by drifting in code.

| # | Decision | Why |
|---|---|---|
| D1 | **TypeScript, one Node process, no external programs.** | The only stack where markdown styling, syntax highlighting, diagram layout, rasterising and image display all ran in-process in the spikes. It is also the language of your other projects. Rust is the recorded pivot if performance becomes a problem (section 9). |
| D2 | **No TUI framework.** The viewer draws directly to the terminal. | A reader is a pager: pre-render the document into lines, show one screenful, redraw on scroll. That needs raw mode, the alternate screen, key parsing and resize handling, nothing more. Ink redraws its whole tree per update and is a poor fit for long scrolling documents. |
| D3 | **Diagrams are images first, structured text second.** | Text-art renderers were tested on the example-project architecture file: one silently dropped 8 of 17 state transitions, the other produced 152-column spaghetti. Images through the Kitty graphics protocol render correctly. The fallback is an always-correct listing (states and labelled transitions), never tangled box art. |
| D4 | **`beautiful-mermaid` renders diagrams in-process; C4 is translated to a flowchart first.** | Measured on your file: state diagram source to PNG in ~170 ms, C4 container in ~56 ms, all edges present. The library has no C4 support, but a C4-to-flowchart translation rendered cleaner than official mermaid's own C4 output. |
| D5 | **Images use Kitty Unicode placeholders.** | Placeholder cells are ordinary text to the viewer, so images scroll with the document and survive partial visibility. Ghostty supports them; herdr passes them through only with its experimental `kitty_graphics = true`, which you will enable. |
| D6 | **Live reload keeps your reading position; `F` toggles follow mode.** | Default is "stay put, show an updated marker". Follow mode jumps to the end on every change, like `tail -f`. Amended 2026-10-01 (Phase 6): a third behaviour, `C` jump to change, mutually exclusive with `F`; in every mode the changed rows are marked in the left margin until the next change or `Esc`. |
| D7 | **Code blocks are framed boxes with a language label.** | The one code-block complaint was that blocks don't stand out. |
| D8 | **MVP first: `scribe FILE.md` that renders every markdown construct correctly.** | Diagrams and live reload follow in their own phases. Everything else lives in `TODO.md`. |
| D9 | **Markdown parsing via `remark` (mdast) with GFM.** | CommonMark-compliant, well-tested, and a syntax tree is the natural input for a layout engine. Parse of your 79-block architecture file: 20 ms. |
| D10 | **Syntax highlighting via `shiki` with the JavaScript regex engine, languages loaded on demand.** | TextMate grammars (editor-grade accuracy) without WASM. Import and init: 17 ms; first highlight of a language: ~100 ms, which happens after first paint. |
| D11 | **Code blocks soft-wrap with a `↳` continuation marker by default.** Phase 4 adds an opt-in no-wrap mode (`w`) in which code blocks and tables keep their natural width and scroll sideways. | Review answer, 2026-09-30: acceptable for v1. Amended 2026-10-01: soft-wrap stays the default, horizontal scroll is a toggle. |
| D12 | **Mermaid fences show highlighted source until Phase 3.** | Review answer: nothing is lost before diagrams land, and the mermaid grammar in shiki already makes the source readable. Lines from these fences carry `kind: 'diagram'` so Phase 3 can find them. |
| D13 | **Theme uses the terminal's own 16 colours, not glow's 24-bit palette.** | Review answer: the reader should match whatever Ghostty theme is active. shiki's scope matching is kept by giving it a theme of sentinel colours that decode to palette indices (`src/highlight.ts`). A glow-style 24-bit theme is a `BACKLOG.md` item. |
| D14 | **Quitting is `q` or `Ctrl-C` only; `Esc` never quits.** `Esc` with nothing to dismiss leaves the reader open and shows `press q to quit`. SIGINT and SIGTERM still quit. | Owner's decision, 2026-10-02. `Esc` is the universal "dismiss" key and now does only that, so an extra press never closes the reader by surprise. It also removes the double-`Esc` hazard of a future built-in edit mode (`Esc` `Esc` would have left edit mode and then quit). |

---

## 2. Architecture

```
scribe FILE.md
   │
   ▼
┌────────────┐   mdast    ┌──────────────┐   Line[]   ┌────────────┐   ANSI   ┌──────────┐
│  document  │ ─────────▶ │    layout    │ ─────────▶ │   viewer   │ ───────▶ │ terminal │
│ load+parse │            │ blocks→lines │            │ pager loop │          │          │
└────────────┘            └──────────────┘            └────────────┘          └──────────┘
      ▲                          │                          ▲
      │ change                   │ mermaid fences           │ keys, resize
┌────────────┐            ┌──────────────┐            ┌────────────┐
│   watch    │            │   diagram    │            │    term    │
│ fs events  │            │ svg→png→kitty│            │ raw mode…  │
└────────────┘            └──────────────┘            └────────────┘
```

Everything is one process. The only I/O is the file, the terminal, and a render cache on disk.

### 2.1 Modules

| Module | Responsibility |
|---|---|
| `cli` | Argument parsing. If stdout is not a TTY, print the rendered document and exit (pipe-friendly, like `glow -p` off). |
| `document` | Read the file, parse with remark + GFM into mdast. Tolerant of half-written files (an unclosed fence parses as a code block to EOF). |
| `layout` | Walk mdast, produce `Line[]`. Each line is a styled string plus metadata: source line range, block id, kind. Handles width, wrapping, indentation, nested lists, tables, quotes, framed code. |
| `style` | Theme: colours and decorations per element, drawn from the terminal's own 16 colours so it matches any terminal theme (decision D13). |
| `highlight` | shiki wrapper. Languages loaded lazily; unknown language renders plain. |
| `term` | Raw mode, alternate screen, synchronised output, key decoding (arrows, vi keys, page keys), resize, capability queries (cell pixel size, Kitty graphics probe). |
| `viewer` | State: top line, follow flag, last update time. Redraws the visible slice. Status bar. |
| `watch` | Watches the file; debounced re-parse; position anchoring by source line. |
| `diagram` | Detects mermaid fences, translates C4, renders SVG, inlines CSS variables, rasterises to PNG, encodes Kitty placeholders, or produces the structured-text fallback. Content-hash cache. |

### 2.2 The line model

`layout` produces an array of lines once per (document, width). A line carries:

- `text`: the final ANSI string, already padded or wrapped to width
- `source`: the mdast position (start line, end line) it came from
- `block`: an id shared by all lines of one block (so a diagram or code block can be found from any of its rows)
- `kind`: `text | code | table | diagram | heading | rule …`

Scrolling shows `lines[top .. top+height]`. Resizing re-runs layout. Live reload re-runs parse and layout and then searches the new lines for the old top line's `source` to keep the position.

Diagram blocks occupy `ceil(image_height_px / cell_height_px)` lines of placeholder cells; the image itself is transmitted once per (hash, width) and referenced by id.

---

## 3. Phases

Each phase ends with something you can run. Sizes are relative, not dates.

### Phase 0: two spikes (small)

Retire the two risks that decide whether the later phases are viable, before writing the reader.

**Spike A: images inside herdr.** A throwaway script that enters the alternate screen, transmits a PNG with Kitty placeholders, prints it across a scrolling region and lets you scroll it with j/k. Run it in a bare Ghostty window, then in a herdr pane with `kitty_graphics = true`.

Exit: a written note of what worked where. If herdr fails, Phase 3 ships the text fallback inside herdr and images only in bare Ghostty; the rest of the plan is unchanged.

**Spike B: startup budget.** Measure `scribe FILE.md` time-to-first-paint with all libraries loaded, on the example-project architecture file. Measured so far on your machine: Node 20 ms, remark 27 ms, shiki 17 ms, parse 20 ms, first highlight 102 ms. Target: under 200 ms to first paint, with highlighting allowed to land in a second paint.

### Phase 1: MVP, `scribe FILE.md` (large)

The basic reader that handles every markdown construct properly.

Rendering, all through `layout`:
- Headings (six levels, distinct styling, not just size since terminals have none)
- Paragraphs with word wrap; inline emphasis, strong, strikethrough, inline code, links (text plus dimmed URL), images (alt text plus URL), hard and soft breaks
- Ordered, unordered and task lists, nested to any depth, with correct continuation indent
- Blockquotes, nested, including GFM alerts (`> [!NOTE]`)
- Tables: column widths from content, cell wrapping when the table is wider than the pane, alignment, box-drawing borders
- Fenced and indented code: framed box, language label in the frame, syntax highlighting, soft-wrap with a continuation marker, or no-wrap mode (`w`) with sideways scrolling
- Thematic breaks, HTML blocks (shown dimmed, verbatim), footnotes, YAML front matter (shown as a compact header), autolinks
- Mermaid fences: in this phase, a framed source block like any other code block, so nothing is lost before Phase 3

Viewer:
- Keys: `j/k` and arrows, `d/u` half page, `space/b` page, `g/G`, `q`. Mouse wheel via SGR mouse mode.
- Resize re-layouts and keeps position.
- Status bar: file name, position percentage, help hint.
- Non-TTY stdout prints the rendered text and exits.

Tests (vitest):
- **No-dropped-text invariant.** For every fixture, every text node in the mdast appears in the rendered output. Run over the CommonMark spec examples and the GFM examples as inputs. This is the mechanical meaning of "works across all markdown formats".
- **Snapshot tests** at fixed widths (40, 80, 120) for a fixture set: your architecture file, README files from your other projects, and hand-written edge cases (deep nesting, wide tables, CJK and emoji width, very long words, empty blocks).
- **Width invariant.** No rendered line exceeds the target width, measured with a wide-character-aware width function.

Exit: opens the example-project architecture file, the CommonMark spec, and your other projects' READMEs without dropped text, crashes or lines past the right edge.

### Phase 2: live reload (medium)

- Watch the file (chokidar, which copes with editors that write via rename) with a 50 ms debounce.
- On change: re-parse, re-layout, restore position by source line, show `updated HH:MM:SS` in the status bar briefly.
- `F` toggles follow mode: jump to the end on each change. Scrolling up in follow mode pauses it until `F` again.
- Half-written files must never crash the viewer or blank the screen; the last good render stays until the new one succeeds.

Exit: `scribe TODO.md` in one pane while an agent or editor writes the file in another; the view updates in place without losing position, and follows the end when asked.

Implemented in `src/watch.ts` (chokidar with `atomic` rename handling, 50 ms debounce, an identical write is ignored, and an empty read gets one 150 ms retry so truncate-then-write editors never blank the screen) and `Viewer.update()`. `python3 test/tui-smoke.py` exercises the whole path in a pseudo-terminal: append while reading (position kept, `updated HH:MM:SS` shown), `F` (jumps to the end and keeps following), scroll up (follow paused), empty-then-rewrite.

### Phase 3: diagrams (large)

- Detect mermaid fences and the diagram type from the header.
- **C4 translator:** `C4Context`, `C4Container`, `C4Component` to a flowchart: `Person`, `System`, `System_Ext`, `Container`, `ContainerDb`, `SystemDb` and friends become nodes with multi-line labels (name, technology in brackets, description); `Boundary` and `Container_Boundary` become subgraphs; `Rel`, `Rel_Back`, `BiRel` become labelled edges. External elements get a muted style.
- **Render:** `renderMermaidSVG` → inline the CSS variables and `color-mix()` values (spiked; ~60 lines) → `@resvg/resvg-js` to PNG at a scale that fits the pane width in pixels (cell size from the terminal's `CSI 16 t` query, fallback 8×16).
- **Display:** Kitty graphics transmit with Unicode placeholders; `diagram` lines in the line model. Capability probe at startup with a short timeout; `--no-images` flag.
- **Fallback** when images are unavailable or the diagram fails to render: a structured listing. State diagrams: transitions grouped by source state with aligned arrows and labels. Flowcharts: nodes then edges. C4: elements grouped by boundary, then relationships. Sequence: one line per message. Always correct, never tangled.
- **Cache:** in memory by content hash, and on disk under `~/.cache/scribe/` so re-opening a document is instant.
- Live reload interacts here: a diagram whose source hasn't changed is not re-rendered; a fence that is mid-edit and fails to parse keeps its last good image.

Exit: the example-project architecture file shows all three diagrams as images in Ghostty and (if Spike A passed) in a herdr pane, and shows the structured listing under `--no-images`.

Implemented in `src/diagram/` and `src/term/caps.ts`. Notes from the build:
- beautiful-mermaid decodes no entity codes (`#gt;` stays literal) and a `]` or `)` inside a label ends the node; the translator swaps those characters for `‹ ›`. It ignores `stroke-dasharray`, so external elements get a muted fill and stroke blended from the terminal's own colours instead of a dashed border.
- Colours come from the terminal: the probe asks `OSC 10`/`OSC 11` for the foreground and background alongside the Kitty graphics query and `CSI 16 t`; a `DA1` request at the end marks when all replies are in, so a silent terminal costs only the 400 ms timeout. The probe runs after the first paint, so it never delays it.
- Rendering runs in a worker thread (`src/diagram/worker.ts`); scrolling never stalls. Layout treats a diagram as `pending` (highlighted source shown) until the worker reports, then re-lays out and paints.
- Images are sized to the diagram's natural width in CSS px, one px per terminal px, capped at the pane width, and rasterised at 2× the cell box for high-density displays. Images no longer referenced by the layout are deleted from the terminal; all are deleted on quit.
- Confirmed in the real terminal on 2026-10-01: `scribe spikes/visual-check.md` shows the diagrams as images in a herdr pane. Two probe bugs had to be fixed first, both invisible to the simulated terminal of the time: the graphics query carried `q=1` (which suppresses the OK reply), and the probe's timer lost to the highlight pass blocking the event loop. The smoke test's fake terminal now honours quiet flags and has a slow-reply phase.
- Deviation: a fence that fails to render mid-edit shows the text listing with the error, not its last good image. Keeping the last image would need a block identity that survives edits; recorded in `BACKLOG.md`.

### Phase 4: navigation (medium)

The six navigation items from `TODO.md`. Design decisions and why:

- **Pure pieces in `src/nav/`, wiring in the viewer.** Selection text, search, search-result numbers, outline, link hints, row overlays, clipboard and saved positions are functions over `Line[]` with unit tests; `viewer.ts` holds the modes (`normal`, `help`, `search`, `outline`, `hints`) and routes keys and mouse events by mode, so an open prompt never triggers normal keys.
- **The line model carries what navigation needs, instead of re-parsing ANSI.** `Line` gained optional `heading` (level and text taken from mdast, so a heading with a link does not list its URL), `links` (URL and cell range), `code` (the cell range of the code inside a frame, excluding the right padding) and `scrollFrom` (no-wrap only). Link targets ride on `Style.href`, because wrapping and truncation rebuild segments from text and style; `sameStyle` ignores it, so rendering and every snapshot are unchanged.
- **One cell-accurate helper for all overlays** (`src/style/cells.ts`): a line is parsed into one entry per column (a wide character's second column is a filler), each remembering its active SGR. Restyling a range appends an overlay SGR on top of the existing style; slicing replaces a split wide character with a space. Search highlights, selection, hint labels and horizontal clipping all go through it, applied in document columns before clipping. Image placeholder rows are never touched (an overlay would break the colour that carries the image id).
- **Selection** uses button-event tracking (`?1002h`, SGR). It is held as document positions (line index, cell column), so it survives scrolling. Dragging onto the top row or the status bar auto-scrolls on a 50 ms timer, because terminals only report motion. On release it is copied through OSC 52 and through `pbcopy` / `wl-copy` / `xclip`, since multiplexers often block OSC 52 (`SCRIBE_CLIPBOARD=osc52` turns the tool off; the smoke test uses that). Inside frames only the code range is copied, and `↳` continuation rows are re-joined, so a selection pastes as code. A plain click clears; double and triple clicks select a word and a line. A re-layout that changes the line count clears the selection, because its line indices would point at other text.
- **Search** is case-insensitive substring matching over each line's visible text, in cells. It is recomputed in `relayout()`, so resize, reload, the highlight pass and diagrams arriving all refresh it. Case folding keeps string length so indices still map to cells. Matches do not span soft-wrapped lines (`TODO.md`).
- **No-wrap is per block.** Code blocks and tables are laid out at natural width (no `truncateSegments`, no stacked table fallback, no frame narrowing), and the viewer clips them between `scrollFrom` (margin plus list or quote prefix, which stay put) and the right margin, where `‹` / `›` show that content continues. Offsets are kept per block, keyed by source line, because each wide block has its own overflow. `h` / `l` act on the topmost wide block on screen; a horizontal wheel acts on the block under the pointer. Wrap mode output is byte-identical to before.
- **Hints** number distinct URLs on screen (one number per URL), zero-padded to a common length so a number is complete without Enter. `#anchor` links jump to the heading with that GitHub-style slug; relative paths resolve against the document's directory; everything goes to `open` / `xdg-open` as an argument, never through a shell. (Local targets amended 2026-10-02, see "Review fixes": checked on the filesystem, and HTML, SVG and CSV are no longer opened.) `f` was freed from its old undocumented page-down alias.
- **Positions** go in `$XDG_STATE_HOME/scribe/positions.json`, one entry per absolute path, capped at 500 entries, written atomically (tmp file plus rename) right after the viewer closes and before the slower watcher and worker shutdown. Every error is swallowed. The top of the file is not stored. The read is synchronous and tiny, so the first paint already lands at the restored line.
- **`Esc`** first cancels a partly typed search number, then clears a selection or search (and closes the help box, the outline, link hints and the `/` prompt). This keeps "Esc to get rid of highlights" working without a second key. Amended 2026-10-02 (D14): with nothing to dismiss it no longer quits; it shows a transient `press q to quit` instead. `Esc` is the universal "dismiss" key and now does only that, which also removes the double-`Esc` hazard noted for a future built-in edit mode (`TODO.md`, Editing).
- **Numbered search results** (added 2026-10-01, `src/nav/numbers.ts`). While a search is active every match shows its document-order number in the cells just before it and typing it jumps there. Decisions and why:
  - Numbers are document order, so they agree with the `N/M` counter and survive scrolling; off-screen matches can be jumped to. Labels are fixed-width (`7`, `07`, `007` by count) and are exactly what is typed: like link hints, a number is complete without Enter or a timeout.
  - 1,000 or more matches get no numbers and digits jump nowhere (a digit says `use n / N to step`): four-key numbers are slower than `n`, and a screen full of them hides the text. The status appends `2,431 matches, too many to number` (thousands grouped without the locale).
  - Placement (amended 2026-10-01: the owner's rule is that the matched text stays fully visible). A label ends where its match starts: it takes the cells just left of the match, usually the space before the word; a wider label also covers the tail of the preceding text, and a match at the start of a line's content uses the left margin. It never covers a cell of any match (its own or another) and never overlaps another label. It is skipped (its number stays valid to type) when it cannot be placed under those rules, when it would start left of column 0, or when any of its cells is scrolled out of view in no-wrap mode (a half-shown number reads as a different one); the earlier match in document order wins a conflict, so of two adjacent matches only the first is labelled. The first version drew the label over the match's first cells (`1earch` for `Search`) and skipped matches narrower than the label; that rule is gone, so a one-letter match now has a label.
  - Style: black on bright magenta, bold; matches are yellow and the current one bright green, so the three never share a hue, and 16-colour backgrounds with black text read on dark and light themes alike.
  - Layering, bottom to top: match, current match, selection, number. A number inside the selection is drawn inverse, bold and underlined instead of in its colour, so selected text never looks unselected; copying uses the line's text, so the digits are never copied.
  - Jumping reuses `n`'s reveal: the match becomes current, the view scrolls only if it is off screen (to a third of the way down), and in no-wrap mode its block scrolls sideways.
  - Digits are read in normal mode only, so the `/` prompt, link hints and the outline are untouched; link-hint mode hides the search numbers. A partial number is cancelled by `Esc` (the search stays) or by any other key, which then acts normally. A re-layout recomputes matches and numbers; a partial number is dropped if the label width changes.

Deliberately left out (in `BACKLOG.md`): matches across soft-wrapped lines, keyboard selection, keeping a selection through a re-layout, no-wrap for diagram listings and prose.

### Phase 5: editing handoff (small)

Added 2026-10-01: step 1 of `TODO.md` "Editing". `e` hands the terminal to the user's editor at the line being read and comes back to the rendered view when it exits. Step 2 (a built-in edit mode) is not built; its open decisions are in `BACKLOG.md`. Decisions and why:

- **`e`, not `i`.** `i` would promise vim's insert mode inside scribe. `e` matches glow and reads as "edit". It acts in normal mode only: not in the `/` prompt, the outline or link-hint mode, and while a search number is half typed it only cancels the number. `Ctrl-E` does nothing.
- **Which editor.** `$VISUAL`, then `$EDITOR`, then `vi`. An empty or blank variable counts as unset. The variable may carry arguments (`nvim -u NONE`, `code -w`), so it is run the way git runs editors: `sh -c '<editor> "$@"' sh <args...>`. The shell splits the user's own (trusted) editor string, and the line and file are positional parameters. The file path is never pasted into the shell string, so spaces, quotes and `$` in it are harmless. The path is made absolute, so a file named `-x.md` or `+x.md` is not read as an option.
- **Arguments** (`editorCommand` in `src/nav/editor.ts`, keyed on the basename of the command word, with `NAME=value` prefixes and quotes skipped):

  | Editor | Arguments |
  |---|---|
  | default (vi, vim, nvim, nano, emacs, emacsclient, micro, kak, ...) | `+LINE FILE` |
  | `code`, `code-insiders`, `codium`, `vscodium`, `cursor` | `--wait --goto FILE:LINE` |
  | `subl`, `zed` | `--wait FILE:LINE` |
  | `hx`, `helix` | `FILE:LINE` |

  `--wait` is not added again when the user already passed `-w` or `--wait`. Current helix accepts `+N`, but older releases would open a file literally named `+12`. `FILE:LINE` works in every release, and helix checks first that no file of that literal name exists. Other editors that need another form are a `TODO.md` item (a `LESSEDIT`-style template).
- **Which line, and how precise.** It is the line of the last mouse press if a row from that source line is still on screen, otherwise the source line at the top of the screen (the first row from the top that has one). Precision follows the line model (`sourceLineAt`):
  - Inside a code block it is exact. Code rows are counted within the block (a soft-wrap continuation counts as its own line), and fence lines are told apart from an indented block by comparing the block's source span with its number of code lines. The top border maps to the opening fence and the bottom border to the closing one.
  - Elsewhere it is the first source line of the block. A paragraph, list item, table or heading row records its block's range, not which source line each wrapped row came from, so a click in the third row of a long paragraph opens at the paragraph's first line.
  - Mermaid fences use their block's first line, because image rows and listings have no line-for-line mapping.

  This compares well with the alternatives. `less` `v` passes the line in the middle of the screen, as a line of the file it is paging. glow's `e` estimates the line from the scroll percentage, which drifts wherever rendered and source lengths differ (code, tables, diagrams). scribe knows the source line of every row.
- **Suspending is a full hand-over.**
  - **Entering the editor:**
    - First, synchronously on the key, a `suspended` flag is set, so any keys after `e` in the same input chunk are dropped.
    - It waits for the capability probe to finish (up to 600 ms), so probe replies are not typed into the editor.
    - Then it deletes the images, leaves the alternate screen, turns mouse reporting off, shows the cursor and turns raw mode off.
    - It removes the stdin listener and pauses stdin. Node stops reading one tick later, so the editor starts after a `setImmediate` and gets every keystroke.
    - The editor runs in scribe's own process group, never detached, so it is in the terminal's foreground group.
  - **While it runs, nothing writes to the terminal.** `paint()`, `relayout()` and `update()` return early while suspended. That covers the message timer, the resize handler, the file watcher (its saves are picked up on return), the highlight pass, diagram `onReady` and late probe replies (`onLateCaps` → `setDiagrams`). The check in `paint()` comes before `pendingSequences()`, which marks images as sent.
  - **Ctrl-C** typed in the editor is delivered to the whole foreground group. The SIGINT handler stays installed (removing it would restore the default, which kills node) and ignores the signal while suspended. SIGTERM still quits; scribe then does not re-enter when the editor exits.
- **Coming back.**
  - **Terminal first.** It re-enters the alternate screen, turns raw mode and stdin back on, and turns the mouse back on unless `--no-mouse` was given.
  - **Content.**
    - It re-reads the file. If its bytes differ from what was read just before the hand-off, it says `edited`, otherwise `no changes`.
    - The `edited` callback in `cli.ts` re-parses, re-primes the watcher (so the same change is not reported again as `updated`) and runs the highlight pass for any new fence languages.
    - The viewer lays out for the current terminal size, which may have changed meanwhile, and puts the top back at the same source line (`indexForLine`). (Superseded 2026-10-02, see "Review fixes": the same reading anchor as every re-layout.)
    - Every diagram image is marked for re-transmission (`DiagramService.forgetTransmissions`), because they were deleted on the way out and some editors clear them too.
  - **Failures.**
    - The terminal is restored in a `finally` block, so a missing editor, a crashing editor or a failed read never leaves the terminal in cooked mode or outside the alternate screen.
    - When `sh` cannot find the command it exits 127, which gives `editor not found: "<cmd>" (set $VISUAL or $EDITOR)`.
    - Other failures give `editor "<name>" exited with status N; edited|no changes`, `... was killed (SIG...)` or `could not start editor`. These name the command's basename so the status fits; "not found" quotes the whole editor string, since the string itself is what is wrong.
    - A file deleted by the editor keeps the last render.
- **Not done.** The position is not moved to the line the editor was left at, because editors do not report it. A dirty-buffer and conflict story belongs to step 2.

### Code review, second pass (2026-10-16)

Four reviews after the security fixes, by area, with the security commit read as new code. What they found and what changed:

- **A regression of my own**: a protocol-relative link (`//host/x`) was rewritten to `https:` before the URL check, so the new `describeTarget` threw on `[x](//)` and the reader died. Links now go through one path. `mailto:` keeps `to=` and a literal `+` (RFC 6068; `URLSearchParams` would read `C++` as `C  `).
- **Character references**: `&#x202e;` and `&#x10eeee;` decode during parsing, after the source sanitiser ran, so an image alt or a fence label could still carry a bidi override or Kitty's placeholder. `parseMarkdown` now sanitises every string field of the tree as well. The GFM transforms recurse, and Node 22's stack gives out near 5,000 nested quotes: such a document is parsed as plain CommonMark, and shown as text if even that fails.
- **Layout speed**: `textWidth` memoises short non-ASCII strings (frame and border pieces were the top self-time of every profile; a 5 MB code document re-lays out 9× faster). Highlighting has a 200 ms budget per layout, the token cache is LRU, and a grammar is warmed when it loads so its first use never lands inside a paint and trips shiki's per-line limit (which did, at random, and was cached).
- **Diagram service**: the timeout budget was per process and never reset, so a `--watch` session refused every new diagram after three timeouts; it starts over when a render succeeds or when a layout no longer asks for a fence that timed out, and "not tried" is reported without an entry. A layout collects what it asks for into fresh sets that `endLayout` swaps in, so a layout that throws keeps the previous frame's images. Failed entries are kept while shown (an evicted failure was rendered, failed and laid out again, forever).
- **Paste**: a paste in progress is timed from its last chunk (2 s), not from its first byte (500 ms), and when it stalls, what arrived is the paste and the rest is still discarded. Discard mode ends after 500 ms of silence and on `flush`, so keys, Ctrl-C included, can never be swallowed for good.
- **Rendering**: a code span across a line ending is one space, a badge inside a link opens the link, footnotes referenced from definitions keep numeric order, tab stops start over at each line, a table word that spans styles counts whole.
- **Process**: the test tsconfig inherited `exclude: ["test"]`, so the typecheck had never covered the tests. `@types/node` matches `engines`. Timing budgets take a `$PERF_SLACK` factor and the mock-worker tests wait on their condition, for CI; there is a GitHub Actions workflow on Node 22 and 24.

### Security review (2026-10-16)

Three reviews over the attack surface of an untrusted document (bytes to the terminal; process spawns, files and the environment; resource exhaustion and the renderer dependencies), each finding confirmed by a script before it was fixed. Regression tests are in `test/security.test.ts`. What changed and why:

- **URLs go to `open -u`, from `/`, in canonical form** (`src/nav/links.ts`). Plain `open URL` prefers a file when the string also names one relative to the working directory (`man open`), so a cloned repository holding `https:/x.command` could make its README's `[Setup](https://x.command)` run the script with one keystroke. `-u` forces the URL reading, the working directory `/` removes the relative match, and `new URL().href` percent-encodes spaces and quotes. `mailto:` keeps only `subject`, `body`, `cc` and `bcc` (some clients have honoured `attach=`). The "opening" message names the host first, because the status line is cut at the right and `https://accounts.google.com:…@evil.example/` must not read as Google.
- **Nothing reaches the terminal unsanitised**: the file name in the status bar and in every error message (a name can contain ESC; git and tar allow it), not only the document. `sanitise` also drops the bidi embedding, override and isolate controls (a displayed URL could otherwise read reversed in terminals that apply them) and U+10EEEE, Kitty's placeholder character, which would have let a document place its own diagrams anywhere on screen (the id is the foreground colour, and headings and links use indexed colours).
- **Linear-time text handling on the UI thread.** `normaliseText` joined soft breaks with `/[ \t]*\n[ \t]*/`, quadratic in a run of blanks (100k spaces: 5 s per layout, and a layout runs on every resize and every arriving diagram); it is now a split and a hand trim. The sequence-listing arrow and the C4 element line had the same overlap. Highlighting skips blocks over 64 KB and lines over 2,000 characters and gives shiki 200 ms per line, because TextMate grammars are super-linear on crafted input (one 100 KB java line: 85 s). `--width` and `$COLUMNS` are capped at 10,000.
- **Diagram work is bounded.** Fences over 50 KB are not rendered (20 KB of bare nodes took the worker to 3 GB); the worker has a 512 MB heap limit and is respawned when it dies; after three renders hit the 20 s deadline the document's remaining diagrams are marked failed instead of pinning a core for N × 20 s; the raster budget uses the fitted drawing's aspect, not the cell box's (a thin, tall drawing bypassed it: 45 M px for 100k messages); a PNG over 8 MB is refused, since every image a layout shows is transmitted in one frame. Eviction is by the keys the last layout asked for: evicting a *failed* entry made the next layout render it again, fail again and lay out again, without end, once a document had more than 64 fences.
- **Private files are written safely** (`src/atomic.ts`, shared by the state file and the disk cache): a random temporary name created exclusively (`wx`) so a symlink planted at a predictable name is never followed, mode 0600 and directories 0700, because the state file lists every document ever read. The disk cache is pruned to 256 images and 200 MB, least recently used first.
- **Input**: a paste longer than 64 KB used to be dropped and the rest of it decoded as keys (`q`, `e`, `f` + a number); now what fits is delivered and the rest is discarded up to the end marker, across chunks. An unterminated CSI is dropped at the same 4 KB bound as other strings. In `inlineSvgVariables` the `@import` strip is scoped to `<style>` and takes the whole rule, so a label saying "@import x" no longer splices the markup up to the next `;`.
- **Deliberately unchanged**: a hint number opens a link without a confirmation step; the target is shown inline before the keystroke, and only web, mail and allowed document types can be opened. resvg reads `<image href>` from disk, but beautiful-mermaid emits no `<image>` for any input tried, and `<image>` tags are stripped before rasterising anyway.

### Review fixes (2026-10-16)

A four-part code review before the first npm release (viewer and entry, rendering pipeline, navigation, diagrams and terminal), then a simplification pass. Each fix has a regression test. The design choices:

- **A document is untrusted, so control characters are removed once, before parsing** (`parseMarkdown`). Line breaks and tabs stay, so line numbers do not move. This closes every route found: link destinations and image urls in `<…>`, fence labels, anchors quoted in status messages, and renderer error text. C1 controls (U+0080–U+009F) are removed too, since some terminals read them as 8-bit CSI/OSC. The status bar sanitises its message a second time, because messages quote link targets after decoding `%1b`.
- **Layout never overflows the stack.** Array spreads over block lines and table rows became loops (a 150,000-line code block or table crashed at the spread), the definition and fence-language walks are iterative, and block and inline nesting past 100 levels is flattened to text. The first layout, the wrap toggle and piped output report a layout failure instead of exiting; the file-change, resize, diagram-ready and highlight paths keep the last render and say so.
- **Highlight tokens are cached by language and code** (`Highlighter`, 512 blocks). Tokens do not depend on the width, yet every re-layout rendered every block again: a warm re-layout of a 2,000-line code document went from 477 ms to 44 ms.
- **The diagram worker has a deadline.** beautiful-mermaid's layout is super-linear in the edge count (0.5 s at 200 edges, 5 s at 400, never returning at 2,000), so renders go through a queue one at a time with a 20 s deadline; past it the worker is terminated and respawned and that fence shows a message. A worker crash fails only the job it was on. Queued renders of the same fence at a superseded width are dropped. Rendered images the last layout did not show are evicted past 64 entries, and rasters have a pixel budget.
- **Cache entries are validated and versioned.** A `.json` with a row count past the placeholder table made layout throw on every launch until the cache was cleared; cell counts and the PNG signature are checked on read, writes are atomic, and `CACHE_VERSION` is in every key so renderer changes invalidate old images.
- **Keys come from the terminal.** When stdin is not a terminal (`scribe f.md < /dev/null`, xargs) keys and probe replies are read from `/dev/tty`, as less does. Bracketed paste is on, so pasted text goes to the search prompt and is never run as commands. Piped output ends quietly on EPIPE.
- **Signals and errors.** SIGHUP quits and saves the position; SIGTERM or SIGHUP while the editor has the terminal quits once it is back, rather than resetting the terminal under the editor. An error that ends the pager is printed after leaving the alternate screen (`leaveAllScreens`), where it stays visible.
- **The watcher** serialises reads (an older read landing last showed stale contents), reads once when watching begins (a write between the startup read and chokidar becoming ready was missed), and reports read and watch errors by kind.
- **Simplification.** One grapheme width splitter (`splitByWidth`) replaced three copies; one source-line rule (`exactLines`) replaced two; the viewer sets the top line, reveals a line, applies new content and attaches the input stream in one place each; `cli.ts` adopts new content through one function. Test-only exports left `src`. `npm run typecheck` now covers the tests.

### Review fixes (2026-10-02)

Ten findings from a code review, each with a regression test (unit tests in `test/`, viewer behaviour in `test/tui-smoke.py`). The design choices:

- **Link targets are checked on the filesystem** (`resolveTarget` in `src/nav/links.ts`). macOS `open` follows symlinks and opens directories and app bundles whatever their name, so an allowed extension on the link's name proves nothing. A local target must pass four checks: its name has an allowed extension; `realpath` resolves it (else `target does not exist`); the real path is a regular file (else `not a regular file`, which covers directories and `.app` bundles); and the real path also has an allowed extension (else `symlink to a file type that is not opened`). The real path is what gets opened. The filesystem calls are injectable, and the tests use real temp files and symlinks. HTML, SVG and CSV left the allow-list: from `file://` the first two run the author's JavaScript, and CSV opens in a spreadsheet where cells can be formulas. Each is refused with its own reason.
- **Terminal replies are never keys** (`src/term/input.ts`, `src/term/caps.ts`). The key decoder itself parses complete APC, OSC, DCS, PM and SOS strings (ended by BEL or ESC `\`) and CSI sequences that name no key, and returns them as `reply` items. The viewer hands those to the probe and never types them, whether they arrive whole or split at any byte, before or after the probe's timeout. The probe keeps no buffer of its own, so a key pressed during the probe goes straight to the decoder.
  - Held input is bounded, measured from the first byte of the held sequence. A buffer that is exactly a lone ESC becomes Escape after 50 ms. Anything else (a partial CSI or mouse report, an unfinished string) is held up to 500 ms and then dropped whole, never typed.
  - When either timer fires, the decision waits one `setImmediate`, so input queued while the event loop was blocked is read first.
  - Known limits (`BACKLOG.md`): ESC `]`, `_`, `P`, `^`, `X` are also Alt-keys, so keys typed within 500 ms after one of them are dropped with it. A reply split right after its first ESC, with the halves more than 50 ms apart, cannot be told from a real Escape.
- **Re-layout keeps the same content at the top** (`src/nav/anchor.ts`). The anchor is the exact source line of the first sourced row at or below the top (same rules as the editor hand-off's `sourceLineAt`, computed for all rows in one pass), plus the row offset within its group: the rows of one code line (soft-wrap continuations), or the rows of any other block. On restore, an unchanged group height keeps the offset exactly. A changed height (a resize re-wraps a paragraph or restacks a table) scales the offset proportionally and clamps it to the new height. Proportional was chosen over clamped because it keeps the reader near the same text in a paragraph that grew or shrank. Blank rows between the top and that row are kept too.
  - The remembered position stores the same anchor (`line`, plus `row` and `rows` when inside a block). Old entries with only `line` still load. Only the very top is forgotten, so a position deep in a paragraph on line 1 is kept.
  - Follow mode pins to the end inside `relayout()`, after the anchor and before search matches and link hints are recomputed. It therefore holds after every re-layout: file change, diagram ready, highlight pass, resize, `r`, `w`, return from the editor. The editor hand-off now uses the same anchor instead of its own `indexForLine` step.
- **Overlays follow the view.** Link hints remember the view they were numbered for (top row, layout generation, wrap and sideways offsets). Before every frame and before a typed number is resolved they are renumbered for what is on screen, or hint mode closes when no link is left. The outline keeps the selected heading by text and level across a re-layout, not by index. Any mode other than normal ends a mouse drag (auto-scroll stopped, selection cleared, nothing copied), and a release is always processed.
- **Quitting early saves.** Every await in `cli.ts` before the viewer's `done` races it. A quit during startup goes straight to the position save and `--timing`, and no watcher or diagram worker is started after quit.
- **Arguments** are parsed in `src/args.ts`, which returns a result instead of exiting. `--width` must be a positive integer, `--` ends the options, and a second file is an error, each with exit status 2.

### Phase 6: jump to change (small)

Added 2026-10-01, from `TODO.md` "Live reload". Every content change marks the rows it touched in the left margin; a third reload behaviour, `C`, scrolls to the change; `{` / `}` step between changes. Decisions and why:

- **What changed: a real line diff, pure, in `src/nav/diff.ts`.** Lines are split as the parser sees them (CR LF and lone CR are newlines, a final newline ends the last line, so `'a\n'` vs `'a'` is no change), interned to integers, trimmed of their common prefix and suffix, and the middle goes through Myers' O(ND) algorithm. It yields the shortest edit script, so an edit at line 10 and one at line 900 are two hunks. Measured on 10,000 lines with 26 scattered edits, a deletion and an insertion: about 1 ms (median of 11 runs; `test/changes.test.ts` asserts under 50 ms). Myers costs grow with the number of differences, so it runs under a work budget (4 million steps, edit distance at most 1,500, trace memory about D² integers); past it the trimmed middle becomes one hunk. A 10,000-line file with every other line changed falls back in about 8 ms. Chosen over patience or histogram diff because it is exact, short, needs no dependency, and the prefix and suffix trim already handles the common case (one region edited) in linear time.
- **Hunks carry both sides.** `{oldStart, oldCount, newStart, newCount}`; a pure deletion has `newCount = 0` and `newStart` at the new line just after the gap (one past the end for a deletion at the end of the file). The old side is needed for the reading anchor: until now the anchor's source line was looked up unchanged in the new file, so an insertion above the screen shifted the view by that many lines (only appends at the end were ever tested). `relayout()` now takes an optional line mapping (`mapOldLine`: shift by the hunks above; a line inside a hunk goes to the hunk's new start), used only by content changes (`update`, `r`, return from `e`). Resize, `w`, the highlight pass and diagrams arriving keep their plain anchor.
- **Which rows: `changeMarks` in `src/nav/changes.ts`.** Precision follows the line model, as for `e` and the anchor. A code row (fence borders included) is matched by its exact source line (`exactLines`), so only the changed code line and its `↳` rows are marked. Every other row (paragraph, list item, table, heading, quote, front matter, HTML, footnote, mermaid image rows or listing) is matched by its block's whole range, so any change marks the block. A pure deletion marks the row just below the gap with a different glyph; a deletion inside a multi-line paragraph marks the paragraph as changed (it is); a deletion at the end of the file marks the last row with a third glyph. A change that renders nothing (blank lines, a link definition) is shown like a deletion at the row below it, so `}` always has somewhere to go. Rows are found by binary search over rows sorted by source start, so many hunks stay cheap.
- **Markers are kept in source lines** (`Viewer.changes`) and mapped onto rows inside `relayout()`, after the anchor and the follow pin. They therefore stay on the right rows through resize, `w`, the highlight pass and diagrams arriving. They persist until the next content change replaces them or `Esc` clears them. The first load shows none.
- **Glyphs and colours.** Column 0, the first cell of the 2-cell margin, which the layout always leaves blank, so no text is covered. A green `▎` (left quarter block) for added or modified rows, so a marked paragraph shows a continuous bar. A red `▔` (upper eighth block) on the row just below lines that were deleted, and a red `▁` on the last row when the end of the file was deleted: the shape says on which side of the row the lines were. Normal green and red, not the bright ones, because bright green has poor contrast on light backgrounds. Block elements are drawn by the terminal itself in Ghostty, so they are crisp. On image placeholder rows the marker replaces the plain margin space in front of the image, and the placeholder cells are untouched.
- **Margin conflict: a search number wins.** A two-digit search label for a match at the start of a line takes columns 0 and 1 and is drawn after the marker, covering it. A one-digit label sits in column 1 and both show. The number is what the reader is typing right now, and a half-hidden number reads as a different one (Phase 4's rule). The marker comes back when the search is cleared. Link hints start at a link (column 2 or later) and the no-wrap `‹` mark is in column 1, so neither conflicts. The marker is written after the selection overlay, so it keeps its colour inside a selection, and copying uses the line text, so it is never copied.
- **Three reload behaviours, mutually exclusive.** Stay put (default), follow the end (`F`, `FOLLOW`), jump to change (`C`, `JUMP`). Turning one on turns the other off, and the status names both (`follow on, jump to change off`). A paused follow mode also counts as on for this. In jump mode a change scrolls to the first changed place, a third of the way down as a search jump does, unless part of it is already on screen. The jump is skipped while a prompt, the help or outline, link-hint mode, a partly typed number or a mouse drag is active. This is checked before the new content is applied, because applying it ends a drag. The markers still update, and `}` gets there afterwards. Returning from the editor never jumps but does mark: the reader asked to go back to where they were. Markers appear in every mode, including stay-put and follow.
- **`{` / `}`** go to the previous / next changed place, with wrap-around, in any mode, as `n` / `N` do for search. Two hunks in one block are one place. With a current change on screen they step from it; otherwise from the screen: `}` takes the first change on screen or below, `{` the last on screen or above. The status says `change 2/5`, plus `wrapped to the top` / `bottom`. Without markers it says why, from the state: `no changes since the file was opened`, `change marks cleared; the next change marks again`, or `the last change left nothing on screen to mark` (for example the file was emptied).
- **`Esc`** gains one step. The order is: cancel a partly typed number, then clear the selection or search, then clear the change markers, then `press q to quit`.
- **Status wording** (`changeStatus`). `updated 12:03:07, 3 lines changed below`, `1 line changed`, `2 lines removed`, `1 line changed, 2 removed above`. "Changed" counts new lines added or modified (blank lines included, as in a diff); "removed" counts old lines deleted without a replacement. Where (`above`, `below`, `above and below`) is added only while none of the changes is on screen. It is worked out at every frame, so it disappears once you scroll to the change. The message is fitted to the cells the status bar has left after the file name, badges, search counter and position. It drops, first to last: the time (`updated, 3 lines changed below`), the word "lines" (`updated, 3 changed, 2 removed below`), the counts (`updated, changes below`), and where (`updated`). The lead is cut only as a last resort. `r` says `reloaded, ...`, and the editor return keeps its own outcome as the lead (`edited, 1 line changed`, never "updated"). Identical content (a save without changes, `r` on an unchanged file, an editor that changed nothing) says `no changes` and leaves the existing markers alone.
- **Successive writes.** Each content change is diffed against the content last rendered (`Viewer.source`), and its markers replace the previous ones. So after several quick writes (each one past the watcher's 50 ms debounce), the markers show only the last write's difference, not everything since you last looked. That is deliberate: it is what "what just changed" means on screen, and it needs no notion of "seen". Accumulating markers until dismissed is a `BACKLOG.md` item. Saves made while the editor runs are not shown (Phase 5), so the return from `e` is diffed against what was on screen before the hand-off and covers them too.
- **`r` now behaves like a watcher update.** It also re-primes the watcher (so the same content is not reported again as `updated`) and runs the highlight pass for new fence languages. That closes the matching review TODO item.
- **Unchanged:** piped output (the layout is untouched, markers live only in the viewer), snapshots, follow mode apart from the exclusion, and nothing paints while suspended or after quit (`update()` returns early in both cases, as before).

### Other files: shell scripts (2026-10-19)

Reading a `.sh` file parsed it as markdown: `#` comments became headings with rules and lines were re-flowed into paragraphs. Decisions and why:

- **The whole file becomes one fenced code block** (`parseFile` in `src/document.ts`: a `code` node whose `lang` is the file's language). Highlighting, the frame, search, selection, no-wrap and copy already work on code rows, so nothing else needed a second path. The node spans lines 1..N with one row per line (one trailing newline dropped, as the line diff counts lines), so `exactLines` gives no fence offset and `e`, change markers and the reading position are exact per line.
- **The file name decides** (amended the same day, at the owner's call: markdown files end in `.md`). Markdown extensions (`.md`, `.markdown`, `.mdown`, `.mkd`, `.mkdn`) are markdown. `.yaml` and `.yml` are YAML (added 2026-10-20); `.json` and `.jsonc` are JSON (added 2026-10-21, not reformatted: row k stays line k). Shell extensions (`.sh`, `.bash`, `.zsh`) and shell startup files by name (`.bashrc`, `.zshrc`, `.profile`, `.envrc` and the like, which seldom have a `#!` line) are shell. Any other file is shell when its first line is a shell `#!` line, and plain text (`text`, unhighlighted) otherwise, so a `.txt` file or a `README` without an extension is no longer re-flowed as markdown. The `#!` check is re-done on every reload.
- **Any extension shiki knows** (amended 2026-10-21, at the owner's call): an extension that is a shiki language id or alias is code in that language (`codeLanguage` asks `languageId` in `src/highlight.ts`, the same lookup fences use), so about 240 languages need no table. Ambiguous extensions take shiki's pick (`.h` is not mapped, `.ts` is TypeScript, never video), which only changes colours. Files with no telling extension are matched by whole name (`CODE_FILE_NAMES`: shell startup files, `Dockerfile`, `Containerfile`, `Makefile`, `GNUmakefile`, `CMakeLists.txt`). The language list is already loaded with the highlighter at startup, so this costs nothing there; each grammar loads on first use.
- **Limits.** Highlighting stops at 64 KB per block, which is the whole file here, so a larger script is shown plain.

### Browse a folder (2026-10-20)

`scribe DIR`, or `scribe` with no argument in a terminal, opens browse mode. Piped, a folder is an error (exit 2) and no argument still prints the usage.

- **Layout.** The explorer takes a quarter of the window (18-36 cells) plus a one-cell border, and hides itself below 50 columns. The viewer lays the document out in the pane to its right (`paneLeft` / `paneCols` in `src/viewer.ts`, which are 0 and the full width outside browse mode), and mouse columns are shifted by `paneLeft`. Diagram images move with the pane, because Kitty's Unicode placeholders are ordinary cells. The status bar stays full width and names the file relative to the folder.
- **Tree** (`src/explorer/tree.ts`). It lists every entry, hidden ones included, as chosen. Folders are read only when opened, so `node_modules` and `.git` cost nothing until opened. The order is folders first, then natural name order. Symlinks are shown as what they point to. An unreadable folder gets an `(permission denied)` row instead of an error. `r` in the explorer reads the folders again.
- **Live preview.** Moving the cursor onto a file loads it at once (`src/explorer/load.ts`). Some files get a one-line notice instead of their contents: a binary (a NUL in the first 8,000 characters), a file over 2 MB (`r` shows it anyway), a non-regular file (never read, so a FIFO cannot block), or an unreadable one. Loads are tagged and only the newest is shown. The watcher starts only after the cursor rests for 250 ms. Each watcher reports only while it is the current one, so a read in flight for the old file cannot put its text into the new one.
- **Switching files** is `Viewer.open`, not a content change. It shows no change markers or "updated", and drops the selection, sideways offsets, outline, hints and the typed number. A search is kept and run again. The old file's position is saved first, but browsing past a file left at the top writes nothing. A switch is refused while the editor has the terminal, and an `r` that lands after a switch is dropped.
- **Keys.** Tab moves the focus and `t` hides the explorer. In the explorer, `j k d u g G b`, `l` / `Enter` / `space` / `→` and `h` / `←` are its own (`space` is Enter there, so a folder folds with one key, rather than page down); every other key (`q`, `?`, `/`, `e`, `w` ...) acts on the document as before.

### Review fixes, browse mode (2026-10-20)

- **The viewer always shows the file under the cursor.** The explorer asks for its file on every move, even when that file is already shown. `show()` bumps its load tag first, so a slow load of a file the cursor has already left is dropped. After the editor returns, a file the cursor reached in the meantime is shown.
- **`e` on a notice** (a binary or a large file) reloads the file through `loadFile` when the editor exits, instead of parsing it as text and marking every line as changed.
- **File names are one row.** `oneLine` turns tabs and line breaks into `?` in the explorer and the status bar. Without it, a newline in a name pushed every row below it down.
- **Files are opened without blocking** and checked through the open handle, so a FIFO swapped in after the check cannot hang the reader. A broken symlink says so.
- **Per-file state is reset in `open()`.** The double-click timer and the old file's status message are cleared, and the kept search counts from where the new file opened.
- **The explorer:**
  - A folder without a README opens on its first file that is not hidden.
  - After `r`, a cursor whose folder was deleted moves to the nearest folder above it, and deleted folders are forgotten.
  - `h`, `l` and `Enter` scroll the cursor back into view after the wheel moved the list.

### High-risk review, browse mode (2026-10-20)

Three Opus reviewers covered the session lifecycle, security and filesystem, and regressions in single-file mode, and found one high-risk issue and one medium.

- **`e` on a FIFO hung scribe for good** (high). The editor hand-off read the file before handing over, and reading a FIFO with no writer never returns. While it waited, keys were dropped and SIGINT and SIGTERM were deferred, so only `kill -9` ended it, leaving the terminal broken. Browse mode is what made a FIFO the file on screen. Now every read of a file that browse mode may show (preview, `e` before and after, `r`) goes through `readRegular` (`src/readfile.ts`), and `e` on anything that is not a regular file says so. The startup read in single-file mode stays a plain read, since `scribe <(cmd)` is a pipe on purpose.
- **The preview opened devices before checking them** (medium). Opening a serial port resets the board on it, and a FIFO's waiting writer was released. `readRegular` now checks with `stat` first, so only a regular file is ever opened. It then opens without blocking and checks again through the handle, in case the file was swapped in between.
- Status messages go through `oneLine`, so a line break in an error message (a file name with a newline) cannot push the rows down.
- The regression reviewer compared piped output across 240 runs and interactive frames screen by screen against the build before browse mode. The only changes were the intended ones.

### Config file (2026-10-21)

- **`$XDG_CONFIG_HOME/scribe/config.toml`** (an absolute `XDG_CONFIG_HOME` only, as the spec says; else `~/.config`), parsed with `smol-toml` (`src/config.ts`). Read once at startup; no file is the defaults.
- **Settings:** `mouse`, `images`, `watch`, `restore`, `wrap` (booleans), `max-width` (columns, at most 10,000), `[keys]`. A flag can only turn a preference off, so the config and the flags combine with "and". `wrap = false` starts the viewer in no-wrap mode; piped output always wraps.
- **Strict:** an unknown setting, a wrong type, or something in `[keys]` that is not a key stops scribe with the file name and the reason (exit 2). A typo that silently did nothing would be worse than an error.
- **`max-width`** caps the layout width (`Viewer.layoutWidth`): the document stays left-aligned in the pane, and the pane's width still governs no-wrap scrolling and the overlays. It caps piped output too, but an explicit `--width` wins.
- **`[keys]` are remaps, not actions** (the thin version): `x = "q"` makes x act as q, in normal mode and the explorer, before any other handling, so every key and mode works without an action table. The remapped key loses its own meaning; Ctrl and Alt combinations are never remapped (Ctrl-C always quits); digits are refused (search-result numbers). The help (`?`) still shows the built-in keys. Named actions (`quit = "x"`) would need an action table over the key switch; that is the next step if remaps prove too blunt.

### Markdown from stdin (2026-10-21)

- **`scribe -`, or no argument with stdin a pipe or a file**, reads the whole of stdin. With no argument, a terminal, `/dev/null` or a socket (what a launcher such as an editor's `:!scribe` or Node's `spawn` leaves open, and may never close) is not read: that would show an empty document or wait forever with nothing drawn, so it prints the usage as before (review fix, same day). `-` reads any stdin. It is shown as markdown (there is no name to go by). After `--`, `-` is a file named `-`. `scribe -` with stdin a terminal is a usage error rather than waiting for typed input, since the keys would come from the same terminal.
- **No file behind it.** The viewer gets a null path and no explorer (`Viewer.fromStdin`): the status bar says `stdin`, there is no watcher, no remembered position and no `reload` option, `r` and `e` say why they do nothing, `c` copies the text, and relative links resolve from the working folder.
- **Keys come from `/dev/tty`** (the existing `keyInput`). That stream is closed after the viewer ends: a `tty.ReadStream` scribe opened keeps reading after `pause()` (only `process.stdin` stops), so before this fix `q` left the screen but the process never exited whenever stdin was not a terminal, `scribe f.md < /dev/null` included. `test/tui-smoke.py` now checks the exit, and its quit waits at most 5 s instead of hanging.

### Explorer search and find a file (2026-10-20)

- **`/` `n` `N` in the explorer** search the names on the tree (open folders only), ignoring case. This search is separate from the document's: its term lives in `Explorer.query`. `searchTarget` records which pane opened the shared `/` prompt. With no name search active, `n` / `N` step the document's search. (Amended 2026-10-21: an unmarked name search was confusing next to the document's, so the matches are drawn in the same colours, `theme.searchMatch` and `theme.searchCurrent` for the row the last step landed on, replacing the row's style in those cells so the inverse cursor does not swap them. Esc ends the name search on its own, and a second Esc does the viewer's usual clearing.)
- **Find a file** (`o` while the explorer has the keys, `p` anywhere in browse mode) is a box listing every file under the folder, narrowed by file name as you type (`src/explorer/finder.ts`). Enter shows the file, reveals it in the tree and gives the keys to the viewer. The list comes from `src/explorer/files.ts`:
  - **In a git work tree**, the list comes from `git ls-files`: tracked files (`--stage`, so submodules can be dropped by their mode) minus deleted ones (`--deleted`), plus untracked files that are not ignored (nested repos, listed with a trailing `/`, are dropped). So `.gitignore` decides what is too heavy to list, not a list of names.
  - **Elsewhere**, or when git lists nothing (a folder git ignores, such as a package under `node_modules`), the folders are walked breadth first. Only regular files are listed, `.git` and `node_modules` are skipped, and symlinks are not followed.
  - **At most 50,000 files** are listed; the box says when it stopped early. The list is made on the first use and kept until `r` in the explorer.
  - **Git is run safely in a repo that is only being browsed.** `-c core.fsmonitor=false` stops a cloned repo's config from running a program, and `GIT_DIR`, `GIT_WORK_TREE`, `GIT_INDEX_FILE`, `GIT_OBJECT_DIRECTORY` and `GIT_COMMON_DIR` are removed from git's environment, so a variable set by a git hook cannot list another repo.
  - **Quitting stops a listing in flight** (`AbortSignal`). Scribe exits by letting the event loop drain, so a walk still running would keep it alive.

### Review fixes, explorer search and find a file (2026-10-20)

Two Opus reviewers covered the file lister and the viewer wiring and found 6 medium issues and 8 low ones; none was high.

- **The lister:**
  - Submodules and nested repos were offered as files.
  - Deleted, uncommitted files were listed.
  - An inherited `GIT_DIR` listed another repo.
  - A browsed folder deleted mid-session showed "0 files" instead of an error.
  - A symlink to a folder was listed as a file.
  - Names are now compared after Unicode composition (NFC), so `café` typed matches a name macOS stored decomposed.
- **The viewer:**
  - Picking a file made after its folder was opened left the explorer's cursor on another file; the tree is now read again when the pick is not in it.
  - Two help rows were cut at 80 columns; descriptions are kept to 49 characters.
  - A `/` prompt opened in the explorer no longer searches it after a resize has hidden it.
  - `n` / `N` with no name search step the document's search instead of saying "no search".
  - A long query in the find box keeps its end on screen.

### Review an agent's changes (planned 2026-10-28)

`git diff` shows hunks, not the file, and an agent that writes a file and then edits one line leaves a diff that is hard to review. Two explorer modes narrow the tree to the files that differ from git, and one of them marks every difference in the reader.

**Done means:** in browse mode, `D` hides every file git reports unchanged and the reader works as today; `d` does the same and the margin marks every difference from `HEAD` in the open file; both stay current while an agent keeps writing.

Decisions (agreed with the owner 2026-10-28):

- **Keys.** `d`: changed files only, plus markers against `HEAD`. `D`: changed files only, plain reader. Pressing the active one again turns it off; pressing the other switches. Both work in the explorer and the document. `d` and `u` stop being half-page keys (`J` / `K` remain); `u` is freed. This breaks muscle memory, so the CHANGELOG says so.
- **What "changed" means.** Against `HEAD`, uncommitted changes, staged or not, plus untracked files: `git status --porcelain -z --untracked-files=all`, which agents' new files need (plain `git diff` leaves them out). Paths come relative to the repo root even from a subfolder (checked), so they are filtered to the browsed folder. A rename is `R  new\0old`. If the agent commits, its changes leave the list; a branch-fork-point base (`--diff main`) is a follow-up, not v1.
- **Explorer.** Changed files and their folders, all folders open. A first row reads `Only showing changed files (d/D)`, or `no changes against HEAD`. Each file gets a coloured status letter (`M`, `A` for untracked or added, `D`, `R`). Deleted files stay in the list, dimmed; opening one shows its `HEAD` contents read-only with the status `deleted in the work tree`. Ignored files never appear (git leaves them out). Outside a git work tree, `d` / `D` say so and do nothing.
- **Markers in `d` mode.** The base is `git show HEAD:path` (empty for an untracked file, so every row is marked, which is true). `diffLines(base, current)` feeds `changeMarks`, so precision is as today: exact for code, whole block for markdown, deletions as `▔` / `▁` with no deleted text. When the agent saves, the margin is recomputed against `HEAD` and the green flash covers only what that save changed. `{` / `}` step through the `HEAD` changes. This splits the viewer's one hunk set (`Viewer.changes`) into two: the persistent hunks for markers and `{` / `}`, and the latest save's hunks for the flash. That split is the main refactor.
- **Staying current: watch, don't poll.** Follow mode watches one file with chokidar (`src/watch.ts`). The list uses the same approach on the browsed folder: a recursive chokidar watch that skips `.git` and what git ignores (the set `loadIgnored` already reads), plus `.git/index` and `.git/HEAD` by name, because `git add`, a commit or a checkout change the list without touching a working file. Any event is debounced (~150 ms), then `git status` runs again, the tree is rebuilt with the cursor on the same path, and in `d` mode the `HEAD` base is read again if `HEAD` moved. macOS FSEvents makes this cheap. On Linux, inotify has a per-user watch limit that a very large tree can hit; on a watcher error the list falls back to refreshing on `r`, with a status note. Polling `git status` every 2 s is the alternative: simpler, but it costs a git run every 2 s while idle and lags by up to 2 s. Rejected for the primary path.
- **`scribe --diff [DIR]`** starts in `d` mode.

Order (thinnest path first, each step usable alone):

1. **Done 2026-10-28.** `changedFiles` in `src/explorer/status.ts` runs `git status` through the spawn helper in `src/explorer/files.ts` (same env scrubbing, `core.fsmonitor=false`, abort, file limit) and `parseStatus` turns it into `{ path, kind, headPath? }`: `path` relative to the browsed folder, `kind` one of `M A D R`, `headPath` the repo-relative path to read from `HEAD` in step 3 (the old path for a rename, none for an added file). `--no-optional-locks` keeps git from rewriting `.git/index`, which the step 4 watcher would otherwise see as a change it caused itself. Changes that leave nothing different from HEAD (added then deleted) are dropped; `git rm --cached` on a file still on disk reads as modified; merge conflicts map to `M`, `A` or `D`. The browsed folder's place in the repo comes from `git rev-parse --show-prefix`, so the helper now keeps a last entry with no NUL after it.
2. **Done 2026-10-28.** `FileTree.showOnly(paths)` lists the given files and their folders, all open, from the list rather than the disk (so deleted files appear), and every tree key works on it unchanged. `Explorer.showChanges` / `hideChanges` list and drop the changes (a later call supersedes one in flight, as `loadIgnored` does); a second header row reads `Changed files only (D)` (shortened from the planned wording, which a 30-column explorer cut off), `No changes against HEAD (D)` or `Listing changed files…`; each file ends in its coloured letter; deleted files are dimmed. In the viewer, `D` toggles it (showing a hidden explorer); the cursor goes to the file shown, else the first changed file, which is shown. `r` in the explorer and browsing another folder list the changes again. Picking an unchanged file with `p` lists every file again. Outside a git work tree `D` says so. `d` / `u` no longer scroll (`J` / `K` do), `d` is unbound until step 3, and the config template's remap example became `space = "J"`. Opening a deleted file shows "this file no longer exists" until step 3. **Stop here and use it.**
3. **Done 2026-10-28.** `d` turns the list on (as `D`) and marks the file shown against HEAD: `headSource` in `src/explorer/status.ts` reads the blob with `git cat-file blob HEAD:<headPath>` (raw, no textconv or filters; at most 16 MB), every open of a file reads its base again (`Viewer.loadBase`, newest read wins), and `takeContent` diffs each save against that base for the markers and against the previous content for the flash. So `Viewer.changes` (markers, `{` / `}`, jump mode) and `Viewer.flashHunks` (the flash) are now separate; outside `d` they hold the same hunks, as before. A file HEAD lacks has an empty base (all marked); a file git does not list, a deleted one, or a binary one has nothing to mark. A save back to what HEAD has leaves no markers, and `{` says `no changes against HEAD`. `D` from `d` keeps the list and drops the markers; `d` again lists every file. A deleted file is loaded from HEAD by `cli.ts` (read-only: not watched, no position), with the status `deleted in the work tree: shown as of the last commit`. The line under the header reads `Changes against HEAD (d)`. Jump mode (`z`) in `d` scrolls to what the save changed (the flash's first place), not to the first difference from HEAD; `{` / `}` stay on the HEAD changes. `d` / `D` outside browse mode say they need a folder.
4. Folder watcher (`watchStatus` beside `watchFile`), with the Linux fallback. A refresh the watcher starts must not move the reader: today `listChanges` shows the first changed file when the file shown is no longer in the list, which is right for `D` and `r` but would pull the reader off a file the agent just reverted or committed. Give it a background flavour that keeps the file shown (and its cursor row, without a letter).
5. `--diff` in `src/args.ts`; help (`?`) gets a "Changes" entry for `d` / `D`; README, CHANGELOG, §5 key bindings.

Review fixes (2026-10-28, after step 3; two Opus review agents, findings checked before fixing):

- `Esc` leaves `d` / `D` (after a selection or search, before the markers); in `d` the markers against HEAD go with it.
- Status codes: a rename or add in the work-tree column (`git add -N`: ` R new\0old`, ` A new`) is read as a rename / an addition, not as a modified file HEAD lacks (which also shifted every later entry). Merge conflicts are read against HEAD as our side: `AA` `AU` `UD` `UU` modified, `UA` `DU` added, `DD` deleted.
- `d` after a commit: when the re-read list is empty, the base is read again, so the old HEAD's markers go.
- A notice (binary, large) or a deleted file shown from HEAD gets no markers (`Viewer.open` is told whether it shows the file's own text); `e` on a deleted file shown from HEAD says it is read-only.
- In `d` the status's "below" / "above" is about the save, as jump mode is; picking a file with `p` while listing asks the change list (not the tree, still unfiltered while git runs) whether it is changed.
- Re-listing (`r`, back from `!`) no longer reopens folders closed meanwhile; leaving the list forgets deleted folders.

Tests: the parser (step 1); the filter and rebinding in `test/explorer.test.ts` and `test/viewer-keys.test.ts`; markers against a base in `test/changes.test.ts`; a watch test that fires on a write to `.git/index`.

Left for later (`BACKLOG.md` when built): showing deleted text inline, a configurable base ref, "reviewed" checkmarks that clear when a file changes again, and showing markdown as source in diff mode.

### After Phase 6

What is planned next is in `TODO.md` (three items). Parked ideas and known limitations are in `BACKLOG.md`.

---

## 4. Project layout

```
scribe/
  package.json            # bin: scribe; type: module; engines: node >= 22
  tsconfig.json
  src/
    cli.ts
    args.ts               # argument parsing (returns a result; unit tested)
    document.ts           # parse, sanitise, walk
    atomic.ts             # private files written whole (state, cache)
    layout/
      index.ts            # mdast → Line[]
      inline.ts           # emphasis, links, code spans → styled runs
      wrap.ts             # width-aware wrapping
      table.ts
      code.ts             # framed code blocks
    style/
      text.ts             # segments, widths, sanitising, splitting
      cells.ts            # cell-accurate restyle / slice of rendered ANSI lines
      theme.ts
    highlight.ts
    term/
      screen.ts           # alt screen, sync output, cursor
      input.ts            # key, mouse and paste decoding
      caps.ts             # cell size, graphics probe
      diacritics.ts       # the Kitty placeholder row/column table
    viewer.ts
    watch.ts
    nav/                  # Phase 4: select, search, numbers, outline, links, row, clipboard, state; Phase 5: editor; review fixes: anchor; Phase 6: diff, changes
    diagram/
      detect.ts
      c4.ts               # C4 → flowchart
      svg.ts              # inline CSS vars
      render.ts           # mermaid → sized PNG (in the worker)
      raster.ts           # resvg
      worker.ts
      service.ts          # cache lookups, the render queue, Kitty transmissions
      kitty.ts            # protocol encoding, placeholders
      fallback.ts         # structured listings
      cache.ts
  test/
    fixtures/
    *.test.ts             # one file per area; security.test.ts for the review regressions
    tui-smoke.py          # the viewer in a pseudo-terminal (npm run smoke)
  PLAN.md
  TODO.md                 # what is planned next
  BACKLOG.md              # parked ideas and known limitations
```

Dependencies (all measured in the spikes): `unified`, `remark-parse`, `remark-gfm`, `remark-frontmatter`, `shiki`, `beautiful-mermaid`, `@resvg/resvg-js`, `chokidar`, `string-width`. Dev: `typescript`, `vitest`, `tsx`.

Install for daily use: `npm link` from the folder gives a `scribe` command on your PATH.

---

## 5. Key bindings (v1)

| Key | Action |
|---|---|
| `j` `k` `↓` `↑` | line |
| `J` `K` | half page (`d` `u` until 2026-10-28) |
| `d` | explorer: only the files changed since `HEAD`, each marked against it (2026-10-28) |
| `D` | explorer: only the files changed since `HEAD` (2026-10-28) |
| `space` `b` `PgDn` `PgUp` | page |
| `g` `G` `Home` `End` | top, bottom |
| `F` | toggle follow mode (Phase 2); turns `J` off |
| `J` | toggle jump-to-change mode (Phase 6; was `C` until 2026-10-20); turns `F` off |
| `c` | copy the whole file, as on disk (2026-10-20) |
| `{` `}` | previous / next changed place (Phase 6) |
| `e` | edit in `$VISUAL` / `$EDITOR` at the line being read (Phase 5) |
| `r` | force reload |
| `?` | help overlay |
| `/` `n` `N` | search, next / previous match (Phase 4) |
| `o` `[` `]` | outline, previous / next heading (Phase 4) |
| `f` | link hints (Phase 4; `f` is no longer a page-down alias) |
| `w` `h` `l` `←` `→` | no-wrap mode, sideways scroll (Phase 4) |
| mouse drag | select and copy (Phase 4) |
| `Esc` | cancel a number, clear selection or search, then leave `d` / `D` (2026-10-28), then clear change markers (Phase 6), close a prompt or box; never quits (with nothing to dismiss: `press q to quit`; decided 2026-10-02, D14) |
| `q` `Ctrl-C` | quit |

Diagram zoom keys are reserved in `BACKLOG.md`.

---

## 6. Performance budget

| Measure | Target |
|---|---|
| Time to first paint, 1,000-line file | < 200 ms |
| Full re-layout, 10,000-line file | < 500 ms |
| Scroll redraw | < 5 ms (one screenful of pre-rendered strings) |
| Diagram render, uncached | < 300 ms each, off the main paint |
| Live reload, unchanged diagrams | < 100 ms visible latency |

If a target cannot be met in TypeScript after the obvious fixes (lazy highlighting, incremental layout of only changed blocks), that is the trigger for the Rust pivot in section 9, not a reason to add a second process.

**Measured 2026-10-28** (time to first screen, piped `--timing`, M-series laptop). Two slow previews in browse mode turned out to be fixable in TypeScript, not limits of it:

| File | Before | After | Cause |
|---|---|---|---|
| `snapshots.test.ts.snap`, 387 KB, plain text | 350 ms layout | 60 ms | A bug: one non-ASCII character on a line sent every letter of it through `string-width` uncached (`graphemes` in `src/style/text.ts` now measures through the `textWidth` cache) |
| `explorer.test.ts`, 45 KB TypeScript | 1,050 ms | 420 ms | shiki's JavaScript regex engine; the Oniguruma WASM engine is 3 to 4 times faster on the TypeScript grammar |
| `pane.ts`, 23 KB TypeScript | 830 ms | 400 ms | The same |

Scrolling stays under 3 ms a key whatever the file. With the faster engine the highlight cap went from 64 KB to 128 KB (`viewer.ts`, 108 KB, highlights in about 200 ms). What remains is about 120 ms of Node start and module loading on every launch, and highlighting on the UI thread for a file's first view (cached by content after that).

---

## 7. Testing strategy

- **Invariants over snapshots** where possible: no dropped text, no line past the width, no ANSI escape left unclosed at a line end (so a scrolled slice never bleeds style).
- **Snapshots** for the visual look, at three widths, reviewed by eye when they change.
- **Corpus:** CommonMark spec examples, GFM spec examples, your own documents. The corpus is the definition of "all possible markdown formats".
- **Diagram tests** compare the C4 translator's flowchart output as text (deterministic), and check that rasterisation produces a PNG of the expected dimensions; pixel comparison is not worth the maintenance.
- Manual checklist for terminal behaviour (resize, herdr, bare Ghostty, piped output), kept in `test/MANUAL.md`.

---

## 8. Risks

| Risk | Mitigation |
|---|---|
| herdr does not pass placeholder images through, or drops them on pane switch | Spike A first. Fallback listing is built regardless. Bare Ghostty always works. |
| `beautiful-mermaid` layout quality on other diagrams is worse than on the two tested | Fallback listing per diagram; `BACKLOG.md` carries an "accurate mode" via mermaid-cli and Chrome for people who want official layouts. |
| C4 constructs beyond those in your file (`Deployment_Node`, `Rel_U/D/L/R`, `UpdateElementStyle`) | Translator ignores what it does not know and reports it in the fallback listing rather than failing. |
| Terminal quirks: cell-size query unanswered, mouse mode leaking after crash | Timeouts on all queries; exit handler always restores the terminal; `--no-mouse` and `--no-images` flags. |
| Startup creeps past budget as features land | Spike B numbers are the baseline; a test asserts first-paint time on the fixture. |

---

## 9. Recorded pivot: Rust

If TypeScript cannot meet the budget in section 6, the equivalent Rust stack is: `ratatui` for the viewer, `ratatui-image` for Kitty/Sixel/iTerm2 images (handles Unicode placeholders and multiplexer re-upload), `pulldown-cmark` for parsing, `syntect` or `arborium` for highlighting, and the `mermaid-rs-renderer` crate (`mmdr`) in-process for diagrams. Known trade: `mmdr` rendered your C4 diagram cleanly but garbled the state diagram at the time of testing. `mdfried` is an existing Rust reader built on most of these pieces and is worth re-checking before starting a port.

The line model, the C4 translator's rules, the fallback listing format and the test corpus all carry over unchanged.

**When to pivot (reviewed 2026-10-28, after the measurements in section 6).** Not yet: the slow cases were a bug and an engine choice, both fixed in TypeScript. The pivot is worth it when one of these holds after the cheaper fix beside it has been tried:

- **Launch time matters and has hit its floor.** About 120 ms of every launch is Node starting and loading modules; a Rust binary starts in under 10 ms, which counts when scribe is opened many times a day from the `/scribe` skill. Try first: Node's compile cache (`module.enableCompileCache()`) and an esbuild bundle.
- **Highlighting or layout still blocks keys once off the UI thread.** Try first: highlight the rows on screen, then the rest in a worker thread, as diagrams already render in `src/diagram/worker.ts`.
- **Files of tens of MB must stay smooth.** Node's memory per pre-rendered line becomes the limit there; no cheap fix.

The stack would be Rust with `ratatui` for the viewer and explorer, `comrak` (GFM, front matter) or `pulldown-cmark` for parsing, and tree-sitter or `syntect` for highlighting, both much faster than TextMate grammars on the JavaScript engine. Go has glow's stack (`glamour`, `chroma`), which is what scribe set out to improve on. Either way the mermaid renderer is the gap: `mmdr` is still the only in-process option, so keeping `beautiful-mermaid` in a Node helper process may be the honest trade. The cost is the port itself: about 9,500 lines of TypeScript and 450 tests.

---

## 10. Review questions (answered 2026-09-30)

1. `scribe` in `Projects/scribe/`: yes.
2. Code blocks soft-wrap with a marker in v1; horizontal scroll later. Recorded as D11.
3. Mermaid fences show highlighted source in Phase 1. Recorded as D12.
4. Theme from the terminal's own 16 colours. Recorded as D13.

## 11. Phase 1 measurements

From `spikes/startup-bench.sh` and `python3 test/tui-smoke.py` on the architecture file, 2026-09-30:

| Measure | Result | Budget |
|---|---|---|
| Modules loaded | ~60 ms | |
| First paint (parse + plain layout) | ~85–140 ms | < 200 ms |
| Highlighted second paint | +150–230 ms after first paint (grammar compile for ts, mermaid, bash) | off the first paint |
| Full re-layout, 10,000 lines | < 500 ms (asserted in `test/perf.test.ts`) | < 500 ms |

The startup numbers were taken on a quiet machine. Under heavy load (load average above 20 from other processes) module loading alone took 150–250 ms, so re-run `spikes/startup-bench.sh` on an idle machine before drawing conclusions.
