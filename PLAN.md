# scribe: decisions and the Rust port

scribe was ported from TypeScript to Rust on 2026-10-29 (`ftr/rust-rewrite`, milestones M0–M10). The TypeScript implementation is kept at the `archive/ts-reference` tag. This file records the targets the port was measured against, the choices made and what would change them, and the security checklist. How the code fits together is in `ARCHITECTURE.md`; open work is in `BACKLOG.md`.

## Targets (S1–S9)

Measured with `bench/bench.py` on an idle M-series laptop; full results in `bench/results/`.

| # | Measure (fixture) | TS | Target | Rust (M9) |
|---|---|---|---|---|
| S1 | Launch to first paint, `architecture.md` | 85–140 ms + ~120 ms Node start | < 30 ms | 6 ms |
| S2 | Piped render, `architecture.md --width 100`, whole process | ~200 ms | < 25 ms | 4.3 ms |
| S3 | First highlighted view, 45 KB TypeScript file | 420 ms, on the UI thread | < 60 ms, keys never wait | 5.6 ms first frame, coloured right after |
| S4 | Full re-layout, 10,000 lines | < 500 ms | < 50 ms | met |
| S5 | A 50 MB code file | not opened | opens < 1.5 s, scroll < 5 ms, RSS < 4× file | **partly**: 64 MB opens in 1.3 s, but RSS is 37× (`BACKLOG.md`) |
| S6 | Scroll redraw | < 3 ms | < 2 ms | 0.4 ms |
| S7 | Uncached diagram render | 60–170 ms | < 300 ms, in a child process | 61 ms |
| S8 | Live reload to frame | < 100 ms | < 30 ms | 3.2 ms |
| S9 | Release binary size (macOS arm64) | Node + 40 MB `node_modules` | < 15 MB | 9.7 MB |

Still slower than TS, both well within S6: `j` median 0.3 ms vs 0.1 ms (ratatui diffs whole frames); 64 / 128 KB code files fully coloured in 227 / 328 ms vs 199 / 204 ms (Rust colours the whole file, redrawing at most every 100 ms).

## Decisions

| Area | Decision | Why | What would change it |
|---|---|---|---|
| Runtime | Rust stable, edition 2024, one binary, no async runtime: threads and one `mpsc` channel of events into the main loop | A direct equivalent of the TS event loop; every module stays synchronous and testable | — |
| Name | crate and binary `scribe` | One name for the archives, installer, formula and `cargo install`. `scribe` on crates.io is another project, so the crate is not published there | Publishing to crates.io (needs another name) |
| Markdown | `comrak` with `sourcepos` on every node | The line model (anchor, change markers, `e`, `{` `}`) keys on per-node source lines; `pulldown-cmark` has no tree, front matter or alerts | A `sourcepos` defect, or comrak slow on pathological input |
| Highlighting | `syntect` + `two-face` on Oniguruma, on its own thread, whole file, 2,000-character line cap | Oniguruma 124 ms vs `fancy-regex` 641 ms on 48 KB TypeScript, and hung on none of the pathological lines; 213 syntaxes (shiki had ~240: no mermaid, `jsonc`, `json5`, `sed`) | The Oniguruma C build blocking cross-compilation: `fancy-regex` |
| Terminal | `ratatui` + `crossterm` for raw mode, size and drawing only; keys from scribe's own decoder over raw `/dev/tty` bytes | crossterm's parser cannot keep terminal replies from being read as keys | A frame costing > 5 ms, or ratatui mangling Kitty placeholder cells: direct writes inside `src/ui/` |
| Images | Own Kitty encoding (PNG, `a=T,U=1` placeholders, `a=d,d=A` on quit) | Small, exact, byte-tested by the smoke test; `ratatui-image` assumes a widget owns an area | Wanting Sixel / iTerm2 / tmux passthrough: adopt `ratatui-image`'s protocol modules |
| Mermaid | `mermaid-rs-renderer` → `resvg` → PNG, in one long-lived worker process (`scribe --render-diagram`), killed and restarted past 20 s; a DejaVu Sans subset bundled for hosts with no sans-serif font | No Node; only a process can be killed on a deadline, and it isolates panics. M7 visual gate passed with a tuned layout (`src/diagram/render.rs`), so plan B (`beautiful-mermaid` in `rquickjs`) and the C4 translator were not built | A real document's diagram reading badly: revisit plan B |
| Watching | `notify` on kqueue / inotify, the file and its folder, own debounce (50 ms, identical write ignored, empty read retried once after 150 ms) | FSEvents took 60–70 ms to report a write, kqueue 0.1 ms | — |
| Git | Shell out to `git` with the safe-git rules (`ARCHITECTURE.md`) | `git grep`, `status --porcelain`, `ls-files`, `cat-file` have no exact `gix` equivalents; no libgit2 build | `git status` > 50 ms per refresh: `gix` for status only |
| Config | `toml` + `serde`, `deny_unknown_fields`, errors exit 2 | The strict "unknown setting stops scribe" rule falls out of serde | — |
| Arguments | Hand-written parser | Keeps the usage text, exit codes and `--` / `-` rules exact | — |
| Clipboard, links, editor, shell | `std::process::Command`, no shell interpolation; OSC 52 plus `pbcopy` / `wl-copy` / `xclip` | No `arboard` (links X11 / objc) | — |
| Errors | Typed enums where a caller branches; `anyhow` only in `main`; no `unwrap` outside tests | No swallowed errors | — |
| Release | `cargo-dist`: GitHub release archives (macOS, Linux; arm64, x86_64), shell installer, Homebrew tap. No npm package | One config for every channel; steps in `TODO.md` | cargo-dist unmaintained: a hand-written workflow |

`benjajaja/mdfried` (GPL-3.0) showed the ratatui + crossterm + notify + mermaid-rs-renderer stack compiles together; no code was taken from it (scribe is MIT).

## Parity with TS

`tests/snapshots.rs` compares every plain render with the TS snapshots (`tests/snapshots/reference`); each accepted difference has its reason in `tests/snapshots/DIVERGENCES.md`. All 676 CommonMark and GFM examples pass the invariants (`tests/invariants.rs`). The colour render matches TS outside mermaid fences.

## §7 Security checklist

Ported from the TS review of 2026-10-16 as `tests/security.rs`, and extended by the review of 2026-10-30 (five Opus reviewers by area and an Argon security review; the lower findings are in `BACKLOG.md`):

- Controls, C1, bidi overrides and U+10EEEE stripped from the document, file names, git and command output, and the status bar.
- Links: web and mail rebuilt from parsed parts; local files resolved through symlinks, limited to documents and images; the opener run from `/` with `open -u`.
- Files written: 0600 / 0700, atomic, exclusive temp and rename; the diagram cache used only when its folder is this user's alone, read without following symlinks.
- Files read: stat, then a non-blocking open and fstat, so a FIFO or device is never read blindly (except the file named on the command line, so `scribe <(cmd)` works).
- Git: no optional locks, no fsmonitor, no lazy fetch, filter drivers blanked, repo-redirecting variables removed, output capped, killed on cancel; paths git prints used only when inside the browsed folder.
- Bounds: diagram input (50 KB) and pixels, 4 KB held sequences, 64 KB pastes, `--width` at most 10,000, the highlighter's 2,000-character line cap.
- Terminal replies are never keys, whole or split.
