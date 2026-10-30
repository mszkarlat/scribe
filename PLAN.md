# scribe: decisions

This file records the performance targets, the choices made and what would change them, and the security checklist. How the code fits together is in `ARCHITECTURE.md`; open work is in `BACKLOG.md`.

## Targets (S1–S9)

Measured with `bench/bench.py` on an idle M-series laptop (`bench/results/2026-10-30.json`). Code and tests refer to these numbers.

| # | Measure (fixture) | Target | Measured |
|---|---|---|---|
| S1 | Launch to first paint, `architecture.md` | < 30 ms | 6.3 ms |
| S2 | Piped render, `architecture.md`, whole process | < 25 ms | 3.9 ms |
| S3 | First view of a 48 KB TypeScript file | < 60 ms, keys never wait for colour | 5.5 ms first frame, fully coloured at 134 ms |
| S4 | Full re-layout, 10,000 lines | < 50 ms | not in the bench |
| S5 | A 64 MB code file | opens < 1.5 s, scroll < 5 ms, RSS < 4× file | **missed**: opens in 1.3 s, but `j` p95 is 1 s while it colours and RSS is 2.3 GB (36×) |
| S6 | Scroll redraw (`j`, 4 MB markdown) | < 2 ms | median 0.4 ms; **p95 58 ms** while code blocks colour in |
| S7 | Uncached diagram, probe answer to first image | < 300 ms, in a child process | 59 ms |
| S8 | Live reload, append to frame | < 30 ms | **32 ms** (3.2 ms on 2026-10-29; see `BACKLOG.md`) |
| S9 | Release binary size (macOS arm64) | < 15 MB | 9.6 MB |

The size sweep's largest file whose first frame is under 200 ms and whose `j` p95 is under 16 ms: 1 MB of markdown, 8 MB of code.

## Decisions

| Area | Decision | Why | What would change it |
|---|---|---|---|
| Runtime | Rust stable, edition 2024, one binary, no async runtime: threads and one `mpsc` channel of events into the main loop | Every module stays synchronous and testable; one owner for all state | — |
| Name | crate and binary `scribe` | One name for the archives, installer, formula and `cargo install`. `scribe` on crates.io is another project, so the crate is not published there | Publishing to crates.io (needs another name) |
| Markdown | `comrak` with `sourcepos` on every node | The line model (anchor, change markers, `e`, `{` `}`) keys on per-node source lines; `pulldown-cmark` has no tree, front matter or alerts | A `sourcepos` defect, or comrak slow on pathological input |
| Highlighting | `syntect` + `two-face` on Oniguruma, on its own thread, whole file, 2,000-character line cap | Oniguruma 124 ms vs `fancy-regex` 641 ms on 48 KB TypeScript, and hung on none of the pathological lines; 213 syntaxes (none for mermaid, `jsonc`, `json5`, `sed`) | The Oniguruma C build blocking cross-compilation: `fancy-regex` |
| Terminal | `ratatui` + `crossterm` for raw mode, size and drawing only; keys from scribe's own decoder over raw `/dev/tty` bytes | crossterm's parser cannot keep terminal replies from being read as keys | A frame costing > 5 ms, or ratatui mangling Kitty placeholder cells: direct writes inside `src/ui/` |
| Images | Own Kitty encoding (PNG, `a=T,U=1` placeholders, `a=d,d=A` on quit) | Small, exact, byte-tested by the smoke test; `ratatui-image` assumes a widget owns an area | Wanting Sixel / iTerm2 / tmux passthrough: adopt `ratatui-image`'s protocol modules |
| Mermaid | `mermaid-rs-renderer` → `resvg` → PNG, in one long-lived worker process (`scribe --render-diagram`), killed and restarted past 20 s; a DejaVu Sans subset bundled for hosts with no sans-serif font | No runtime to install; only a process can be killed on a deadline, and it isolates panics. The layout is tuned so state diagram labels stay apart (`src/diagram/render.rs`) | A real document's diagram reading badly: render through `beautiful-mermaid` in an embedded `rquickjs` engine inside the worker |
| Watching | `notify` on kqueue / inotify, the file and its folder, own debounce (50 ms, identical write ignored, empty read retried once after 150 ms) | FSEvents took 60–70 ms to report a write, kqueue 0.1 ms | — |
| Git | Shell out to `git` with the safe-git rules (`ARCHITECTURE.md`) | `git grep`, `status --porcelain`, `ls-files`, `cat-file` have no exact `gix` equivalents; no libgit2 build | `git status` > 50 ms per refresh: `gix` for status only |
| Config | `toml` + `serde`, `deny_unknown_fields`, errors exit 2 | The strict "unknown setting stops scribe" rule falls out of serde | — |
| Arguments | Hand-written parser | Keeps the usage text, exit codes and `--` / `-` rules exact | — |
| Clipboard, links, editor, shell | `std::process::Command`, no shell interpolation; OSC 52 plus `pbcopy` / `wl-copy` / `xclip` | No `arboard` (links X11 / objc) | — |
| Errors | Typed enums where a caller branches; `anyhow` only in `main`; no `unwrap` outside tests | No swallowed errors | — |
| Release | `cargo-dist`: GitHub release archives (macOS, Linux; arm64, x86_64), shell installer, Homebrew tap. No npm package | One config for every channel; steps in `TODO.md` | cargo-dist unmaintained: a hand-written workflow |

## §7 Security checklist

Checked by `tests/security.rs`. From the security reviews of 2026-10-16 and 2026-10-30; lower findings are in `BACKLOG.md`.

- Controls, C1, bidi overrides and U+10EEEE stripped from the document, file names, git and command output, and the status bar.
- Links: web and mail rebuilt from parsed parts; local files resolved through symlinks, limited to documents and images; the opener run from `/` with `open -u`.
- Files written: 0600 / 0700, atomic, exclusive temp and rename; the diagram cache used only when its folder is this user's alone, read without following symlinks.
- Files read: stat, then a non-blocking open and fstat, so a FIFO or device is never read blindly (except the file named on the command line, so `scribe <(cmd)` works).
- Git: no optional locks, no fsmonitor, no lazy fetch, filter drivers blanked, repo-redirecting variables removed, output capped, killed on cancel; paths git prints used only when inside the browsed folder.
- Bounds: diagram input (50 KB) and pixels, 4 KB held sequences, 64 KB pastes, `--width` at most 10,000, the highlighter's 2,000-character line cap.
- Terminal replies are never keys, whole or split (except a reply split by more than 50 ms: `BACKLOG.md`).
