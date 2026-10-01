# scribe implementation plan

A terminal markdown reader in the spirit of glow, with three things glow lacks: rendered mermaid diagrams (including C4 and state diagrams), code blocks that read as blocks, and live reload of the file on disk.

Status: all phases (0 to 3) implemented, 2026-09-30; Phase 4 (navigation) implemented 2026-10-01. Spike A passed in a herdr pane (graphics query OK, cell size 10×21 px, image scrolls with text); see `spikes/SPIKE-A.md`. What is left lives in `TODO.md`.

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
| D6 | **Live reload keeps your reading position; `F` toggles follow mode.** | Default is "stay put, show an updated marker". Follow mode jumps to the end on every change, like `tail -f`. |
| D7 | **Code blocks are framed boxes with a language label.** | The one code-block complaint was that blocks don't stand out. |
| D8 | **MVP first: `scribe FILE.md` that renders every markdown construct correctly.** | Diagrams and live reload follow in their own phases. Everything else lives in `TODO.md`. |
| D9 | **Markdown parsing via `remark` (mdast) with GFM.** | CommonMark-compliant, well-tested, and a syntax tree is the natural input for a layout engine. Parse of your 79-block architecture file: 20 ms. |
| D10 | **Syntax highlighting via `shiki` with the JavaScript regex engine, languages loaded on demand.** | TextMate grammars (editor-grade accuracy) without WASM. Import and init: 17 ms; first highlight of a language: ~100 ms, which happens after first paint. |
| D11 | **Code blocks soft-wrap with a `↳` continuation marker by default.** Phase 4 adds an opt-in no-wrap mode (`w`) in which code blocks and tables keep their natural width and scroll sideways. | Review answer, 2026-09-30: acceptable for v1. Amended 2026-10-01: soft-wrap stays the default, horizontal scroll is a toggle. |
| D12 | **Mermaid fences show highlighted source until Phase 3.** | Review answer: nothing is lost before diagrams land, and the mermaid grammar in shiki already makes the source readable. Lines from these fences carry `kind: 'diagram'` so Phase 3 can find them. |
| D13 | **Theme uses the terminal's own 16 colours, not glow's 24-bit palette.** | Review answer: the reader should match whatever Ghostty theme is active. shiki's scope matching is kept by giving it a theme of sentinel colours that decode to palette indices (`src/highlight.ts`). A glow-style 24-bit theme is a `TODO.md` item. |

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
| `style` | Theme: colours and decorations per element. One dark theme to start, modelled on glow's dark style. |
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
- Fenced and indented code: framed box, language label in the frame, syntax highlighting, soft-wrap with a continuation marker (horizontal scroll is in TODO)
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
- Deviation: a fence that fails to render mid-edit shows the text listing with the error, not its last good image. Keeping the last image would need a block identity that survives edits; recorded in `TODO.md`.

### Phase 4: navigation (medium)

The six navigation items from `TODO.md`. Design decisions and why:

