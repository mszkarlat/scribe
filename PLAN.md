# scribe: the Rust rewrite

Plan written 2026-10-29 on `ftr/rust-rewrite`. The TypeScript implementation lives in `ts/` (9,930 lines in `ts/src`, 5,572 in `ts/test`, ~450 tests) and keeps running until the Rust binary replaces it. `ts/README.md` is the contract: every key, mode, flag and setting there must work the same in the Rust binary. `ts/PLAN.md` holds the decisions that got us here; its sections 6 (budgets) and 9 (pivot triggers) set the numbers below.

## 0. Done, and how it is measured

**Done means:** `cargo build --release` at the repo root gives a `scribe` binary that passes the ported snapshot corpus, the invariant corpora and `test/tui-smoke.py` against `ts/README.md`'s contract, meets the budgets below, and `ts/` is deleted.

**Shortest path:** port module by module in the data-flow order the TS code already has (document → layout → viewer → watch → nav → explorer → diff → diagram), each milestone checked against the TS output while both binaries exist, no redesign except where Rust forces one (threads instead of an event loop, cells instead of ANSI strings, a child process instead of a worker thread).

Success criteria. Each is a test or a bench script, measured on the same fixtures and with the same `--timing` flag as the TS numbers, on an idle M-series laptop (CI multiplies by `$PERF_SLACK`):

| # | Measure (fixture) | TS today | Rust target | Pivot trigger it answers (§9) |
|---|---|---|---|---|
| S1 | Launch to first paint, `architecture.md`, interactive | 85–140 ms + ~120 ms Node start | < 30 ms end to end | launch time floor |
| S2 | Piped render, `architecture.md --width 100`, whole process (`hyperfine`) | ~200 ms | < 25 ms | launch time floor |
| S3 | First highlighted view of a 45 KB TypeScript file (`ts/test/explorer.test.ts`) | 420 ms, on the UI thread | < 60 ms, and keys never wait on it | highlighting blocks keys |
| S4 | Full re-layout, 10,000 lines (28 × `architecture.md`) | < 500 ms budget | < 50 ms | layout blocks keys |
| S5 | A 50 MB plain-text / code file | not opened (2 MB preview cap; parse unbounded) | opens < 1.5 s, scroll redraw < 5 ms, RSS < 4 × file size | tens-of-MB files |
| S6 | Scroll redraw, any file | < 3 ms | < 2 ms | §6 |
| S7 | Diagram render, uncached, each of the three in `architecture.md` | ~60–170 ms | < 300 ms, in a child process, never on the paint path | §6 |
| S8 | Live reload with unchanged diagrams, visible latency | < 100 ms budget | < 30 ms | §6 |
| S9 | Release binary size (macOS arm64, stripped) | n/a (Node + 40 MB `node_modules`) | < 15 MB | distribution |

S1–S4 and S6 are the three §9 triggers made measurable; S5 is the one the TS code could not fix cheaply.

## 1. Decisions

One line of rationale each, and what would change it. Versions are what crates.io showed on 2026-10-29.

