# Rust Rewrite Plan: `scribe`

## 1. Definition of Done & Measurable Success Criteria

**Done means:** A single native `scribe` binary built at the repo root matches every flag, key, mode, output rule, and security invariant in [ts/README.md](ts/README.md), passes the ported unit/invariant/snapshot/security suites plus [ts/test/tui-smoke.py](ts/test/tui-smoke.py), beats every [ts/PLAN.md §6](ts/PLAN.md#L503-L524) budget, and retires all three [ts/PLAN.md §9](ts/PLAN.md#L549-L562) pivot triggers.

**Shortest path (the 20% that unlocks the rest):** Prove the pure transform `markdown/code → Doc → Vec<Line> → piped stdout` against the existing CommonMark, GFM, and Vitest `.snap` corpus first (M0). Once `Line` metadata (`source`, `block`, `kind`, `code`, `links`, `scroll_from`) and `Cell` slicing match [ts/src/layout/index.ts](ts/src/layout/index.ts) and [ts/src/style/cells.ts](ts/src/style/cells.ts) byte-for-byte, every interactive subsystem (`viewer`, `nav`, `explorer`, `diagram`) ports mechanically over the same pure data model.

| Metric | TS Baseline ([PLAN.md §6](ts/PLAN.md#L503-L524), [§11](ts/PLAN.md#L572-L583)) | Rust Target | Budget / Pivot Trigger Addressed |
|---|---|---|---|
| Cold process start to `main()` | ~120 ms (Node + ESM load floor) | **< 10 ms** | §9 Trigger 1: launch-time floor |
| Time to first paint (1,000-line markdown / [architecture.md](ts/test/fixtures/architecture.md)) | 85–140 ms (< 200 ms budget) | **< 25 ms** | §6 first-paint budget + §9 Trigger 1 |
| Highlighting & layout key latency | 200–420 ms UI-thread block on 45–108 KB TS; 128 KB hard cap | **0 ms UI stall (< 5 ms key-to-frame)**; viewport-first chunked worker, no 128 KB cliff | §9 Trigger 2: highlighting/layout blocking keys |
| Full re-layout, 10,000-line markdown | < 500 ms | **< 40 ms** | §6 full re-layout budget |
| Scroll redraw (any file size) | < 3–5 ms | **< 1 ms** (one `write_all` of `rows` pre-rendered lines) | §6 scroll redraw budget |
| Large files (20–50 MB source / markdown / log) | V8 per-line heap limit; >2 MB notice | **< 150 MB RSS on 20 MB file; < 3 ms scroll redraw** | §9 Trigger 3: tens-of-MB files stay smooth |
| Diagram render, uncached | 56–170 ms (< 300 ms budget) | **< 50 ms** off-thread, 0 ms UI stall | §6 diagram budget |
| Live reload, unchanged diagrams | < 100 ms | **< 65 ms** (50 ms debounce + < 15 ms diff/parse/layout/paint) | §6 live-reload latency |
| Behavioural & visual parity | ~450 tests + ~160 PTY smoke checks | **100% pass** on invariants, uncoloured `.snap` corpus, security suite, and `tui-smoke.py` | [ts/README.md](ts/README.md) contract |

---

## 2. Decisions

Toolchain baseline: stable Rust (`rustup`, Edition 2024, `clippy -D warnings`), single binary crate at repo root (`package = "scribe-md"`, `[[bin]] name = "scribe"`), synchronous main event loop over `poll` + `std::sync::mpsc` + worker threads (no `tokio` runtime).

| Area | Decision | Rationale (one line) | What would change this decision |
|---|---|---|---|
| **Markdown parser** | **`comrak`** (arena AST + `sourcepos`, GFM tables/tasklists/strikethrough/autolinks/footnotes) + 15-line `---`/`+++` front-matter pre-split, converted iteratively into an owned `Doc` tree flattened at depth 100 | Gives 1-based `(start_line, end_line)` spans on every AST block—required by reading anchors, `e` hand-off, and change markers—while freeing the arena immediately and avoiding `RefCell`/lifetime contagion or `Drop` stack overflows. | `comrak` peak arena memory exceeding 250 MB on 50 MB markdown files, which would trigger streaming `pulldown-cmark` events with a byte-offset-to-line lookup table. |
| **Syntax highlighter** | **`syntect` (`default-fancy` pure-Rust regex) + `two-face`** (`extra_newlines` syntax pack) using [highlight.ts](ts/src/highlight.ts)'s exact 20 TextMate scope-to-16-colour rules, LRU block cache, and 256-line `ParseState` checkpoints on a worker thread | Covers 200+ languages/extensions matching `shiki` and [ts/README.md](ts/README.md#L5) with zero C build dependencies and exact TextMate scope parity, versus `arborium`'s ~70 languages and ~50 MB C grammar footprint. | `fancy-regex` taking > 50 ms on real 100 KB TypeScript/TSX files, in which case enable `syntect`'s C Oniguruma backend (`default-onig`) first, or add `tree-sitter` for the top 20 languages. |
| **Terminal / TUI layer** | **Direct ANSI engine over `rustix` (`termios`, `tcgetwinsize`, `poll`) + `signal-hook`**, porting [`Screen`](ts/src/term/screen.ts), [`KeyDecoder`](ts/src/term/input.ts), [`CapsProbe`](ts/src/term/caps.ts), and [`Cell`](ts/src/style/cells.ts) (**reject `ratatui` and `crossterm`**) | `scribe`'s terminal layer is 560 lines; `ratatui`'s sparse cell-diff output breaks [tui-smoke.py](ts/test/tui-smoke.py#L206-L214)'s `?2026h…\r\n…?2026l` frame parser, and `crossterm::event` swallows raw APC/OSC capability replies and complicates `/dev/tty` + `$EDITOR` hand-off. | Promoting built-in multi-pane text editing ([BACKLOG.md](ts/BACKLOG.md#L63)) or native Windows ConPTY support into scope. |
| **Image protocol** | **Port [`diagram::kitty`](ts/src/diagram/kitty.ts) directly (~60 lines + `base64` crate); reject `ratatui-image`** | Kitty virtual placements (`a=T,U=1`) + `U+10EEEE` diacritic cells treat diagram rows as ordinary scrollable text lines with zero widget state and preserve [tui-smoke.py](ts/test/tui-smoke.py#L103-L115)'s exact APC assertions. | Adding Sixel or iTerm2 inline graphics ([BACKLOG.md](ts/BACKLOG.md#L28)), which lack Unicode placeholders and require cursor-positioned redraws. |
| **Mermaid rendering** | **In-process `mermaid-rs-renderer` (`mmdr`) + `resvg` (`usvg`/`tiny-skia`/`fontdb`)**, keeping [`c4.ts`](ts/src/diagram/c4.ts) and [`fallback.ts`](ts/src/diagram/fallback.ts), isolated inside a persistent self-spawned `scribe --internal-diagram-worker` child | Keeps distribution a single self-contained binary (no Node runtime for Cargo/Homebrew users), renders in ~5–20 ms, and gives OS-killable 20 s timeout enforcement (`Child::kill()`) that `std::thread` cannot provide. | M7's gate check showing `mmdr` still garbles [architecture.md](ts/test/fixtures/architecture.md#L190-L210)'s 17-edge cyclic `stateDiagram-v2` (even via flat state-to-flowchart translation): embed `beautiful-mermaid`'s pure-JS bundle in `rquickjs` inside the worker and rasterise with native `resvg` (still one binary, no Node). |
| **File watching** | **`notify` crate** watching the target file's parent directory (filtered by filename) with a 50 ms debounce + 150 ms empty-read retry, and recursive worktree + `.git/index`/`.git/HEAD` (150 ms debounce) in `d`/`D` | Parent-dir watching survives atomic temp-file-and-rename saves on both macOS FSEvents and Linux `inotify`; falls back cleanly to manual `r` if Linux `max_user_watches` returns `ENOSPC`. | FSEvents latency or high watch overhead in huge monorepos during `d`/`D`, which would narrow the status watch to `.git/index`, `.git/HEAD`, and currently expanded tree directories. |
| **Git integration** | **Shell out to `git` via `std::process::Command`** with `-c core.fsmonitor=false`, `--no-optional-locks`, scrubbed `GIT_*` env vars, streaming NUL reader, and 50,000-entry `kill()` cap | Matches user `.gitignore`/worktree/index-v4 behaviour 100%, provides multi-threaded `git grep --untracked -I` for free, avoids linking `libgit2` or 80+ `gix` crates, and degrades gracefully when `git` is absent. | `git cat-file blob HEAD:<path>` spawn overhead exceeding 10 ms per cursor step in `d` mode, which would switch blob reads to one persistent `git cat-file --batch` pipe (still no `git2`/`gix`). |
| **Config & state parsing** | **`toml` (`parse` feature, `toml::Table`)** with hand-written strict validator + **`serde_json`** for `positions.json` and diagram cache `.json` | Direct `toml::Table` validation reproduces [config.ts](ts/src/config.ts#L90-L137)'s exact human-readable error strings and exit code `2` (which `serde` derive errors cannot match), while keeping compile time minimal. | Config schema growing past ~25 nested settings where typed `serde` deserialization outweighs exact custom error wording. |

> **Up-front footguns driving the architecture above:**
> 1. **Rust threads cannot be forcibly terminated** on a 20 s diagram deadline—hence self-exec `--internal-diagram-worker` over stdio pipes (~2 ms spawn once per Kitty session).
> 2. **Grapheme width mismatches (`unicode-width` vs JS `string-width`)** will break table borders, code frames, and snapshots if ZWJ/VS16 emoji or `U+10EEEE` + diacritic clusters (must equal width `1`) disagree—verify width rules in M0 before writing `cells.rs`.
> 3. **20,000 nested `>` quotes ([security.test.ts](ts/test/security.test.ts#L89-L91))** will stack-overflow Rust's recursive `Drop` unless `Arena → Doc` flattens nesting at `MAX_DEPTH = 100`.
> 4. **`--health` intentional delta:** Native `scribe --health` drops the `node >= 22` check ([health.ts](ts/src/health.ts#L44-L47)); it checks `config`, `git`, `editor`, `clipboard`, `shell`, `diagrams` (built-in renderer + system font availability), `terminal`/`images`/`background`, and `icons`, exiting `1` only on a broken config.

---

## 3. `mdfried` Evaluation

Checked current `benjajaja/mdfried` and its companion layout engine `mdfrier`:
- **What it is today:** A Rust terminal markdown viewer built around rasterized/Kitty-text-sized "Big Headers™" (with `chafa` C-library fallback), `mdfrier` (`pulldown-cmark` event stream → wrapped `ratatui` spans), `ratatui` + `ratatui-image`, and `arborium` (~70 tree-sitter grammars).
- **Decision: Do not build on or borrow crates from `mdfried` / `mdfrier`.**
  1. `mdfrier` discards block-level 1-based source line spans, leaf block IDs, inner code column ranges, link cell ranges, and `scroll_from` prefixes—breaking `scribe`'s reading anchor, Myers diff margin markers, inline `d` diff splicing, frame-free code selection, and exact-line `e` editor hand-off.
  2. Its visual design (graphic headers, 24-bit theme, `chafa` C dependency, 70-language `arborium`) conflicts directly with `scribe`'s 16-colour terminal-palette contract, 200+-language TextMate coverage, and existing snapshot corpus.
  3. Its `ratatui` + `ratatui-image` stack breaks [tui-smoke.py](ts/test/tui-smoke.py).

---

## 4. Crate Module Layout (Repo Root → `ts/src` Mapping)

Decomposes the 2,458-line [ts/src/viewer.ts](ts/src/viewer.ts) monolith into domain files with pure state transitions (`viewer/state.rs`, `keys.rs`, `mouse.rs`) separated from side effects (`app.rs` flat `Event` → `Effect` loop). Compact `Line` layout (~56 bytes vs V8 heap objects, boxing rare `heading`/`links` metadata) keeps 20–50 MB files small in RAM.

```text
Cargo.toml
src/
  main.rs                 # entry, panic/screen-restore hook, --internal-diagram-worker dispatch
  app.rs                  # top-level flat event loop (tty, signals, watchers, workers) & effects
  cli/
    mod.rs
    args.rs               # pure argv parser -> Result<Command, UsageError>
    config.rs             # $XDG_CONFIG_HOME/scribe/config.toml parser, validator, template writer
    health.rs             # pure healthChecks(Facts) + gather_facts (--health)
  io/
    mod.rs
    atomic.rs             # 0700 dir / 0600 exclusive-tmp + rename writer
    readfile.rs           # stat + O_NONBLOCK|O_NOFOLLOW + fstat FIFO/device-safe reader
    watch.rs              # notify single-file parent-dir watcher & git-status folder watcher
  document.rs             # sanitise, front-matter split, comrak -> owned Doc, file/shebang lang detection
  highlight.rs            # syntect + two-face, 16-colour scope theme, LRU + 256-line checkpoint worker
  style/
    mod.rs
    text.rs               # Style, Color, Segment, grapheme width + memo, SGR renderer, sanitise
    cells.rs              # column-indexed Cell slice, overlay, overwrite, wide-char edge snapping
    theme.rs              # 16-colour Theme constants, sidebar & current-change RGB background tints
  layout/
    mod.rs                # Doc -> Vec<Line>, definitions, footnotes queue, width/margin orchestration
    inline.rs             # phrasing nodes -> Vec<Segment>, soft-break linear join, autolink/badge rules
    wrap.rs               # width-aware word wrapping preserving styles and href metadata
    table.rs              # GFM box-drawing tables, column shrink, narrow stacked fallback, no-wrap
    code.rs               # rounded frames with label, `↳ ` soft-wrap continuations, bare whole-file rows
  term/
    mod.rs
    screen.rs             # raw mode, alt screen, ?2026 sync frames, ?1002/?1006 mouse, ?2004 paste, Drop
    input.rs              # stateful KeyDecoder (50ms ESC, 500ms seq, 2s paste, SGR mouse, replies)
    caps.rs               # Kitty graphics, CSI 16t, OSC 10/11, DA1 probe + 120ms late-reply settle
    diacritics.rs         # 297-entry Kitty row/col combining diacritic table
    child.rs              # foreground process-group runner with /dev/tty re-open for `e` and `!`
  viewer/
    mod.rs
    state.rs              # ViewerState, Mode enum, relayout, open/update, hunks vs flash_hunks
    keys.rs               # [keys] remap application and flat per-mode key dispatch
    mouse.rs              # press/drag/release, 50ms edge auto-scroll, double/triple-click, wheel
    paint.rs              # visible slice + explorer pane stitch + status bar composition
    modals.rs             # help (`?`), outline (`o`), finder (`p`/`l`), command output (`!`) boxes
  nav/
    mod.rs
    anchor.rs             # exactLines, anchorAt, proportional block-offset topFor restore
    changes.rs            # changeMarks (▎/▔/▁), changeStatus wording fitter, { / } stepping
    clipboard.rs          # OSC 52 encoder + pbcopy / wl-copy / xclip spawner
    command.rs            # non-interactive `sh` runner ($f env, kill on Esc, cwd capture for cd)
    complete.rs           # `!` Tab completion ($PATH programs & folder/file names)
    diff.rs               # interned, prefix/suffix-trimmed, 4M-step budgeted Myers O(ND) diff
    editor.rs             # $VISUAL/$EDITOR parser and +LINE / --wait --goto / FILE:LINE builder
    links.rs              # visible link hints, canonical URL/mailto sanitiser, realpath allowlist, open -u
    numbers.rs            # 1-999 match-prefix placement (never covering match cells) & digit state
    outline.rs            # heading list, GitHub anchor slugs, [ / ] navigation
    removed.rs            # `d` mode red `-` HEAD line splicer (`with_removed`) & `e` line map
    row.rs                # single-row overlay pipeline (matches, selection, labels, hints, clip, marks)
    search.rs             # case-folding cell-accurate line substring matcher
    select.rs             # document-coordinate selection, frame-free & `↳`-rejoined text extraction
    shell.rs              # interactive $SHELL hand-off rules
    state.rs              # 500-entry LRU `$XDG_STATE_HOME/scribe/positions.json`
  explorer/
    mod.rs
    tree.rs               # lazy FileTree, single-child compaction, showOnly filter
    pane.rs               # Explorer cursor/scroll, middle-ellipsis fitName, `d` File Diff banner/arrows
    load.rs               # 2 MB / binary NUL / non-regular notice loader & size formatter
    files.rs              # safe `git` runner, git ls-files + check-ignore, BFS non-git walk (50k cap)
    status.rs             # `git status --porcelain -z` classifier & `git cat-file blob HEAD:<path>`
    grep.rs               # `git grep --untracked -z --count -I -F -i` runner & NUL count parser
    finder.rs             # NFC-normalised incremental file (`o`/`p`) & folder (`l`) filter state
    icons.rs              # Nerd Font glyph + 16-colour lookup by filename/extension
    meta.rs               # `lstat`/`readlink` + uid/gid lookup + 6-month `ls -la` strip formatter (`m`)
  diagram/
    mod.rs
    detect.rs             # mermaid header classifier
    c4.rs                 # C4Context/Container/Component/Dynamic/Deployment -> flowchart translator
    fallback.rs           # deterministic text listings (state, flowchart, sequence, C4)
    render.rs             # mmdr -> viewBox aspect fit & <image> strip -> resvg 2x HiDPI PNG
    worker.rs             # `--internal-diagram-worker` stdio loop & parent supervisor/20s killer
    cache.rs              # versioned SHA-256 disk LRU (256 entries / 200 MB, atomic write, PNG check)
    kitty.rs              # chunked base64 `a=T,U=1` / `a=d` APCs & U+10EEEE placeholder rows
    service.rs            # render queue, 3-timeout circuit breaker, active-layout image lifecycle
tests/
  fixtures/               # promoted from ts/test/fixtures (CommonMark, GFM, markdown & code samples)
  tui_smoke.py            # promoted from ts/test/tui-smoke.py (driven via SCRIBE_BIN)
  ...                     # domain integration, snapshot, invariant, security, and perf suites
```

| `ts/src` Domain | Rust Module |
|---|---|
| [cli.ts](ts/src/cli.ts), [args.ts](ts/src/args.ts), [config.ts](ts/src/config.ts), [health.ts](ts/src/health.ts) | `src/main.rs`, `src/app.rs`, `src/cli/{args,config,health}.rs` |
| [atomic.ts](ts/src/atomic.ts), [readfile.ts](ts/src/readfile.ts), [watch.ts](ts/src/watch.ts) | `src/io/{atomic,readfile,watch}.rs` |
| [document.ts](ts/src/document.ts), [highlight.ts](ts/src/highlight.ts) | `src/document.rs`, `src/highlight.rs` |
| [style/*](ts/src/style/text.ts), [layout/*](ts/src/layout/index.ts) | `src/style/{text,cells,theme}.rs`, `src/layout/{mod,inline,wrap,table,code}.rs` |
| [term/*](ts/src/term/screen.ts), [viewer.ts](ts/src/viewer.ts) | `src/term/{screen,input,caps,diacritics,child}.rs`, `src/viewer/{state,keys,mouse,paint,modals}.rs` |
| [nav/*](ts/src/nav/anchor.ts) (16 files) | `src/nav/*` (1:1 pure modules) |
| [explorer/*](ts/src/explorer/pane.ts) (9 files) | `src/explorer/*` (1:1 modules) |
| [diagram/*](ts/src/diagram/service.ts) (10 files) | `src/diagram/*` (`svg.ts` + `raster.ts` + `render.ts` folded into `render.rs`) |

---

## 5. Milestones (Thinnest End-to-End Slice First)

### M0 — Toolchain & Piped Markdown/Code Slice (`scribe FILE.md | cat`, `stdin`, `--width`, `--color`)
- Install stable Rust via `rustup`; create root `Cargo.toml`.
- Build `cli::args`, `style::{text, theme}`, `document` (sanitiser, YAML/TOML front matter, `comrak` → owned `Doc` with depth-100 cap, file-kind/shebang rules), and `layout` (headings, paragraphs, lists/tasks, quotes/GFM alerts, tables, plain framed/bare code, footnotes), plus piped `stdout` (`EPIPE`-quiet), `stdin` (`-` and FIFO/file fd 0 check), and `--timing`.
- **Done means:** `scribe FILE.md | cat` and `cat FILE.md | scribe | cat` match every uncoloured snapshot in [snapshots.test.ts.snap](ts/test/__snapshots__/snapshots.test.ts.snap) at widths 40/80/120 byte-for-byte, pass all CommonMark + GFM invariants, and start + render [architecture.md](ts/test/fixtures/architecture.md) in < 15 ms cold.
- **Verification:** `cargo test --test args --test invariants --test snapshots` + cold-start CLI timing check + `diff -u` against `node ts/bin/scribe.js`.

### M1 — Interactive Pager Core (`scribe FILE.md` in TTY, scroll, resize, `/dev/tty`, `?`, `positions.json`)
- Build `term::{screen, input, caps, diacritics}`, `io::atomic`, `nav::{anchor, state}`, and `viewer::{state, keys, paint, modals}` + `app` `poll` loop (`SIGWINCH`, `SIGINT`, `SIGTERM`, `SIGHUP`).
- Support `j`/`k`/arrows, `J`/`K`, `space`/`b`/`PgDn`/`PgUp`, `g`/`G`/`Home`/`End`, mouse wheel, `?` help box, `Esc` (`press q to quit`), `q`/`Ctrl-C`, `/dev/tty` key reading when `stdin` is piped/redirected, and atomic position save/restore.
- **Done means:** Interactive scrolling redraws in < 1 ms, reading position survives resize and reopen, terminal state always restores on panic/signals, and split/late probe replies never leak as typed keys.
- **Verification:** Unit tests ported from [input.test.ts](ts/test/input.test.ts) and [anchor.test.ts](ts/test/anchor.test.ts); [tui-smoke.py](ts/test/tui-smoke.py) scroll, help, position-restore, early-quit signal matrix, probe split-reply, and `stdin` exit sections.

### M2 — Syntax Highlighting (200+ Languages, Off-Thread Viewport-First)
- Build `highlight.rs` (`syntect` + `two-face`, 20 TextMate scope → 16-colour `Style` rules, extension/filename/shebang resolver, 1,024-block LRU cache, 2,000-char per-line cap, background worker with 256-line `ParseState` checkpoints for large whole-file code views).
- **Done means:** Markdown fences and whole-file code views highlight across `two-face`'s 200+ languages (including >128 KB files) with 0 ms key blocking on the UI thread.
- **Verification:** Extension/alias unit tests, coloured `architecture.md @80` snapshot review, SGR-closed invariant with `color = true`, and 20 MB code/log scroll latency test (< 3 ms/key, < 150 MB RSS).

### M3 — Live Reload, Myers Diff, Change Markers & Modes (`F`, `z`, `{`, `}`, `r`)
- Build `io::{readfile, watch}` (`notify` parent-dir watcher, 50 ms debounce, `prime()`, 150 ms empty-file retry, FIFO-safe `read_regular`) and `nav::{diff, changes}` (budgeted Myers diff, `map_old_line` anchor shift, `▎`/`▔`/`▁` margin glyphs, 1.5 s green flash, background-tinted current change, `F` follow, `z` jump, `{`/`}` wrap-around stepping, width-fitted `updated HH:MM:SS` status).
- **Done means:** Concurrent edits (atomic rename and truncate-write) reload under 65 ms without blanking or losing reading anchor, with margin markers surviving resize and `Esc` clearing them in priority order.
- **Verification:** Ported [changes.test.ts](ts/test/changes.test.ts) and [watch.test.ts](ts/test/watch.test.ts) + [tui-smoke.py](ts/test/tui-smoke.py) live-reload, follow, empty-rewrite, jump-mode, and `{`/`}` sections.

### M4 — Single-File Navigation, Mouse/Clipboard, Editor & `!` Shell (`/`, `1-999`, `o`, `f`, `w`, `c`, `e`, `!`)
- Build `style::cells`, `viewer::mouse`, `term::child`, and `nav::{row, search, numbers, outline, links, select, clipboard, editor, shell, command, complete}`.
- Wire `/` search + `1`-`999` match numbers, `o` outline + `[`/`]`, `f` link hints (with symlink `realpath` check + `open -u` from `/` + `mailto:` filter), `w` per-block no-wrap + `h`/`l`/horizontal-wheel scroll, mouse drag/double/triple-click selection (frame-free & `↳`-rejoined) + `c` whole-file copy (OSC 52 + `pbcopy`/`wl-copy`/`xclip`), `e` editor hand-off, and `!` shell prompt (`$f`, `Tab` completion, output panel, `Esc` stop, empty-prompt `$SHELL`).
- **Done means:** Every single-file feature and security check in [ts/README.md](ts/README.md) works identically to TS.
- **Verification:** Ported [nav.test.ts](ts/test/nav.test.ts), [wrap.test.ts](ts/test/wrap.test.ts), [editor.test.ts](ts/test/editor.test.ts), [shell.test.ts](ts/test/shell.test.ts), [command.test.ts](ts/test/command.test.ts), [complete.test.ts](ts/test/complete.test.ts), [security.test.ts](ts/test/security.test.ts) + [tui-smoke.py](ts/test/tui-smoke.py) nav, selection, editor, stdin-shell, and `!` sections.

### M5 — Folder Explorer, File/Folder Finders, Icons & Metadata Strip (`scribe [DIR]`, `Tab`, `t`, `<`/`>`, `o`/`p`, `l`/`h`, `m`)
- Build `explorer::{tree, pane, load, files, finder, icons, meta}`: single-child path compaction, middle-ellipsis truncation, Nerd Font icons, darkened `0.8×` sidebar background, `<`/`>` width & `<50`-col auto-hide, tagged preview loader (250 ms settled watcher, 2 MB/binary/FIFO notices), safe `git ls-files`/`check-ignore` + BFS fallback (50k cap) + NFC `o`/`p` finder, `l`/`h` + `!` `cd`/`cd -` re-rooting, and `m` 5-row strip / 1-line `ls -la`.
- **Done means:** `scribe` (in TTY) and `scribe DIR` browse trees cleanly with instant preview, `.gitignore` greying, file/folder finders, and `m` metadata.
- **Verification:** Ported [explorer.test.ts](ts/test/explorer.test.ts), [files.test.ts](ts/test/files.test.ts) (including `.snap`), [meta.test.ts](ts/test/meta.test.ts) + [tui-smoke.py](ts/test/tui-smoke.py) browse, `l`/`h`, `cd`/`cd -`, and `m` checks.

### M6 — Git Diff Modes (`D`, `d`, `--diff`) & Content Search (`s`, explorer `/`)
- Build `explorer::{status, grep}`, `nav::removed`, and recursive git-status watcher (worktree + `.git/index` + `.git/HEAD`, 150 ms debounce, background cursor preservation):
  - `D`: changed/untracked/deleted filter (`M`/`A`/`D`/`R` badges, `HEAD` blob view for deleted files).
  - `d` / `--diff`: markdown shown as highlighted source, `with_removed` inline red `-` lines + green `+` lines, `File Diff (k/N)` banner with clickable `↑ prev`/`↓ next` arrows, persistent `HEAD` hunks separated from per-save flash/jump hunks.
  - `s` / explorer `/`: debounced `git grep --untracked -z --count -I -F -i` (intersected with changed files in `d`/`D`), syncing document search.
- **Done means:** `scribe --diff .`, `d`, `D`, and `s` match [ts/README.md](ts/README.md#L70-L72) and update live as an agent edits or commits.
- **Verification:** Ported [status.test.ts](ts/test/status.test.ts), [removed.test.ts](ts/test/removed.test.ts), and explorer diff/grep tests + PTY smoke tests in a temporary git worktree.

### M7 — Mermaid Diagrams (`mmdr` + `resvg` Worker, C4, Text Listings, Cache, Kitty Placeholders)
- **Gate spike (first half-day of M7):** Render all three diagrams in [architecture.md](ts/test/fixtures/architecture.md) and [visual-check.md](ts/spikes/visual-check.md) with `mermaid-rs-renderer` (`mmdr`), testing native `stateDiagram-v2` and flat state-to-flowchart translation; switch worker SVG step to embedded `rquickjs` + `beautiful-mermaid` only if edges garble or drop.
- Build `diagram::{detect, c4, fallback, render, worker, cache, kitty, service}`: C4 translator, deterministic text listings, `--internal-diagram-worker` child supervisor (50 KB fence cap, 20 s kill deadline, 3-timeout circuit breaker, `<image>` strip, `viewBox` aspect pad, 2× HiDPI raster within 16M px / 8 MB PNG), atomic disk LRU cache (`~/.cache/scribe/`, 256 files / 200 MB), and Kitty APC + `U+10EEEE` cells (deleted before `e` and on quit).
- **Done means:** Kitty-capable terminals (Ghostty, herdr with `kitty_graphics = true`) display theme-coloured diagram images; other terminals and `--no-images` show exact structured text listings.
- **Verification:** Ported [diagram.test.ts](ts/test/diagram.test.ts) (including [diagram.test.ts.snap](ts/test/__snapshots__/diagram.test.ts.snap)) and diagram worker/cache security tests + [tui-smoke.py](ts/test/tui-smoke.py) diagram/probe/editor-retransmit checks + manual Ghostty & herdr check on `visual-check.md`.

### M8 — Config (`config.toml`, `--config`), `--health`, Benchmarks, Packaging & `ts/` Deletion
- Build `cli::{config, health}`: strict `config.toml` validator (exact error strings, exit `2`), `--config` template creator + editor opener, and `--health` report.
- Add automated perf/memory benchmark suite (`tests/perf.rs` + cold-start shell harness); configure GitHub Actions CI + release matrix (`aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl`) + Cargo/Homebrew/npm wrapper packaging.
- Promote fixtures, `tui_smoke.py`, `README.md`, `CHANGELOG.md`, `BACKLOG.md`, and `MANUAL.md` to root; delete `ts/`.
- **Done means:** Full `tui_smoke.py` + cargo test suite + perf budgets pass on macOS and Linux with `ts/` removed, and `v0.1.0` release artifacts build cleanly.
- **Verification:** `cargo test`, `cargo clippy -- -D warnings`, `python3 tests/tui_smoke.py`, perf budget script, and clean install smoke test from local binary tarball & npm wrapper package.

---

## 6. Test & Benchmark Strategy

1. **Direct Vitest `.snap` parity loader:** A ~40-line parser in `tests/snapshots.rs` reads [snapshots.test.ts.snap](ts/test/__snapshots__/snapshots.test.ts.snap), [diagram.test.ts.snap](ts/test/__snapshots__/diagram.test.ts.snap), and [files.test.ts.snap](ts/test/__snapshots__/files.test.ts.snap) directly during M0–M7, asserting byte-for-byte parity on all uncoloured layouts (widths 40, 80, 120), C4 translations, and fallback listings. Once verified and before `ts/` is deleted in M8, freeze them as plain fixture `.snap` files under `tests/snapshots/`. Only the single coloured snapshot (`architecture.md @80 with colour`) is re-blessed after inspecting `shiki` vs `syntect` token-boundary diffs inside code fences.
2. **Corpus invariants (`tests/invariants.rs`):** Run all 652 [commonmark-spec.json](ts/test/fixtures/commonmark-spec.json) examples, all [gfm-spec.json](ts/test/fixtures/gfm-spec.json) examples, and all project markdown fixtures at widths 40/80/120 asserting: (a) no dropped words from AST text/code/html/frontmatter nodes, (b) `visible_width(line.text) <= width` and `== line.width`, (c) every styled line ends with `\x1b[0m`.
3. **PTY end-to-end suite (`tests/tui_smoke.py`):** Carry [ts/test/tui-smoke.py](ts/test/tui-smoke.py) over unchanged except replacing `['node', 'bin/scribe.js']` with `[os.environ.get('SCRIBE_BIN', './target/release/scribe')]`, plus adding PTY coverage for `d`, `D`, `--diff`, `s`, `p`, `--config`, and `--health` (which landed after `tui-smoke.py`'s initial sections).
4. **Security & pathological-input suite (`tests/security.rs`):** Port all regressions from [ts/test/security.test.ts](ts/test/security.test.ts) (C0/C1/bidi/`U+10EEEE` stripping pre- and post-entity-decode, 20,000 nested `>`, linear-time 200k-space soft breaks & sequence/C4 parsers, canonical `open -u` URLs & `mailto:` param allowlist, `0600` atomic writes, 64 KB paste cap + discard recovery, 50 KB diagram cap & 3-timeout circuit breaker).
5. **Performance & memory benchmarks (`tests/perf.rs` + `scripts/bench.sh`):**
   - `hyperfine` cold piped render of `architecture.md` (< 25 ms total; process startup < 10 ms).
   - In-process criterion/wall-clock assertions (honouring `$PERF_SLACK` in CI): `architecture.md` parse+layout < 15 ms, 10,000-line markdown re-layout < 40 ms, 6,000-line non-ASCII code layout < 25 ms, 10,000-line scattered Myers diff < 5 ms.
   - Synthetic 20 MB markdown & code fixture: assert peak RSS < 150 MB (`/usr/bin/time -l` on macOS, `/proc/self/status` on Linux) and viewport scroll frame render < 3 ms.

---

## 7. Fate of `ts/` & Distribution

- **During M0–M7:** `ts/` stays read-only in the repo as the reference oracle for `diff` checks, `.snap` files, and running `SCRIBE_BIN` comparisons in `tui-smoke.py`.
- **When `ts/` is deleted:** In M8, once all Rust tests, `tui_smoke.py`, perf benchmarks, and manual Ghostty/herdr visual checks pass on macOS and Linux. Tag the pre-deletion commit (`archive/ts-reference`) and delete `ts/` in one commit before tagging `v0.1.0`.
- **Relationship to `scribe-md` `0.1.0` & distribution:** Because `scribe-md` `0.1.0` in [ts/package.json](ts/package.json) is **unreleased**, `0.1.0` ships directly as the Rust binary with zero migration debt across three channels from one GitHub Release matrix (`cargo-dist` or a 60-line release workflow):
  1. **Cargo:** `cargo install --locked scribe-md` (installs the `scribe` binary).
  2. **Homebrew:** `brew install mszkarlat/tap/scribe` (prebuilt macOS/Linux bottle tarball + SHA256, no Rust toolchain needed).
  3. **npm binary wrapper (`scribe-md@0.1.0`):** Preserves `npm install -g scribe-md` and `npx scribe-md FILE.md` without Node postinstall download scripts by publishing platform packages (`@scribe-md/darwin-arm64`, `@scribe-md/darwin-x64`, `@scribe-md/linux-x64-musl`, `@scribe-md/linux-arm64-musl`) listed in `scribe-md`'s `optionalDependencies`, with a 15-line `bin/scribe` shim that `execFileSync`s the resolved native binary.

---

## 8. Risks & Footguns

| Risk / Footgun | Impact | Mitigation |
|---|---|---|
| `mmdr` cyclic `stateDiagram-v2` routing still tangles or drops edges on [architecture.md](ts/test/fixtures/architecture.md#L190-L210) | Regression vs `beautiful-mermaid` on the primary architecture fixture | Run M7's half-day gate spike first (testing native `mmdr` and flat `stateDiagram-v2 → flowchart TD` translation). If still below bar, run `beautiful-mermaid`'s pure-JS bundle inside `rquickjs` in the worker and rasterise with native `resvg`—still one binary, no external Node. |
| Rust `std::thread` cannot be killed when a pathological Mermaid layout hangs | Violates the 20 s per-diagram deadline and pegs a core forever | Run `mmdr` + `resvg` inside a persistent self-spawned `scribe --internal-diagram-worker` child process over stdin/stdout pipes and `Child::kill()` on deadline expiry. |
| `unicode-width` disagrees with JS `string-width` on ZWJ/VS16 emoji or `U+10EEEE` + diacritics | Misaligned table/code borders, broken cell slicing, failing M0 snapshots | Measure display width per extended grapheme cluster (`unicode-segmentation`), handle VS16/ZWJ emoji clusters explicitly, and unit-test against `edge-cases.md` + `U+10EEEE` placeholder cells (width `1`) in M0. |
| 20,000 nested blockquotes/lists overflow the stack in `comrak` or recursive `Drop` | Process crash (`SIGBUS`/`SIGSEGV`) on untrusted markdown | Guard `comrak` parse depth (or `stacker::maybe_grow`) and convert iteratively into `Doc` flattened at `MAX_DEPTH = 100` so `Doc` is never deeper than 100 levels. |
| Linux `notify` loses single-file watch when editors save via temp-file + `rename()` | Live reload silently stops after first save in `vim`/`nvim`/agents | Watch the file's parent directory (non-recursive, filtered by target file name) rather than the file inode directly. |
| Opening a FIFO or device node in browse mode or `e` blocks forever / resets hardware | Unkillable UI hang (only `SIGKILL`, leaving terminal in raw mode) | Port `read_regular` faithfully: `stat` regular-file check before open, `open` with `O_RDONLY \| O_NONBLOCK \| O_NOFOLLOW`, then `fstat` on the open fd. |
| Terminal fd contention during `$EDITOR` / `$SHELL` when `stdin` was a pipe | Child exits immediately on EOF or scribe steals keystrokes meant for editor | Close scribe's `/dev/tty` key-reader fd before spawning, open a fresh `/dev/tty` fd as child `stdin` in scribe's foreground process group, ignore `SIGINT` while suspended, and re-open `/dev/tty` in a `Drop`-guarded `finally` path. |
| Minimal Linux hosts lack system fonts for `resvg` text labels in Mermaid SVGs | Diagram boxes render with invisible text | Load `fontdb::Database::load_system_fonts()` in the worker and bundle one ~150 KB permissive sans-serif fallback font (`DejaVuSans` subset) when `fontdb` finds zero sans-serif faces. |
| `syntect` TextMate regex backtracking on minified 100 KB single-line files | Multi-second worker stall | Enforce [highlight.ts](ts/src/highlight.ts#L95)'s 2,000-char per-line cap (lines > 2,000 chars render plain) and highlight viewport chunks first on a worker thread. |

---

## 9. Rough Size Estimate per Milestone

| Milestone | Scope Summary | Est. Rust `src/` LoC | Est. Rust Test LoC |
|---|---|---:|---:|
| **M0** | Toolchain, `args`, `style/{text,theme}`, `document` (`comrak` → `Doc`), `layout/*`, piped CLI & `stdin` | ~1,450 | ~500 |
| **M1** | `term/{screen,input,caps}`, `viewer` core pager, `nav/{anchor,state}`, `io/atomic`, signals | ~1,500 | ~650 |
| **M2** | `highlight` (`syntect` + `two-face`, 16-colour scopes, LRU + chunked worker) | ~450 | ~250 |
| **M3** | `io/{readfile,watch}`, `nav/{diff,changes}`, flash, `F` / `z` / `{` / `}` / `r` | ~850 | ~500 |
| **M4** | `style/cells`, `viewer/mouse`, `term/child`, search, `1-999`, outline, hints, no-wrap, copy, `e`, `!` | ~2,100 | ~1,200 |
| **M5** | `explorer/{tree,pane,load,files,finder,icons,meta}`, `Tab`/`t`/`<`/`>`/`o`/`p`/`l`/`h`/`m` | ~1,650 | ~950 |
| **M6** | `explorer/{status,grep}`, `nav/removed`, `d` / `D` / `--diff` + git-status watcher + `s` grep | ~750 | ~550 |
| **M7** | `diagram/{detect,c4,fallback,render,worker,cache,kitty,service}` (`mmdr` + `resvg` + Kitty) | ~1,100 | ~550 |
| **M8** | `cli/{config,health}`, perf/RSS benchmark suite, CI + Cargo/Brew/npm packaging, `ts/` removal | ~600 | ~400 |
| **Total** | **Full feature & test parity with `ts/` (~9,930 src LoC + ~4,580 TS test LoC + 989-line `tui_smoke.py`)** | **~10,450** | **~5,550** *(+ 989 py)* |