- **Pure pieces in `src/nav/`, wiring in the viewer.** Selection text, search, outline, link hints, row overlays, clipboard and saved positions are functions over `Line[]` with unit tests; `viewer.ts` holds the modes (`normal`, `help`, `search`, `outline`, `hints`) and routes keys and mouse events by mode, so an open prompt never triggers normal keys.
- **The line model carries what navigation needs, instead of re-parsing ANSI.** `Line` gained optional `heading` (level and text taken from mdast, so a heading with a link does not list its URL), `links` (URL and cell range), `code` (the cell range of the code inside a frame, excluding the right padding) and `scrollFrom` (no-wrap only). Link targets ride on `Style.href`, because wrapping and truncation rebuild segments from text and style; `sameStyle` ignores it, so rendering and every snapshot are unchanged.
- **One cell-accurate helper for all overlays** (`src/style/cells.ts`): a line is parsed into one entry per column (a wide character's second column is a filler), each remembering its active SGR. Restyling a range appends an overlay SGR on top of the existing style; slicing replaces a split wide character with a space. Search highlights, selection, hint labels and horizontal clipping all go through it, applied in document columns before clipping. Image placeholder rows are never touched (an overlay would break the colour that carries the image id).
- **Selection** uses button-event tracking (`?1002h`, SGR). It is held as document positions (line index, cell column), so it survives scrolling. Dragging onto the top row or the status bar auto-scrolls on a 50 ms timer, because terminals only report motion. On release it is copied through OSC 52 and through `pbcopy` / `wl-copy` / `xclip`, since multiplexers often block OSC 52 (`SCRIBE_CLIPBOARD=osc52` turns the tool off; the smoke test uses that). Inside frames only the code range is copied, and `↳` continuation rows are re-joined, so a selection pastes as code. A plain click clears; double and triple clicks select a word and a line. A re-layout that changes the line count clears the selection, because its line indices would point at other text.
- **Search** is smart-case substring matching over each line's visible text, in cells. It is recomputed in `relayout()`, so resize, reload, the highlight pass and diagrams arriving all refresh it. Case folding keeps string length so indices still map to cells. Matches do not span soft-wrapped lines (`TODO.md`).
- **No-wrap is per block.** Code blocks and tables are laid out at natural width (no `truncateSegments`, no stacked table fallback, no frame narrowing), and the viewer clips them between `scrollFrom` (margin plus list or quote prefix, which stay put) and the right margin, where `‹` / `›` show that content continues. Offsets are kept per block, keyed by source line, because each wide block has its own overflow. `h` / `l` act on the topmost wide block on screen; a horizontal wheel acts on the block under the pointer. Wrap mode output is byte-identical to before.
- **Hints** number distinct URLs on screen (one number per URL), zero-padded to a common length so a number is complete without Enter. `#anchor` links jump to the heading with that GitHub-style slug; relative paths resolve against the document's directory; everything goes to `open` / `xdg-open` as an argument, never through a shell. `f` was freed from its old undocumented page-down alias.
- **Positions** go in `$XDG_STATE_HOME/scribe/positions.json`, one entry per absolute path, capped at 500 entries, written atomically (tmp file plus rename) right after the viewer closes and before the slower watcher and worker shutdown. Every error is swallowed. The top of the file is not stored. The read is synchronous and tiny, so the first paint already lands at the restored line.
- **`Esc`** first clears a selection or search, and quits only when there is neither. This keeps "Esc to get rid of highlights" working without a second key.

Deliberately left out (in `TODO.md`): matches across soft-wrapped lines, keyboard selection, keeping a selection through a re-layout, no-wrap for diagram listings and prose.

### After Phase 3

Everything else is in `TODO.md`, in rough priority order.

---

## 4. Project layout

```
scribe/
  package.json            # bin: scribe; type: module; engines: node >= 22
  tsconfig.json
  src/
    cli.ts
    document.ts
    layout/
      index.ts            # mdast → Line[]
      inline.ts           # emphasis, links, code spans → styled runs
      wrap.ts             # width-aware wrapping
      table.ts
      code.ts             # framed code blocks
    style/theme.ts
    highlight.ts
    term/
      screen.ts           # alt screen, sync output, cursor
      input.ts            # key and mouse decoding
      caps.ts             # cell size, graphics probe
    viewer.ts
    watch.ts
    nav/                  # Phase 4: select, search, outline, links, row, clipboard, state
    style/cells.ts        # cell-accurate restyle / slice of rendered ANSI lines
    diagram/
      detect.ts
      c4.ts               # C4 → flowchart
      svg.ts              # inline CSS vars
      raster.ts           # resvg
      kitty.ts            # protocol encoding, placeholders
      fallback.ts         # structured listings
      cache.ts
  test/
    fixtures/
    invariants.test.ts
    snapshots.test.ts
  PLAN.md
  TODO.md
```

Dependencies (all measured in the spikes): `unified`, `remark-parse`, `remark-gfm`, `remark-frontmatter`, `shiki`, `beautiful-mermaid`, `@resvg/resvg-js`, `chokidar`, `string-width`. Dev: `typescript`, `vitest`, `tsx`.

Install for daily use: `npm link` from the folder gives a `scribe` command on your PATH.

---

## 5. Key bindings (v1)

| Key | Action |
|---|---|
| `j` `k` `↓` `↑` | line |
| `d` `u` | half page |
| `space` `b` `PgDn` `PgUp` | page |
| `g` `G` `Home` `End` | top, bottom |
| `F` | toggle follow mode (Phase 2) |
| `r` | force reload |
| `?` | help overlay |
| `/` `n` `N` | search, next / previous match (Phase 4) |
| `o` `[` `]` | outline, previous / next heading (Phase 4) |
| `f` | link hints (Phase 4; `f` is no longer a page-down alias) |
| `w` `h` `l` `←` `→` | no-wrap mode, sideways scroll (Phase 4) |
| mouse drag | select and copy (Phase 4) |
| `Esc` | clear selection or search, else quit |
| `q` `Ctrl-C` | quit |

Diagram zoom keys are reserved in `TODO.md`.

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
| `beautiful-mermaid` layout quality on other diagrams is worse than on the two tested | Fallback listing per diagram; `TODO.md` carries an "accurate mode" via mermaid-cli and Chrome for people who want official layouts. |
| C4 constructs beyond those in your file (`Deployment_Node`, `Rel_U/D/L/R`, `UpdateElementStyle`) | Translator ignores what it does not know and reports it in the fallback listing rather than failing. |
| Terminal quirks: cell-size query unanswered, mouse mode leaking after crash | Timeouts on all queries; exit handler always restores the terminal; `--no-mouse` and `--no-images` flags. |
| Startup creeps past budget as features land | Spike B numbers are the baseline; a test asserts first-paint time on the fixture. |

---

## 9. Recorded pivot: Rust

If TypeScript cannot meet the budget in section 6, the equivalent Rust stack is: `ratatui` for the viewer, `ratatui-image` for Kitty/Sixel/iTerm2 images (handles Unicode placeholders and multiplexer re-upload), `pulldown-cmark` for parsing, `syntect` or `arborium` for highlighting, and the `mermaid-rs-renderer` crate (`mmdr`) in-process for diagrams. Known trade: `mmdr` rendered your C4 diagram cleanly but garbled the state diagram at the time of testing. `mdfried` is an existing Rust reader built on most of these pieces and is worth re-checking before starting a port.

The line model, the C4 translator's rules, the fallback listing format and the test corpus all carry over unchanged.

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