| Area | Decision | Why | What would change it |
|---|---|---|---|
| Language, toolchain | Rust stable (≥ 1.89, comrak's MSRV), edition 2024, one binary, no async runtime: threads and one `mpsc` channel of events into the main loop | The TS code is one event loop; a channel loop is its direct equivalent and keeps every module synchronous and testable. tokio would add a runtime for four threads (input, watcher, highlighter, diagram child reader) | Nothing foreseeable |
| Package name | crate `scribe-md`, `[[bin]] name = "scribe"` | `scribe` on crates.io is taken (a text-editor toolkit, 0.10.0). It matches the `scribe-md` name the unreleased npm package had | — |
| Markdown parser | `comrak` 0.59 (`table`, `strikethrough`, `tasklist`, `autolink`, `footnotes`, `alerts`, `front_matter_delimiter = "---"`), AST walk, `sourcepos` on every node | The whole line model (anchor, change markers, `e`, `{` `}`) keys on per-node source line ranges, which comrak gives; it is cmark-gfm's port with the exact extension set the README promises. `pulldown-cmark` 0.13 is an event stream with no front matter or alerts, so we would rebuild the tree ourselves | A `sourcepos` defect we cannot work around; or comrak's time on the pathological corpus (2,000-deep lists, 100k items) being worse than TS, in which case the document-size cap moves earlier |
| Highlighter | `syntect` 5.3 with `two-face` 0.5 on Oniguruma (`regex-onig` / `syntect-onig`), settled at M2 by measurement (2026-10-29, below), `HighlightLines` per line, on a highlight thread | Measured on `bench/fixtures/sample.ts` (48 KB TypeScript, release build): `fancy-regex` 641 ms, Oniguruma 124 ms, TS (shiki, Oniguruma WASM) about 270 ms. On 2,000-character pathological lines (java `a a …`, ts `a = …`, perl `s/…`, ruby, c, rust, html) Oniguruma took 0.6–15 ms and `fancy-regex` 4–146 ms; none hung, the line cap bounding both. So `fancy-regex` was clearly slower than TS and Oniguruma hung on nothing: the switch rule held. Scopes are TextMate's, so `highlight.ts`'s scope → 16-colour map ports as is (TypeScript, YAML and bash in the fixtures come out byte for byte as TS's, colours included); 213 syntaxes; the TS 128 KB block cap is dropped: the whole file is highlighted top to bottom on the highlight thread, the first 64 lines sent at once and then a chunk per 100 ms of work, painted as they come; rows past the pass stay plain until it reaches them. The 2,000-character line cap stays: it bounds the regex work per line | The Oniguruma C build blocking cross-compilation: `fancy-regex` (5× slower on TypeScript, never hangs). Both failing: `arborium` with a curated `lang-*` list |
| Coverage contract | "any extension shiki knows (~240)" becomes "any syntax `two-face` ships (213)"; unknown language → plain, never an error. Missing against shiki: mermaid (fences shown as source are plain), `jsonc`, `json5`, `sed`. The README line changes when the README moves to the root (M10) | Neither Rust option reaches 240 | — |
| Terminal / TUI | `ratatui` 0.30.2 + `crossterm` 0.29 (`use-dev-tty`), confined to `src/term/` and `src/ui/`; layout and nav stay pure and produce `Row`s | A `Buffer` of cells replaces `style/cells.ts` (overlays become cell writes), `Rect` arithmetic covers the explorer split, boxes and prompts, and `TestBackend` gives frame tests without a pty. mdfried proves this exact pair compiles and ships | ratatui's buffer diff mangling placeholder cells, or a frame costing > 5 ms on a 300 × 100 screen: drop to direct crossterm writes of the same `Row`s (the swap stays inside `src/ui/`) |
| Row model | `Row { text: String, runs: Vec<StyleRun>, meta }`: style runs over byte ranges, cells computed only for the visible slice | A per-cell struct for a 50 MB file is a gigabyte; runs keep rows near the source size (S5). Overlays (search, selection, numbers, markers) are applied at paint in cell space, as `cells.ts` did in document columns | — |
| Width | `unicode-width` 0.2.3 + `unicode-segmentation` for graphemes, one memoising `text_width` | The only maintained choice; `string-width` (JS) and it disagree on some emoji/ZWJ sequences, which `edge-cases.md` exercises | — (divergences are accepted per case, §5) |
| Image protocol | Own Kitty encoding, a port of `kitty.ts` + `diacritics.ts` (~50 lines): PNG (`f=100`) chunked, id in the foreground colour, `a=d,d=A` on quit, re-transmit after `e`; placeholder rows are ordinary rows in the line model | The TS behaviour is small, exact and tested byte for byte by the smoke test (probe shape, `a=T,U=1`, `a=d,d=A`). `ratatui-image` (11.1.0 stable and 12.0-rc both pair with ratatui 0.30) is a widget-owns-area model with its own stdio probe and raw RGBA transmission; bending it to rows-in-a-document, our OSC 10/11 probe and delete-on-quit is more code than the port | Wanting Sixel / iTerm2 / tmux passthrough (`BACKLOG.md`): adopt `ratatui-image`'s protocol modules then |
| Mermaid | `mermaid-rs-renderer` 0.3.1 (MIT), `default-features = false`, SVG in-process → `resvg` 0.49 → PNG; rendered in one long-lived worker process (`scribe --render-diagram`, decided 2026-10-29): started at the first diagram, one render at a time, fences in and PNGs out as length-prefixed messages over its stdin / stdout, killed and restarted when a render passes the 20 s deadline or the worker dies, rendering stopped after 3 timeouts until a render succeeds (the TS rule) | 0.3.1 is a different library from the 0.1 that garbled the state diagram: 23 types including native C4, state, sequence, class, ER, themes as public `String` fields (`background`, `primary_text_color`, `line_color`, `font_family`) set from the terminal's OSC 10/11 colours, ~1–50 ms per render. A Node helper with `beautiful-mermaid` would put back the 120 ms Node start and a Node dependency, which this port exists to remove. A process is the only way to enforce the deadline (Rust threads cannot be killed) and it isolates panics and memory; one long-lived worker loads fonts once (a cold fontdb load is 50–150 ms) instead of once per diagram, as the TS worker thread does | The M7 visual gate failing on `architecture.md`'s three diagrams: the worker gains plan B, `beautiful-mermaid` (the TS renderer) run in an embedded `rquickjs` engine with native `resvg` rasterising, still one binary with no Node. Measured 2026-10-29: the state diagram takes 74 ms in Node and 108 ms with the JIT off (`node --jitless`, a stand-in for an engine without one); QuickJS is slower again, an estimated 200–400 ms, off the paint path. Its costs: the QuickJS C build, ~2–3 MB of embedded JS (mostly `elkjs`), shims for what `elkjs` expects of its host, and the C4 translator ported after all (`beautiful-mermaid` rejects `C4Context` / `C4Container`). Preferred to avoid; built only if the gate fails, since rendering diagrams properly is why scribe exists |
| C4 | Drop `c4.ts` (the C4 → flowchart translator) unless the M7 gate shows mmdr's native C4 worse than the translation | 192 lines whose reason to exist was a renderer without C4 | The gate, or plan B (above), which needs it |
| Diagram fallback listings | Port `fallback.ts` unchanged | Always-correct text; it is the fallback for `--no-images`, piped output, failed renders and unsupported terminals, independent of the renderer | — |
| File watching | `notify` 8.2 (kqueue on macOS; inotify on Linux), the file and its folder watched, our own debounce (no `notify-debouncer-mini`; settled at M3) | FSEvents / inotify with the rename handling chokidar gave; the three TS rules port verbatim: 50 ms debounce, identical write ignored, empty read retried once after 150 ms | notify 9 stable: upgrade, no design change |
| Git | Shell out to `git` with the TS rules (`-c core.fsmonitor=false`, `--no-optional-locks`, scrubbed `GIT_*` env, `-z`, byte-exact status parsing) | `git grep`, `status --porcelain`, `ls-files` and `cat-file` have no drop-in `gix` equivalents with the same semantics; git is already a `--health` requirement; no libgit2 build | `git status` taking > 50 ms per refresh in a large repo: `gix` 0.90 for status only |
| Line diff | Port `diff.ts` (Myers with the work budget) | 146 lines with tests that pin hunk boundaries; `similar` 3.2 would be fine but its hunks could differ at edges and break parity tests | — |
| Config | `toml` 1.1 + `serde` with `deny_unknown_fields`, `rename_all = "kebab-case"`, errors exit 2 with file and reason | The strict "unknown setting stops scribe" rule falls out of serde | — |
| Arguments | Hand-written parser, a port of `args.ts` | Keeps the usage text, exit codes (2 for usage, 1 for unreadable file), `--` and `-` semantics identical; clap would reword every message | — |
| Clipboard, links, editor, shell | `std::process::Command` ports of `clipboard.ts` (OSC 52 + `pbcopy` / `wl-copy` / `xclip`), `links.ts` (`open -u` from `/`, realpath checks), `editor.ts`, `shell.ts` | No `arboard` (links X11/objc) and no shell interpolation, as decided for TS | — |
| Snapshots | `insta` 1.49 for Rust snapshot tests, seeded from the TS corpus | Standard review flow (`cargo insta review`) | — |
| Errors | Typed enums where a caller branches (config, args, read errors by kind); `anyhow` only in `main` for the final message. No `unwrap` outside tests | The no-swallowed-errors rule; `Result` everywhere the TS threw | — |
| Release | `cargo-dist` 0.32 (still releasing: 0.32.0 on 2026-05-22): GitHub release archives, shell installer, Homebrew tap formula; no npm package (decided 2026-10-29) | One config produces every channel | cargo-dist going unmaintained: a hand-written release workflow with the same artifacts |

## 2. mdfried

Checked 2026-10-29: `benjajaja/mdfried` 0.22.8 (2026-10-13), 537 stars, **GPL-3.0-or-later**, as is its `mdfrier` crate. scribe is MIT, so **no code is borrowed**. It is also a different product: headings drawn as images, a tree-sitter-md parser producing styled lines, `arborium` highlighting, mermaid through `mermaid-rs-renderer` 0.2.2 or external `mmdc`, URL and GitHub sources; no live reload, explorer, diff modes, or editor hand-off.

What it gives us is evidence, not code: ratatui 0.30.2 + crossterm 0.29 (`use-dev-tty`) + notify 8 + mermaid-rs-renderer co-compile on Rust 1.86; a worker thread for images is workable; a first-run font check (`what-terminal-font`) is something `--health` may want later. Its 180–200 MB unstripped binaries are the warning against `arborium all-languages` (§1), though it also links cosmic-text, reqwest and tokio, so the share is a guess until S9 is measured.

## 3. Crate layout

Repo root, grouped by domain, one module per TS domain. Pure modules (`document`, `layout`, `style`, `nav`, `diagram::fallback`, `explorer::tree`) take and return plain values and import neither ratatui nor crossterm; I/O sits in `term`, `ui`, `watch`, `explorer::files`, `diagram::service`.

```
Cargo.toml                 package scribe-md, bin scribe
src/
  main.rs                  ts/src/cli.ts: args → mode (piped | file | folder | stdin) → run; --render-diagram child entry
  args.rs                  ts/src/args.ts
  config.rs                ts/src/config.ts
  health.rs                ts/src/health.ts
  atomic.rs                ts/src/atomic.ts (0600 files, 0700 dirs, exclusive temp + rename)
  document/
    mod.rs                 ts/src/document.ts: parse (comrak), sanitise every string node, file kind by name / #!
    read.rs                ts/src/readfile.ts: stat, open non-blocking, fstat (FIFO and device safe)
  layout/
    mod.rs row.rs inline.rs wrap.rs table.rs code.rs
                           ts/src/layout/*: AST → Vec<Row>; row.rs is the Row model (PLAN §2.2 line model)
  style/
    theme.rs text.rs       ts/src/style/theme.ts, text.ts (widths, graphemes, sanitise)
    overlay.rs             ts/src/style/cells.ts: restyle / slice a Row in cell space at paint
  highlight/
    mod.rs                 ts/src/highlight.ts: syntect, scope → 16 colours, token cache, the highlight thread
    languages.rs           file names and extensions → syntax (CODE_FILE_NAMES, codeLanguage)
  term/
    screen.rs              ts/src/term/screen.ts: raw mode, alt screen, synchronised output, mouse, cursor
    input.rs               ts/src/term/input.ts: the input thread over raw /dev/tty bytes (not crossterm's parser): key / mouse / paste decoding, terminal replies as Event::Reply
    caps.rs                ts/src/term/caps.ts: Kitty query, CSI 16 t, OSC 10/11, DA1, timeout
    child.rs               ts/src/term/child.ts: hand the tty to the editor or shell and take it back
  ui/
    viewer.rs              ts/src/viewer.ts (state and modes; ~2,400 TS lines split four ways)
    keys.rs                key routing by mode, [keys] remaps
    paint.rs               rows + overlays → ratatui Buffer; status bar; boxes (help, outline, finder, panel)
    events.rs              the Event enum and the main loop over the mpsc channel
  nav/                     ts/src/nav/*: anchor changes clipboard command complete diff editor links numbers outline removed row search select shell state
  explorer/                ts/src/explorer/*: files finder grep icons load meta pane status tree
  diagram/
    detect.rs render.rs raster.rs kitty.rs fallback.rs cache.rs service.rs
                           ts/src/diagram/* minus worker.ts (service spawns the child) and c4.ts (pending the M7 gate)
  watch.rs                 ts/src/watch.ts
tests/
  fixtures/                moved from ts/test/fixtures (same files, plus the 50 MB generator script)
  snapshots/               insta snapshots, seeded from ts/test/__snapshots__
  render.rs invariants.rs perf.rs security.rs
                           integration tests over the public modules; unit tests live in each module
test/
  tui-smoke.py             moved from ts/test, command taken from $SCRIBE_CMD
  MANUAL.md
bench/
  bench.py session.py fixtures.py
                           black-box benchmarks of any scribe command (§5); written 2026-10-29
  fixtures/                architecture.md, filler.md, sample.ts: the inputs, independent of ts/
  results/                 JSON per run: the TS baseline, then each Rust run
scripts/
  snap-from-ts.py          one-off: vitest .snap → tests/snapshots (deleted with ts/)
```

Threading model: main thread owns the terminal and all state; input thread (crossterm `read` on `/dev/tty`), watcher thread (notify), highlight thread (one job at a time, newest wins, results posted as `Event::Highlighted`), one reader thread for the diagram worker. Every other thread only sends `Event`s; no shared mutable state.

## 4. Milestones

In order, thinnest slice first; each is usable alone and is verified before the next starts. Navigation (M4) comes before the explorer and diagrams because the explorer's content search and `d`'s markers reuse the document search and the change-marker code, and `e` lands with live reload (M3) because both share the reload-and-anchor path. "Lines" are Rust lines including in-module tests (TS → Rust lands at about 1.3×).

| M | Build | Done means | Verified by | Lines |
|---|---|---|---|---|
| M0 Toolchain and piped render | `rustup` stable; `cargo init`; `args.rs`, `document/`, `layout/` (all block and inline kinds, tables, framed code without highlighting, front matter, footnotes, alerts, HTML), `style/text.rs`, piped output with `--width`, `--color` off | `scribe --width 80 FIXTURE.md` is byte-identical to the TS plain snapshot for all 10 fixtures × 40 / 80 / 120, barring listed width divergences; S2 met | `tests/render.rs` (insta, seeded by `scripts/snap-from-ts.py`), `tests/invariants.rs` (CommonMark + GFM json: no dropped text, no line past width); `hyperfine` | 2,800 |
| M1 Viewer | `term/screen.rs`, `term/input.rs`, `ui/` with scroll keys, mouse wheel, resize with the anchor (`nav/anchor.rs`), status bar, help, `q` / `Ctrl-C` / `Esc` rules, positions (`nav/state.rs`), `--no-mouse`, `--no-restore`, `/dev/tty` keys; a panic hook and SIGINT / SIGTERM / SIGHUP handlers that leave the alternate screen, turn mouse reporting and raw mode off and show the cursor before exiting (TS: `leaveAllScreens` in `cli.ts`'s crash handler); the smoke test's screen emulator (§5) | The first section of `tui-smoke.py` (alt screen, keys, help, status, exit status, left alt screen) passes with `SCRIBE_CMD=target/debug/scribe`, and still passes against TS; a forced panic leaves the terminal usable; S1, S6 met (`bench/bench.py --only startup,first-paint,scroll`) | smoke test; `TestBackend` frame tests replacing `viewer-keys.test.ts` | 1,800 |
| M2 Highlighting and other files | `highlight/`, the highlight thread, token cache, `--color` piped, whole-file code views by name / extension / `#!`, the README coverage line updated | `architecture.md @80` colour snapshot matches after SGR normalisation; S3 met: keys answer while a 45 KB TS file highlights; the regex engine settled (§1, Highlighter): `fancy-regex` and `syntect-onig` builds run `bench/bench.py --only highlight,sweep` beside the TS baseline and the pathological lines, and the result is recorded here | `tests/render.rs`, `tests/perf.rs`, a `TestBackend` test that scrolls during a highlight | 900 |
| M3 Live reload | `watch.rs`, `r`, `nav/diff.rs`, `nav/changes.rs` (markers, flash, `{` `}` with the tint), `F`, `z`, `e` hand-off (`term/child.rs`, `nav/editor.rs`) | The reload, follow, empty-rewrite and editor sections of the smoke test pass; S8 met | smoke test; ports of `watch`, `changes`, `editor`, `anchor` tests | 1,300 |
| M4 Navigation | `/` `n` `N`, numbered results, `o` `[` `]`, `f` hints with the link rules, `w` `h` `l`, mouse selection with copy, `c`, double / triple click, paste handling | The navigation sections of the smoke test pass; `nav` unit tests ported | smoke test; ports of `nav`, `input`, `security` (links, controls) tests | 1,900 |
| M5 Explorer | `explorer/` tree, pane, load with notices, finder (`o` `p`, git ls-files), `m` meta strip, icons, `t` `<` `>`, `l` `h` cd, `!` with completion and the panel, `cd -` | `scribe DIR` browses the repo as the README says; the explorer section of the smoke test passes | smoke test; ports of `explorer`, `files`, `meta`, `status`, `command`, `complete`, `shell` tests | 2,400 |
| M6 Diff modes and content search | `d` / `D`, `--diff`, `git status` parsing, HEAD base, removed lines inline (`nav/removed.rs`), File Diff banner with arrows, `s` / `/` content search through `git grep`, `r` re-lists (no folder watcher, as in TS; a live refresh while git changes is planned for after M10, see §6) | Reviewing an agent's changes on this repo works end to end; the diff section of the smoke test passes | smoke test in a temp git repo; ports of `status`, `removed`, `changes` tests | 1,100 |
| M7 Diagrams | `term/caps.rs` probe after first paint, `diagram/` with the worker process (plan B only if the gate fails), resvg, Kitty encoding, disk cache (versioned, validated, pruned), fallback listings, `--no-images`, `--no-cache` | The diagram section of the smoke test passes (probe shape, `a=T,U=1`, placeholders, `a=d,d=A`, cache); **visual gate:** `architecture.md`'s three diagrams and `spikes/visual-check.md` look right in Ghostty and a herdr pane, state diagram included; S7 met | smoke test; dimension and no-panic tests (CI has no fonts); the gate by eye, recorded in this file | 1,400 |
| M8 Config, health, stdin | `config.rs` with `[keys]`, `--config` template, `max-width`, `explorer-width`, `icons`; `health.rs`; stdin modes; `--timing` | Every flag and setting in the README works; the stdin section of the smoke test passes | ports of `config`, `health`, `stdin`, `args` tests | 700 |
| M9 Benchmark against TS | `bench/bench.py` run with both targets on an idle machine, full size (`--target ts="node ts/bin/scribe.js" --target rust=target/release/scribe --json bench/results/DATE.json`); any metric where Rust is slower than TS is fixed or written up here with its reason | Every S1–S9 target met or explained; the table (startup, piped, first paint, highlight, scroll, search, reload, explorer and content search, diagram, the size sweep with each kind's largest size within budget) is pasted into this file; go / no-go for M10 | `bench/` results JSON committed beside the TS baseline | 0 (suite exists) |
| M10 Replace | S5 (the 50 MB file), the security checklist (§7) walked, CI on ubuntu + macOS, `cargo-dist` release config, README / CHANGELOG / ARCHITECTURE.md rewritten for the crate, `ts/` deleted | A tagged pre-release installs through the shell installer and Homebrew tap; `ts/` is gone and every test above runs at the root | CI green; `scripts/startup-bench.sh` numbers recorded here | 400 |

Total ≈ 14,700 lines. M0–M2 are the proof that the port is worth finishing (S1–S4 all measured by the end of M2); stop and reassess there if any is missed by more than 2×.

## 5. Test strategy

- **Parity gate from M0.** `ts/test/__snapshots__/snapshots.test.ts.snap` holds the plain render of every fixture at three widths and one colour render. `scripts/snap-from-ts.py` turns it into insta snapshots once; the Rust `render` test must match them. Plain text must be byte-identical; the colour snapshot is compared after normalising SGR (escape ordering differs between shiki tokens and syntect tokens even when the colours agree). A divergence is accepted only with a reason written next to the snapshot: a `unicode-width` answer that is more correct than `string-width`'s, or a deliberate fix. Expect a handful from `edge-cases.md`.
- **Invariant corpora carry over whole.** `commonmark-spec.json` and `gfm-spec.json` drive the same three invariants as `invariants.test.ts` (no dropped text, no line past width, style closed at every row end). They are the mechanical meaning of "every markdown construct".
- **Unit tests port with each module.** The ~450 vitest tests become `#[cfg(test)]` tests in the module they test, in the same milestone; the port of a module is not done until its test file is. `security.test.ts` becomes `tests/security.rs` and is the checklist for §7.
- **Frame tests replace the fake terminal.** `viewer-keys.test.ts` and the explorer's frame assertions run against ratatui's `TestBackend`: feed `Event`s, assert the buffer. No pty needed.
- **`tui-smoke.py` drives both binaries, after one harness change at M1.** Every `pty.fork()` exec line takes `$SCRIBE_CMD` (default `node ts/bin/scribe.js` while `ts/` exists). Its checks are of two kinds. Protocol checks are contract and stay byte-exact on the raw stream: synchronised-output frames (`CSI ?2026h`), alt screen, the probe (`ESC _ G i=31,` without `q=1`, `CSI 16 t`, DA1 last), `a=T,U=1`, `U+10EEEE` cells, `a=d,d=A` on quit, OSC 52 copies, exit statuses. Content checks (`'scroll one line' in out`, `'APPENDED-ONE' not in out`) search the raw bytes too, which only works because the TS viewer repaints whole rows; ratatui writes only the cells that changed, so unchanged text never reappears and changed text can arrive split by cursor moves. At M1 the content checks move to screen state: the pty bytes go through a terminal emulator (`pyte`, vendored or a test dependency) and the checks read its screen, which also makes the negative checks mean "not on screen" rather than "never sent". The change lands as its own commit and must pass against TS before any Rust check counts. crossterm must emit `BeginSynchronizedUpdate` per frame or the frame counter never moves. Coverage added with the port: PTY sections for `d`, `D`, `--diff`, `s`, `p`, `--config` and `--health`, which landed after the smoke test was written.
- **Snapshot parity covers all three `.snap` files**: `snapshots.test.ts.snap` (renders), `diagram.test.ts.snap` (fallback listings, C4 translation while it exists) and `files.test.ts.snap` (explorer listings), each seeded into insta by `scripts/snap-from-ts.py`.
- **Differential check while both exist.** A script renders every fixture and both spec corpora through both binaries piped and diffs; run before each milestone merge until M10.
- **Perf.** `tests/perf.rs` asserts S3–S6 and S8 in-process with `$PERF_SLACK`. `bench/bench.py` measures both binaries from the outside (pseudo-terminal, keys, files on disk; Python standard library, no `--timing` needed) and is the comparison: startup, piped render, first paint, highlight, scroll, document search, live reload, explorer and content search, uncached diagram, and a size sweep (64 KB doubling to 64 MB, markdown and code) that reports each kind's largest size whose first frame is under 200 ms and whose `j` p95 is under 16 ms. The TS baseline is in `bench/results/`; the suite runs at M2 (partial: the targets that exist) and in full at M9. S9 is `ls -l target/release/scribe`.

## 6. Fate of `ts/`, distribution

- `ts/` stays, untouched, as the reference implementation until M10; CI keeps running it from `ts/` until then. It is deleted in one commit at M10, after tagging the last commit that has it `archive/ts-reference`. `ts/PLAN.md`, `BACKLOG.md` and `CHANGELOG.md` are folded into root files at M10: BACKLOG items that still apply carry over, the CHANGELOG's 0.1.0 entry becomes the Rust 0.1.0 entry with a line saying the implementation is Rust.
- **No npm package** (decided 2026-10-29). `scribe-md` 0.1.0 was never published, so nobody installs scribe through npm today; it is started from the `/scribe` skill and installed with Homebrew or `cargo install`. `ts/package.json` goes with `ts/`.
- **After M10:** `d` / `D` refresh live while git's state changes (a watcher on the worktree plus `.git/index` and `.git/HEAD`, debounced), so a commit or an agent's new file shows without `r`. TS has no such watcher; it is new behaviour, kept out of the port so parity stays checkable.
- Channels at 0.1.0: GitHub release archives (macOS arm64 / x86_64, Linux x86_64 / arm64), the cargo-dist shell installer, a Homebrew tap (`brew install mszkarlat/tap/scribe`), and `cargo install scribe-md`. Windows stays unsupported (the README says so; `sh`, `xdg-open`, `/dev/tty`).

## 7. Risks and footguns

| Risk | Mitigation |
|---|---|
| **Terminal replies typed as keys.** Two TS review rounds went into this ("replies are never keys, whole or split at any byte, before or after the probe's timeout"). crossterm's event parser does not hand back raw OSC / APC / DCS strings, so it cannot keep that rule | crossterm is used for raw mode, the alternate screen, mouse-mode toggles and output only. Keys come from our own decoder over raw `/dev/tty` bytes: the port of `input.ts` (SGR mouse, bracketed paste, the 50 ms lone-ESC and 500 ms held-sequence bounds, APC / OSC / DCS / PM / SOS and unknown CSI returned as `Event::Reply`) with `input.test.ts` ported alongside. The probe (`caps.rs`) consumes replies from that stream whenever they arrive, so it needs no sequencing against the input thread. The riskiest piece of `term/`; built in M1 (keys) and M7 (probe) against the smoke test's slow-reply phase |
| **Diagram work cannot be stopped in a thread** (mmdr's layout is super-linear; the TS 20 s deadline killed the worker) | The worker process (`scribe --render-diagram`) with deadline, kill and restart, the 50 KB fence cap and the pixel budget ported; a render that kills the worker fails only its fence |
| **mmdr needs a font** (fontdb; a missing face gives no widths, so labels overflow, and minimal Linux hosts and containers often have no sans-serif face) and writes its own cache under `$XDG_CACHE_HOME/mmdr/font-cache` | A fallback font is bundled (decided 2026-10-29): a permissively licensed sans-serif subset (DejaVu Sans or Inter, Latin + box drawing, ~150 KB, `include_bytes!`) loaded into fontdb only when it finds no sans-serif face, so system fonts still win; `--health` reports which font mmdr resolves; CI diagram tests assert dimensions and no panic, and with the bundled font they can also assert label geometry; the M7 gate is by eye |
| **mmdr output quality on state / sequence diagrams** | The M7 gate on the three `architecture.md` diagrams; the text listing stays the fallback; plan B is `beautiful-mermaid` in an embedded `rquickjs` engine inside the worker (§1, Mermaid), never a Node helper |
| **Regex super-linearity in syntect**, more exposed now that the 128 KB block cap is gone | `fancy-regex`'s backtracking limit turns a runaway pattern into an error and a plain line (an Oniguruma switch at M2 would lose that and needs this row again); the 2,000-character line cap ports verbatim; highlighting runs on its own thread so keys never wait; a stuck highlight thread is abandoned (newest job wins) and the file stays plain. The pathological lines from `security.test.ts` run through the highlighter in `tests/security.rs` with a time bound |
| **Width disagreements** between `string-width` and `unicode-width` break snapshots | Decided per case at M0 (§5); the width cache and `splitByWidth` port as one grapheme splitter |
| **Memory on tens-of-MB files** | The run-based `Row` (§1); S5 measured by the M9 size sweep with RSS, not only time |
| **Binary size creep** (S9) | `two-face` not `arborium all-languages`; mmdr without `cli` and `png` (we own the resvg step); `strip = true`, `lto = "fat"`, `codegen-units = 1` in the release profile; S9 measured at M2 and M7 |
| **Fonts twice at raster time**: mmdr's SVG keeps labels as `<text>` (only its scene API outlines them), so resvg must be built with `text` and load the same system fonts; a cold fontdb load is 50–150 ms | It happens in the diagram child, never on the paint path; the child's first render warms it and mmdr caches the face on disk; `--health` reports the resolved font |
| **The security review (2026-10-16) is forgotten in the port** | Checklist, ported as `tests/security.rs`: strip controls, C1, bidi and U+10EEEE from the document, file names and status; `open -u` from `/` with canonical URLs and realpath checks on local targets; 0600 / 0700 atomic writes; stat-then-fstat for every file browse mode may show; bounded diagram input and pixels; 4 KB held-sequence and 64 KB paste bounds; `--width` cap 10,000; OSC 52 size cap when a tool exists |
| **Scope map drift**: syntect's syntaxes name scopes slightly differently from shiki's grammars for the same language | The colour snapshot is compared normalised; the map is tuned on `visual-check.md` at M2 |
| **ratatui's buffer and Kitty placeholders** (fg colour carries the image id; a diff that merges cells breaks it) | Placeholder cells are written with explicit `Color::Rgb` and the diacritic graphemes, as ratatui-image does; a `TestBackend` test asserts the cell bytes; the smoke test asserts them on the wire |
| **Port fatigue**: 15k lines with no user-visible change until M10 | Each milestone is runnable and compared with the TS binary; M0–M2 decide whether to continue (§4) |

## 8. Size, in one place

M0 2,800 · M1 1,800 · M2 900 · M3 1,300 · M4 1,900 · M5 2,400 · M6 1,100 · M7 1,400 · M8 700 · M9 0 · M10 400 ≈ 14,700 lines of Rust, tests included; the viewer and explorer are a third of it. The TS reference is 9,930 + 5,572 lines.

## 10. Progress

| M | Done | Result |
|---|---|---|
| M0 | 2026-10-29 | `scribe --width W FILE` byte-identical to the TS plain snapshots for 13 of 18 fixture × width cases; the other 5 are the text-presentation emoji width (Rust is right, TS is a cell off: `tests/snapshots/DIVERGENCES.md`). All 676 CommonMark + GFM examples pass the invariants; a differential against TS differs in 4, each explained there. remark's list spread (a blank line between items, or inside one item) is computed from comrak's source positions. Snapshot parity reads the vitest `.snap` directly instead of seeding insta (no conversion script while `ts/` exists). S2: piped `architecture.md` 3.1 ms (TS 237 ms); startup 1.6 ms (TS 110 ms); 8 MB markdown piped 0.53 s, 464 MB RSS (TS 12 s, 1.65 GB) |
| M1 | 2026-10-29 | The viewer: ratatui + crossterm (raw mode and size only; scribe writes its own mouse and paste modes and decodes keys itself, a port of `input.ts`), one synchronised update per frame, input and signal threads into one channel, a panic hook and SIGTERM / SIGHUP / SIGINT that put the terminal back, `/dev/tty` keys when the document is piped, remembered positions (same `positions.json` as TS; a corrupt one is reported, not overwritten). `Line` keeps styled segments; piped output renders them. The smoke test reads an emulated screen (pyte) for text and the raw stream for protocol: its `viewer` section passes on both binaries. S1: first frame 5–7 ms (TS 178 ms); S6: `j` p95 1.2 ms on 4 MB (TS 359 ms) |
| M2 | 2026-10-29 | Highlighting on its own thread with a block cache; the viewer re-lays out on highlight progress at most every 100 ms (or twice a layout's cost). Oniguruma, not `fancy-regex` (§1, Highlighter). Colour snapshot equal to TS outside mermaid fences. S3: `sample.ts` first frame 7 ms, highlighted top within ~30 ms, whole file 138 ms (TS 154 / 418 ms); a 512 KB file is highlighted whole in 1.2 s in the background (TS shows it plain past 128 KB) |
| M3 | 2026-10-29 | Live reload, change markers (▎ ▔ ▁, the flash, `{` `}` on grey), follow and jump modes, `r`, and the `e` hand-off: the input thread polls and pauses while the editor has the terminal, SIGINT is ignored and SIGTERM / SIGHUP wait for it to return, and every cell is repainted after (ratatui's `resize`; `Terminal::clear` would ask for the cursor position, whose reply the input thread would take). The watcher uses `notify` on kqueue on macOS, watching the file and its folder and re-attaching after a rename-save: FSEvents took 60–70 ms to report a write, kqueue 0.1 ms; the first event after a quiet spell is read at once, later ones in the burst debounced. Smoke sections `reload` 9/9 and `changes` 35/35; `editor` 20/26 (the rest need M4's `]` and clicks, and M7's images). S8: append to frame 3 ms (TS 68 ms) |
| M4 | 2026-10-29 | Navigation: `/` `n` `N` with numbered results, `o` outline and `[` `]`, `f` link hints with the TS link rules (schemes and file types checked, real paths, `open -u` from `/`), `w` no-wrap with `h` `l` and the wheel, mouse selection with double / triple click and drag past the edges, OSC 52 copy plus the clipboard tool on a thread, `c`, pastes into the search prompt, and a click setting `e`'s line. Overlays are a port of `cells.ts` (a cell per column, a later overlay replacing an earlier one). Smoke sections `navigation` 30/30, `numbers` 23/23, `restore` 5/5, `editor` 24/26, `review` 42/48 (the rest need M7's probe and M8's `--timing`) |

## 9. Sources checked, 2026-10-29

crates.io: comrak 0.59.0 (2026-10-26, MSRV 1.89) · pulldown-cmark 0.13.5 · syntect 5.3.0 · two-face 0.5.2+bat-0.26.1 · arborium 2.18.2 (113 `lang-*` features, no mermaid) · ratatui 0.30.2 (2026-06-19) · ratatui-image 11.1.0 stable and 12.0.0-rc.3 (both ratatui ^0.30.1; kitty.rs uses `a=T,U=1` placeholders and raw RGBA) · crossterm 0.29.0 · mermaid-rs-renderer 0.3.1 (2026-07-06, MIT, 23 diagram types, `Theme` fields public, fontdb system fonts, resvg/usvg ^0.47 optional) · resvg 0.49.0 · notify 8.2.1 stable, 9.0.0-rc.7 · notify-debouncer-full 0.7.0 · gix 0.90.0 · git2 0.21.0 · toml 1.1.8 · unicode-width 0.2.3 · similar 3.2.1 · insta 1.49.0 · cargo-dist 0.32.0 (2026-05-22) · `scribe` taken (0.10.0, library), `scribe-md` free. mdfried 0.22.8 (2026-10-13), GPL-3.0-or-later, deps: ratatui 0.30.2, ratatui-image 12.0.0-rc.2, crossterm 0.29 `use-dev-tty`, arborium 2.18.2 `all-languages`, mermaid-rs-renderer 0.2.2, notify 8.1 + notify-debouncer-mini 0.6, resvg 0.47; release binaries 180–200 MB.
