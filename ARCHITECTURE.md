# Architecture

scribe is one Rust crate, `scribe`: a library (`src/lib.rs`) with the binary `scribe` (`src/main.rs`) on top. This file says how the parts fit, where the boundaries are, and the rules that hold across them. `HOW-IT-WORKS.md` walks through each process with diagrams. Why each choice was made is under [Choices](#choices).

## The pipeline

```
file / stdin ──► document ──► layout ──► Line[] ──► viewer ──► ui::paint ──► terminal
  (bytes)        (Doc tree)   (styled rows)          (state,      (ratatui frame,
                                                      keys)        one sync update)
```

1. **`document/`** parses the text into a `Doc`: markdown through comrak (with source line ranges on every block, which the whole line model keys on), or a file shown whole as code: one bare code block, one row per source line. Front matter is split off first. Every string that reaches a `Doc` is sanitised (`style::text::sanitise`: controls, C1, bidi overrides and the Kitty placeholder character removed).
2. **`layout/`** turns a `Doc` into `Vec<Line>` at a width: wrapped paragraphs, framed code blocks, tables, lists, footnotes at the end, mermaid fences as image rows or text listings. A `Line` is styled segments plus what navigation needs: its source lines, its block id, its kind, link ranges, the code's cell range, and where no-wrap scrolling starts. Layout is pure: highlighting and diagram status come in as lookups (`HighlightFn`, `DiagramFn`).
3. **`ui/viewer/`** holds the reader's state (the lines, the top row, the mode, the search, the selection, the change markers, the explorer) and turns each key into an `Outcome` for the run loop. It never does I/O that can block for long: work that can is queued (`Outcome`, `Job`) for the run loop.
4. **`ui/paint.rs`** draws a `Frame` (body rows and the status bar) through ratatui, as one synchronised update.

Piped output (`main.rs`, stdout not a terminal) stops after step 2 and prints the lines.

## Threads and processes

`ui/run.rs` owns the terminal and all state on the main thread. Everything else reports back as an `Event` on one channel:

| Where | What | Back as |
|---|---|---|
| input thread | reads raw bytes from its own non-blocking descriptor on the terminal's device (named by `ttyname` of stdin, stdout or stderr, never `/dev/tty`: macOS's poll reports that alias invalid at once, and polling it spun the thread); paused while a child (the editor, the shell) has the terminal | `Event::Input` (decoded on the main thread by `term::input::KeyDecoder`) |
| signal thread | SIGWINCH, SIGTERM, SIGHUP, SIGINT | `Event::Resize`, `Event::Terminate` |
| highlight thread (`highlight/worker.rs`) | colours the blocks the latest layout needs (a newer set replaces an older one), in chunks, the first one early | `Event::Highlight`; the viewer re-lays out at most every 100 ms (or twice a layout's cost), and not for chunks wholly off screen in a code file |
| watcher (`watch.rs`, `notify` on FSEvents / inotify) | the file shown; watched again after a save by rename, looked for every 500 ms while missing | `Event::Watch` with the new contents |
| tree watcher (`explorer/watch.rs`, browse mode, watching on) | one recursive event stream on the browsed folder and its repository's git folders (`Explorer::watch_version` changes when the root or the ignored paths do, and the run loop sends them again); each event classified by `classify` (pure): a name added, removed or renamed outside an ignored folder dates the tree; a file that is not ignored dates its own changes (a `status::Pathspec` of paths); git's index, `HEAD` or refs, a `.gitignore`, a rescan or more than 100 paths date every file's. Opens and reads never count. No work while nothing changes | `Event::Tree(Stale)` 200 ms after the first event of a burst: the run loop reads the folders again, and in `d` / `D` lists the changes of those paths again (`Viewer::changes_stale`), git limited to them and the result merged into the list shown. Paths that change while a listing runs are listed once it lands, never stopped; a list equal to the one shown (same files, counts and base commit) changes nothing. Reading the folders again never stops the finder's file listing or the ignored-paths lookup either: the file list goes stale and an open finder lists again once the running listing lands (the stale list shown meanwhile, its selection kept), and a lookup asked for while one runs runs once after it, so changes faster than a listing cannot starve it |
| diagram worker **process** (`scribe --render-diagram`, `diagram/worker.rs`) | renders one mermaid fence at a time to PNG (beautiful-mermaid in QuickJS for flowcharts and sequence diagrams, mermaid-rs-renderer for the rest; resvg) | `Event::Diagram`; killed and restarted when a render passes 20 s, so one bad fence fails alone |
| listing threads (one per job) | git and disk listings for browse mode: ignored paths, the file list, `git status` with each file's lines added and removed (`git diff --numstat`; new untracked files counted from disk), or against a commit picked with `B` `git diff --raw <commit>` and the untracked files (binary files hashed to drop the only-touched ones), `git grep`, a file as HEAD (or the picked commit) has it, the recent commits (`git log`) | `Event::Files`, `Ignored`, `Changes`, `Grep`, `Base`, `Commits` |
| command thread (`nav/command.rs`) | a `!` command in its own session, output captured | `Event::CommandDone` |
| clipboard thread | the platform tool (`pbcopy`, `wl-copy`, `xclip`) | `Event::CopyProblem` when it fails |

A listing carries a `Ticket` from the explorer pane (or, for the HEAD copy and the commit list, a generation number): a result whose ticket was superseded (a newer request, another folder browsed, another file shown) is dropped, so a slow answer never lands on the wrong view.

## Modules, by domain

| Module | Role |
|---|---|
| `args.rs`, `config.rs`, `health.rs`, `main.rs` | the command line, `config.toml` (strict: an unknown setting stops scribe), `--health`, and starting the right mode |
| `document/` | parsing, and reading a file that may not be a regular one (`read.rs`: stat, then a non-blocking open and fstat, so a FIFO or device is never read) |
| `layout/` | `Doc` → `Line[]`: inline phrasing, wrapping, framed code, tables |
| `style/` | segments and their ANSI rendering, display widths (graphemes, `unicode-width`), cell-accurate edits, and the theme from the terminal's 16 colours |
| `highlight/` | syntect with two-face's syntaxes (Oniguruma), scopes mapped onto the 16 colours, and the highlight thread |
| `nav/` | the reader's features as pure functions over lines: the reading anchor, search and numbered results, outline, link hints and link resolution, selection, line diff and change markers, removed lines for `d`, saved positions, the editor, shell and `!` command hand-offs |
| `explorer/` | browse mode's left pane: the tree (a folder read again each time it is opened), git and disk listings, `git status` / `git grep` / HEAD copies, the recent commits for `B` (`commits.rs`), the finder (files, folders, commits; a query narrows by name, or by the whole relative path when it holds a `/`), icons, the info strip, loading a picked file, the tree watcher |
| `diagram/` | mermaid: type detection, the render request and worker process, the beautiful-mermaid engine and its colours, the disk cache, Kitty transmission and placeholders, text listings (C4 parsed for them) |
| `term/` | raw mode and the alternate screen, the key decoder (terminal replies are never keys, whole or split), the capability probe, running a child on the terminal |
| `ui/` | the run loop, the viewer's state and keys (`viewer/mod.rs`; browse mode in `viewer/browse.rs`, `d` / `D` / `s` in `viewer/git.rs`, `!` in `viewer/command.rs`), the highlight cache, painting |
| `watch.rs`, `atomic.rs` | file watching; private files written atomically with mode 0600 |

## Contracts that cross modules

- **Source lines.** Every `Line` that shows document text carries the source lines it came from; code rows carry their exact line. The reading anchor (`nav/anchor.rs`), change markers, `e`, `{` / `}`, the remembered position and `d`'s removed rows all key on them, so the reader stays on the same content across reloads, resizes and re-layouts. Rows with no source line (removed lines in `d`, rules, blank lines) map to a neighbouring line where one is needed.
- **Nothing raw reaches the terminal.** Document text, file names, git output and command output are sanitised before they become segments; the status bar and notes go through the same path. Only scribe's own escape sequences (SGR, Kitty graphics, OSC 52, the probe) are written raw.
- **Keys and replies.** `term::input` separates terminal replies (APC, OSC, DCS, cursor and cell reports, DA1) from keys; the probe reads replies whenever they arrive. A paste is capped at 64 KB, its rest discarded up to its end marker (or a Ctrl-C, should none come); a held sequence is capped at 4 KB, and the rest of one dropped (too long, or its wait ran out) is skipped up to its terminator. Nothing held is expired while read input waits in the channel. None of it is ever typed.
- **Git is run the safe way** (`explorer/files.rs::run_git`, `explorer/status.rs::base_source`; `run_git_in_repo` once the folder is known to be in a work tree, so a later exit 128 is git's error, not "no repository"): `--no-optional-locks`, `core.fsmonitor=false`, `core.hooksPath=/dev/null` (no hook runs), `GIT_NO_LAZY_FETCH=1`, the repo-redirecting variables removed, stdin closed, output capped (entries, bytes, error text), killed as soon as its listing is cancelled, and always reaped. `git status` and `git diff` (`--numstat`, `--raw`) run with every filter driver the config names set to nothing (a driver whose name holds `=` cannot be set from `-c`: its repository's changes are not listed), and the diff with `--no-ext-diff --no-textconv` and `diff.autoRefreshIndex=false`, so listing never writes `.git/index`; a binary file listed against a picked commit is checked with `git hash-object --no-filters` against the blob `--raw` names; `git log` runs with `log.showSignature=false` and `--no-show-signature` (else it runs the repository's `gpg.program` on a signed commit), `--no-mailmap` (its file may be a FIFO), no notes or decorations; so a browsed repository cannot run a program through its own config. The only revisions handed to git are `HEAD` and full hashes `git log` printed (`commits::Commit`), never typed text. Paths git prints are used only when made of plain names (`files::is_inside`): a crafted index cannot reach outside the browsed folder.
- **Links** are canonicalised before the desktop gets them (`nav/links.rs`): web and mail links rebuilt from their parsed parts, local files resolved through symlinks and limited to documents and images, and the opener run from `/`.
- **Files scribe writes**: the remembered positions and the diagram cache are written atomically and private (0600); `--config` writes its template only where no file exists; the `!` command's folder report is created by scribe, exclusively and 0600, and read back without following a symlink. The diagram cache is used only when its folder is this user's alone, and read without following symlinks or blocking, capped; a damaged entry reads as a miss. A damaged positions file is reported and left alone.
- **Files scribe reads** while the viewer runs (opening, `r`, `e`, the watcher) go through `document::read::read_regular`: a FIFO or device is never opened, and reads stop at their limit. The file named on the command line is read as given (a pipe like `<(cmd)` is meant).
- **Panics**: the hook restores the terminal; a panic on a background thread then ends the process. The highlighter catches its own (`term::screen::catch_quietly`), failing only that block.

## Security checklist

Checked by `tests/security.rs`. From the security reviews of 2026-10-16 and 2026-10-30.

- Controls, C1, bidi overrides and U+10EEEE stripped from the document, file names, git and command output, and the status bar.
- Links: web and mail rebuilt from parsed parts; local files resolved through symlinks, limited to documents and images; the opener run from `/` with `open -u`.
- Files written: 0600 / 0700, atomic, exclusive temp and rename; the diagram cache used only when its folder is this user's alone, read without following symlinks, and keyed on the running binary's size and modification time, so a rebuild or upgrade never shows another build's images.
- Files read: stat, then a non-blocking open and fstat, so a FIFO or device is never read blindly (except the file named on the command line, so `scribe <(cmd)` works).
- Git: no optional locks, no fsmonitor, no hooks, no lazy fetch, the index never refreshed, filter drivers blanked (or nothing listed when one cannot be), no external diff or textconv, no signature checks in `git log`, only `HEAD` or a listed full hash as a revision, repo-redirecting variables removed, output capped, killed on cancel; paths git prints used only when inside the browsed folder.
- Bounds: diagram input (50 KB) and pixels, 4 KB held sequences, 64 KB pastes, `--width` at most 10,000, the highlighter's 2,000-character line cap.
- Terminal replies are never keys, whole or split (except a reply split by more than 50 ms).

## Choices

Each choice, why it was made, and what would change it.

| Area | Decision | Why | What would change it |
|---|---|---|---|
| Runtime | Rust stable, edition 2024, one binary, no async runtime: threads and one `mpsc` channel of events into the main loop | Every module stays synchronous and testable; one owner for all state | — |
| Name | crate and binary `scribe` | One name for the archives, installer, formula and `cargo install`. `scribe` on crates.io is another project, so the crate is not published there | Publishing to crates.io (needs another name) |
| Markdown | `comrak` with `sourcepos` on every node | The line model (anchor, change markers, `e`, `{` `}`) keys on per-node source lines; `pulldown-cmark` has no tree, front matter or alerts | A `sourcepos` defect, or comrak slow on pathological input |
| Highlighting | `syntect` + `two-face` on Oniguruma, on its own thread, whole file, 2,000-character line cap | Oniguruma 124 ms vs `fancy-regex` 641 ms on 48 KB TypeScript, and hung on none of the pathological lines; 213 syntaxes (none for mermaid, `jsonc`, `json5`, `sed`) | The Oniguruma C build blocking cross-compilation: `fancy-regex` |
| Terminal | `ratatui` + `crossterm` for raw mode, size and drawing only; keys from scribe's own decoder over raw bytes from the terminal's device | crossterm's parser cannot keep terminal replies from being read as keys | A frame costing > 5 ms, or ratatui mangling Kitty placeholder cells: direct writes inside `src/ui/` |
| Images | Own Kitty encoding (PNG, `a=T,U=1` placeholders; on quit and before a hand-off, each image this process sent is deleted by id, never `a=d,d=A`, which would take another scribe's too). The image id rides in the placeholder cells' 24-bit colour, never a palette index a multiplexer could theme; each process starts its ids at a point set by its pid, so two scribes sharing a terminal's images do not replace each other's; images go out before the frame's synchronised update, not inside it; and only images within a screen of the view are sent, deleted again past two screens, since terminals evict the oldest image past their memory limit | Small, exact, byte-tested by the smoke test; `ratatui-image` assumes a widget owns an area | Wanting Sixel / iTerm2 / tmux passthrough: adopt `ratatui-image`'s protocol modules |
| Mermaid | Flowcharts and sequence diagrams: `beautiful-mermaid` (ELK layout), bundled as `assets/js/beautiful-mermaid.js` (rebuilt by `assets/js/build.sh`, licences beside it; ELK is EPL-2.0) and run in an embedded `rquickjs` engine; every other kind: `mermaid-rs-renderer`. Both → `resvg` → PNG, in one long-lived worker process (`scribe --render-diagram`), killed and restarted past 20 s; a DejaVu Sans subset bundled for hosts with no sans-serif font | No runtime to install; only a process can be killed on a deadline, and it isolates panics. mermaid-rs-renderer sends edges that point back up round the outside of the whole chart and loops edges in small ones; ELK routes them between the nodes. Measured: the engine starts in ~170 ms once per worker, then 25–70 ms per flowchart, under 1 ms per sequence diagram. beautiful-mermaid colours with CSS variables, which resvg cannot read, so `src/diagram/beautiful.rs` replaces each with a blend of the terminal colours, in the stylesheet and `fill` / `stroke` / `style` values only, never in label text; an unknown one fails the diagram. It reads only a bare header and one statement per line, so the source is reduced to that first (front matter, `%%` comments and `;` handled). A diagram it would draw wrong without an error goes to mermaid-rs-renderer instead: a flowchart arrow written against a node name (`A-->B`, read as a node `A--`), invisible, circle, cross and long thick links, and a layout it gives no size (`NaN`, an unlabelled self-loop beside another part of the graph). Long left-to-right chains draw as one strip (no wrapping into rows). The state diagram layout is tuned so labels stay apart (`src/diagram/render.rs`) | A beautiful-mermaid upgrade adding a colour variable (the diagram fails, naming it); renders passing the deadline on real documents; mermaid-rs-renderer routing as directly: one renderer again |
| Watching | `notify` on FSEvents (macOS) / inotify (Linux), the file only, own debounce (50 ms, identical write ignored, empty read retried once after 150 ms); a file renamed away is watched again before it is read, and looked for every 500 ms while missing | One backend per OS for the file and the folder: notify cannot build kqueue and FSEvents together. FSEvents reports a write in ~10 ms (kqueue 0.1 ms) and starting a watch on another file takes ~0.4 ms (measured, notify 8.2.1, M3 Pro) | A save felt as lag: kqueue for the file through `libc` directly |
| Explorer watching | One recursive event stream on the browsed folder (and the git folders outside it), started once for both; events classified, gathered 200 ms, then the folders read again, and the changes of the paths the events named listed again (`git status` / `git diff` limited to them, merged into the list; every file for git's own record, a `.gitignore`, a rescan or past 100 paths). Nothing ignored by git counts for the changes; git's own folder counts only for the index, `HEAD`, `packed-refs`, refs and reftable (lock files never). Scribe's own git never writes there (no optional locks, the index never refreshed), so a listing does not set off another | No polling: an idle scribe costs nothing, and a full refresh costs 0.04–2.4 s of CPU from 100 to 100,000 files, while one limited to the files touched costs about one git start-up (git limited to paths in a repository's first folder is slower: 0.1 s in real repositories). FSEvents is one stream with no descriptor per file (notify's kqueue backend holds one per file under a folder). inotify needs a watch per folder, ignored ones included: past `fs.inotify.max_user_watches` (8,192 on kernels before 5.11) scribe says watching failed, and `r` reads the folder | Linux users hitting the watch limit: add inotify watches only for folders git does not ignore |
| Git | Shell out to `git` with the safe-git rules (`ARCHITECTURE.md`) | `git grep`, `status --porcelain`, `ls-files`, `cat-file` have no exact `gix` equivalents; no libgit2 build | `git status` > 50 ms per refresh: `gix` for status only |
| Config | `toml` + `serde`, `deny_unknown_fields`, errors exit 2 | The strict "unknown setting stops scribe" rule falls out of serde | — |
| Arguments | Hand-written parser | Keeps the usage text, exit codes and `--` / `-` rules exact | — |
| Clipboard, links, editor, shell | `std::process::Command`, no shell interpolation; OSC 52 plus `pbcopy` / `wl-copy` / `xclip` | No `arboard` (links X11 / objc) | — |
| Errors | Typed enums where a caller branches; `anyhow` only in `main`; no `unwrap` outside tests | No swallowed errors | — |
| Release | `cargo-dist`: GitHub release archives (macOS, Linux; arm64, x86_64), shell installer, Homebrew tap. No npm package. Linux archives are built in manylinux_2_34 containers (glibc 2.34, as RHEL 9) and checked before release (`linux-glibc-check.yml`: no glibc symbol past 2.34, starts on Rocky Linux 9) | One config for every channel; steps in `TODO.md`. An Ubuntu 22.04 build links `hypot@GLIBC_2.35`, which RHEL 9 cannot load | cargo-dist unmaintained: a hand-written workflow |

## Tests

| Where | What |
|---|---|
| unit tests in each module | the pure rules |
| `tests/snapshots.rs` | recorded renders of every fixture in `tests/snapshots` (re-record with `SCRIBE_UPDATE_SNAPSHOTS=1`) |
| `tests/invariants.rs` | every CommonMark and GFM example: no text dropped, no line wider than the width |
| `tests/explorer.rs`, `tests/cli.rs` | the explorer's tree and listings; the binary with a config file |
| `tests/security.rs` | the [security checklist](#security-checklist) |
| `test/tui-smoke.py` (`test/smoke.sh`) | the binary in a pseudo-terminal: the screen through pyte, the protocol bytes raw; every feature, including git (`d`, `D`, `--diff`, `s`) in a temporary repository |
| `bench/bench.py` | timings and memory from the outside, for any two builds; results in `bench/results` |
