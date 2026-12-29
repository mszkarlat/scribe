# How scribe works

A guided tour of how scribe runs, one diagram at a time, in the order things happen. `ARCHITECTURE.md` maps the modules and cross-cutting invariants; this document traces the control and data flow between them. Every diagram is a mermaid fence, so `scribe HOW-IT-WORKS.md` renders them directly.

Names in `code` refer to Rust items in `src/`: `ui::run` is `src/ui/run.rs`, `Viewer::handle` is a method in `src/ui/viewer/mod.rs`, and so on.

## 1. From the command line to a mode

`main.rs` parses command-line arguments first, right after checking for the internal `--render-diagram` worker flag. One-shot flags return before the normal startup path loads `config.toml`. On a normal run, `config.toml` is loaded before any document is read or the viewer touches the terminal; any syntax error or unknown setting stops scribe with exit status 2 rather than being ignored.

```mermaid
flowchart TD
    A[scribe args] --> B{parse_args}
    B -->|help, version, config, health, update| Z[run command and exit]
    B -->|normal run| E[load config.toml]
    E -->|invalid config| X[exit 2, naming the file]
    E -->|valid or absent| F{what to show}
    F -->|folder| G[browse mode]
    F -->|file or stdin| H[read and parse]
    H -->|stdout is not a tty| I[lay out, print, exit]
    H -->|stdout is a tty| J[viewer]
    G --> J
```

`--config` creates `config.toml` from the commented template if the file does not exist, skips loading it so a broken config can still be repaired, and opens it in `$VISUAL` or `$EDITOR` (`vi` by default). `--health` validates `config.toml`, checks external tools and diagram fonts, briefly enters raw mode to probe terminal capabilities, and exits with status 1 if `config.toml` is invalid. Neither flag starts the viewer.

Preference flags only turn settings off: `--no-mouse` overrides `mouse = true` in `config.toml`, while `mouse = false` in `config.toml` keeps mouse support off (`watch`, `restore`, and `images` merge the same way).

## 2. The rendering pipeline

In the viewer, a document crosses four stages from raw bytes to terminal output. The first three stages build plain data values with no terminal I/O, so each is unit-tested on its own; `ui::paint` writes the resulting `Frame` to stdout through `ratatui` in one synchronised update.

```mermaid
flowchart LR
    A[raw bytes] --> B[sanitise]
    B --> C[parse: comrak or bare code]
    C --> D[Doc tree]
    D --> E[layout at target width]
    E --> F[Line rows]
    F --> G[Viewer state]
    G --> H[Frame]
    H --> I[ratatui, one sync update]
```

- **sanitise** (`style::text::sanitise`) strips ASCII control characters (except `\n` and `\t`), DEL, C1 control codes, bidirectional overrides and isolates, and the Kitty image placeholder character, so document text can never inject terminal escape sequences.
- **parse** (`document`) splits off front matter and parses markdown into a `Doc` tree with comrak, recording each block's 1-based source line range. Non-markdown files become a `Doc` with one bare code block: one `Line` per source line before soft-wrapping (when `wrap` is on, long lines wrap onto `↳ ` continuation rows).
- **layout** (`layout`) turns a `Doc` into `Vec<Line>` for a target column width. It wraps paragraphs, frames code blocks, fits tables, places footnotes at the end, and queries two injected callbacks: syntax-highlighted rows for code blocks, and image status for mermaid fences.
- A **Line** holds styled text segments plus navigation metadata: source line range, block id, line kind, heading level and text, link cell ranges, code cell range, and no-wrap horizontal scroll offset.
- A **Frame** holds the visible body rows and the status bar row produced by `Viewer`; `ui::paint` converts them into `ratatui` buffer cells and flushes them inside a synchronised update (`CSI ?2026h` ... `?2026l`).

Piped output (stdout not a terminal) stops after `layout` and writes the rendered lines directly to stdout.

## 3. One thread owns everything

The main thread in `ui::run` owns the terminal and `Viewer`. Background threads (and a thread supervising the diagram worker process) run blocking or CPU-heavy work and send results back as `Event` values over one `mpsc` channel. Because only the main thread mutates `Viewer`, viewer state needs no locks.

```mermaid
flowchart LR
    T[input thread: Input] --> Q((event channel))
    S[signal thread: Resize, Terminate] --> Q
    W[watcher thread: Watch] --> Q
    E[tree watcher thread: Tree] --> Q
    H[highlight thread: Highlight] --> Q
    G[listings: Files, Changes, Grep, Base] --> Q
    D[diagram worker thread: Diagram] --> Q
    C[command thread: CommandDone] --> Q
    Q --> M[main thread event loop]
    M --> V[Viewer]
    M --> P[paint]
```

Listing threads also emit `Ignored` (paths ignored by git, dimmed in the explorer), and clipboard copies spawn a short-lived thread that emits `CopyProblem` if the platform clipboard tool fails.

The event loop waits on the channel with a timeout set to the earliest upcoming deadline: a held sequence or stalled paste in `KeyDecoder`, a `Viewer` timer (status note expiry, change-flash expiry, edge-drag scroll tick, or debounced `git grep`), a throttled highlight re-layout, or the terminal probe deadline. After handling an event and any due timers, it starts any background jobs `Viewer` queued and paints at most once.

## 4. The life of a key press

Input bytes are read from scribe's own non-blocking descriptor on the terminal's device (`/dev/ttys004`, named by `ttyname`; not `/dev/tty`, which macOS's poll cannot wait on) rather than stdin, so piped markdown on stdin and interactive input never mix. `KeyDecoder` decodes that stream on the main thread because terminal replies (colours, cell size, graphics support, device attributes) arrive on the same descriptor and must never become key presses.

```mermaid
sequenceDiagram
    participant TTY as terminal device
    participant IN as input thread
    participant LOOP as event loop
    participant DEC as KeyDecoder
    participant V as Viewer
    TTY->>IN: raw bytes
    IN->>LOOP: Event Input
    LOOP->>DEC: feed bytes
    DEC-->>LOOP: Key variants or Reply
    LOOP->>V: handle input Key
    V-->>LOOP: Outcome
    LOOP->>LOOP: act on Outcome
    LOOP->>LOOP: start queued jobs, paint once
```

- A **Reply** goes only to the capability probe, never to `Viewer`. All other `Key` variants—key presses, mouse clicks and drags, scroll-wheel ticks, and bracketed pastes—go to `Viewer::handle`.
- An **Outcome** tells the event loop what `Viewer` needs from outside: paint, ignore, quit, reload the file, open the editor, copy text to the clipboard, open an external link, select a browsed file, show a notice in place of the file, list files for the finder, run a `!` command, or open a shell.
- Escape sequences split across reads are held until the remaining bytes arrive (and never expired while unread input chunks wait in the channel). A lone `ESC` becomes `Escape` after 50 ms. Any other unfinished sequence held past 500 ms—or exceeding 4 KB—is dropped, and its trailing bytes are skipped up to its terminator (or a new `ESC`), never typed.

`KeyDecoder` state transitions for bracketed pastes and dropped sequences:

```mermaid
flowchart TD
    N[Normal: decode keys and replies] -->|paste start| P[Pasting: buffer up to 64 KB]
    P -->|paste end: emit Paste| N
    P -->|over 64 KB or 2 s stall: emit prefix| D[Discarding rest of paste]
    D -->|paste end or Ctrl-C| N
    N -->|over 4 KB or 500 ms timeout| S[Skipping rest of sequence]
    S -->|terminator or new ESC| N
```

## 5. Starting the viewer

`run_viewer` paints the first frame without waiting for the terminal to say what it can do, so a slow terminal or SSH link never delays startup. The graphics query goes out just before that frame, on the blank screen, and is wiped at once: terminals that do not know APC strings (PuTTY 0.78, which mRemoteNG may embed) print it as text, and after a frame that text would scroll the screen. The other queries follow the frame. On that first frame, mermaid fences are laid out as framed source code.

```mermaid
sequenceDiagram
    participant R as run_viewer
    participant V as Viewer
    participant T as terminal
    R->>T: raw mode, alternate screen
    R->>V: build initial layout
    R->>T: graphics query, wiped at once
    R->>T: paint first frame
    R->>T: probe cell size, colours, DA1
    T-->>R: replies ending with DA1
    R->>V: apply background and diagram mode
    R->>T: repaint with tint, listings or images
```

The probe ends with Primary Device Attributes (DA1) as a sentinel. If DA1 does not arrive within 400 ms, the probe finishes with what it has: without Kitty graphics confirmed, mermaid fences switch from framed source to structured text listings. Late replies that arrive afterward are settled after a brief quiet spell (or a late DA1) and still turn images and the explorer's darker background tint on.

## 6. Live reload

When an editor or external tool saves the watched file, scribe reloads it in place, keeps the reader on the same content, and marks changed rows in the gutter.

```mermaid
sequenceDiagram
    participant E as editor
    participant FS as file system
    participant W as watcher thread
    participant L as event loop
    participant V as Viewer
    E->>FS: save
    FS-->>W: notify event
    W->>W: no wait once the writer closes the file (macOS: appends only), else 25 to 200 ms
    W->>FS: read_regular
    W->>L: Event Watch with generation and text
    L->>L: drop stale watcher generation
    L->>V: apply_content
    V->>V: diff lines against shown text
    V->>V: re-layout and restore reading anchor
    V->>V: mark and flash changed rows
```

- The **reading anchor** (`nav::anchor`) records the 1-based source line and row offset at the top of the viewport. After a re-layout, `Viewer` restores the top row to the same content (or jumps to the bottom in follow mode `F`, or to the change in jump mode `z`).
- Atomic rename saves (such as `vim`'s) briefly remove or replace the file. Only the file is watched (browse mode watches the folder separately, see §9). A watch that ends with the file renamed away is started again on the file at the path before it is read. If `read_regular` sees `NotFound` mid-save, the watcher retries once after 200 ms before reporting the file missing, then looks for it every 500 ms until it is back.
- The file is read as soon as its writer closes it, so a save shows whole and without a wait. On macOS the event for that also comes when a save empties the file before writing, so there only an append is shown at once; any other change is read again 25 ms later. An event that does not say so is read 25 ms after the last one. A save that renames a finished file over the original is read after 25 ms, since the new file is there already.
- Writes whose content matches what is already on screen are ignored. An empty read of a non-empty file is retried once after 150 ms so truncate-then-write editors do not flash blank.

## 7. Syntax highlighting

Syntax highlighting runs on a dedicated thread so grammars never block key handling. Layout never waits for it: uncached lines of a code block are drawn plain first and recoloured as highlighted chunks arrive.

```mermaid
sequenceDiagram
    participant V as Viewer layout
    participant HL as Highlights cache
    participant TH as highlight thread
    participant L as event loop
    V->>HL: lookup block
    HL-->>V: miss, draw plain
    V->>HL: request_missing
    HL->>TH: missed blocks from this layout
    TH->>TH: highlight in chunks
    TH->>L: Event Highlight chunk
    L->>V: take_highlight
    alt visible, markdown, or final chunk
        V-->>L: request re-layout
        L->>V: throttled refresh
    else off-screen chunk in bare code
        V->>V: record skipped line range
    end
```

Each `request_missing` batch replaces any older queue on the highlight thread, so fast scrolling never finishes blocks from views already left behind. The highlight thread sends the first 64 lines early and streams subsequent chunks roughly every 100 ms. Highlight re-layouts are throttled to at most once every 100 ms (or twice the last layout's duration when layout is slower). In a bare code file, intermediate chunks wholly off screen are recorded without re-laying out until the reader scrolls onto those lines.

## 8. Mermaid diagrams

Mermaid fences are rendered to PNG in a long-lived child process, `scribe --render-diagram`, supervised by a background thread. Because rendering runs in a separate process, a slow or runaway diagram can be killed without killing scribe.

```mermaid
sequenceDiagram
    participant LAY as layout
    participant SVC as DiagramService
    participant C as disk cache
    participant WK as worker process
    participant T as terminal
    LAY->>SVC: status of fence at width
    SVC->>C: look up by request hash
    alt hit in memory or disk cache
        C-->>SVC: PNG and cell size
        SVC-->>LAY: Ready, image id and cell size
        LAY->>LAY: build Unicode placeholder rows
        SVC->>T: Kitty transmit before paint, once near the view
    else cache miss
        SVC-->>LAY: Pending, draw framed source
        SVC->>WK: length-prefixed request
        WK->>WK: mermaid to SVG (beautiful-mermaid or mermaid-rs-renderer) to PNG
        WK-->>SVC: PNG and cell size
        SVC->>C: store atomically, trigger re-layout
    end
```

- Cache keys hash the running binary (its size and modification time, so a rebuild or upgrade never reuses another build's images) and the full render request: mermaid source, terminal foreground and background colours, available column width, and cell pixel size.
- A render past 20 s is killed (and the worker respawned on the next job) so only that fence fails. A successful render resets the timeout counter, but once three renders time out, the remaining render queue is dropped and other uncached fences in the document are immediately marked failed rather than tried; the budget resets once a layout no longer asks for any timed-out fence.
- Images are placed in the text grid with Kitty Unicode placeholder cells, while `DiagramService::pending_sequences` supplies the Kitty transmissions and deletions written by `ui::paint` before the frame (outside its synchronised update). An image is sent once its rows come within a screen of the view and deleted once they are more than two screens away, so the terminal never holds a long document's images all at once; leaving the screen (quit, the editor, a shell) deletes each sent image by id. Placeholders scroll and clip with surrounding text like any other row.
- Without Kitty graphics, with `--no-images`, or when a render fails, flowcharts, state diagrams, sequence diagrams, and C4 diagrams fall back to structured text listings (other diagram types stay framed source).

## 9. Browse mode and git

`scribe DIR` (or `scribe` with no arguments in a terminal) opens browse mode with the explorer tree on the left. Git queries (`Job::Ignored`, `Job::Changes`, `Job::Grep`, `Job::Base`, `Job::Commits`) and full-tree file listings for the fuzzy finder (`Outcome::ListFiles`) run on background threads. With watching on, the tree watcher holds one recursive event stream (FSEvents, inotify) on the browsed folder and its git folders, and sends `Tree(Stale)` 200 ms after the first event of a burst: `tree` when a name was added, removed or renamed (the loop reads the folders again, as `r` does), and `changes` with the paths whose changes may differ (in `c` / `d`, `Job::Changes` lists those paths again, `git status` and `git diff` limited to them, and the explorer merges the result into the list shown). Git's index, `HEAD` or refs moving, a `.gitignore` edit, dropped events or more than 100 paths list every file again. Paths under what git ignores are skipped, and opens and reads never count, so scribe's own git and folder reads set nothing off; with nothing changing on disk it does no work. A changes listing the disk outdates while it runs is not stopped: the paths changed meanwhile are listed after it lands; a result equal to what is shown (the same files, line counts and base commit) is dropped. Reading the folders again does not stop the finder's file listing or the ignored-paths lookup either: the file list is marked stale, an open finder shows it and lists again once the running listing lands (keeping its selection), and the ignored paths are looked up once more after the running lookup, so a folder slower to list than the changes come still shows its files. `r`, `!` and `c` / `d` / `b` always list every file. Opening a folder always reads it again. Each explorer listing carries a `Ticket` (with a cancellation flag), and each `HEAD` blob read carries a generation counter; when an event returns, `Viewer` drops it if a newer request, folder, or file has superseded it.

```mermaid
sequenceDiagram
    participant U as reader
    participant V as Viewer
    participant L as event loop
    participant G as git thread
    U->>V: press d
    V->>V: explorer.request_changes, ticket
    V-->>L: queue Job Changes
    L->>G: git status and diff --numstat, filters cleared
    G-->>L: Event Changes with ticket
    L->>V: take_changes
    V->>V: check ticket is still current
    V->>V: list changed files, select one
    V-->>L: queue Job Base for shown file
    L->>G: git cat-file HEAD copy
    G-->>L: Event Base with generation
    L->>V: take_base
    V->>V: diff against HEAD, removed lines put back
```

In `d`, markdown files are laid out as raw source lines rather than rendered prose so every changed line can be marked and every removed line inserted. The old file is laid out and highlighted whole, so removed lines keep their syntax colours; added and removed rows are tinted 20% red or green over the terminal's reported background, out to the pane's edge, with a solid red or green `-` / `+` gutter cell. Without a reported background the removed lines are drawn red instead.

`b` lists the work tree and the recent commits (`Job::Commits`, `git log`, each with its first parent) in the finder box. `Space` marks one row (`Finder::mark`, an index into the rows, so narrowing keeps it); `Enter` picks the rows from the mark to the selection, or the selection alone, and `commits::span_of` turns them into a `Span`: the base is the oldest commit's first parent (the empty tree for a first commit), the tip the newest commit, or the work tree when the run reaches its row. The work tree alone is the default span, HEAD against the disk. `GitState::span` holds it and `Job::Changes` lists across it:
- **work tree, against HEAD:** `git status`.
- **work tree, against a base:** `git diff --raw <base>` plus the untracked files. A binary file it calls modified, with its mode and type unchanged, stays listed only when its bytes on disk hash differently from the base's blob that `--raw` names: with the index never refreshed, a newer timestamp alone looks modified.
- **two commits:** `git diff --raw <base> <tip>`, which reads nothing from disk.

`Job::Base` reads the old copy from the base. When the tip is a commit, `Viewer::committed_copy` names that commit for every listed file (the base for a deleted one), and the run loop reads it from git: `shown_committed` keeps it unwatched, never reloaded from disk, its position not remembered, and `e` refuses it. `GitState::shown_from` records the revision the shown text came from, so a listing that names another reads the file again. Leaving `c` / `d`, browsing another folder, or a listing that fails (git's own message is shown) resets the span; a file shown from the tip is then read from disk.

In a git work tree the explorer gives one row under the tree to a mode bar (`explorer::modes`). The view it shows (all files, changed, diff) is derived from the state `c` and `d` already keep, so it cannot disagree with them, and a click goes to a view through the same function as its key (`a`, `c`, `d`; nothing happens on the view that is on). The status bar tags the view on a surface of its own: the terminal's reported background moved 15% toward white, or toward black on a light one, and inverse when no background was reported.

The explorer's listing modes:

```mermaid
flowchart TD
    A[every file] -->|c| C[changed files, rendered whole]
    A -->|d or diff flag| V[changed files, diffed against HEAD]
    C -->|d| V
    V -->|c| C
    C -->|a or Esc| A
    V -->|a or Esc| A
```

Content search (`s`, or `/` in the explorer) narrows whichever file list is active to files containing the query, using `git grep`.

## 10. Handing the terminal to the editor

Pressing `e` hands the terminal to `$VISUAL` (or `$EDITOR`, defaulting to `vi`) at the source line being read, then takes the terminal back and marks whatever changed.

```mermaid
sequenceDiagram
    participant V as viewer
    participant R as run loop
    participant T as terminal
    participant E as editor
    V->>R: Outcome Edit
    R->>R: snapshot regular file up to 256 MB
    R->>R: pause input thread, flush decoder
    R->>T: clear images, leave alt screen, cooked
    R->>E: run editor at current source line
    E-->>R: exit
    R->>T: reclaim foreground, raw, alt screen
    R->>R: reset frame buffer, resume input
    R->>V: take_content, mark changes, keep anchor
    R->>T: repaint every cell
```

Non-regular files (FIFOs, devices) are refused before leaving the viewer; regular files larger than 256 MB are still opened in the editor, skipping only the before-and-after snapshot diff.

A `Ctrl-C` typed in the editor sends `SIGINT` to the whole foreground process group, scribe included. Scribe counts `SIGINT`s synchronously inside the low-level signal handler and records that count when reclaiming the terminal, so any `SIGINT` generated while the child owned the terminal—even if delivered late to the signal thread—is ignored.

## 11. Trust boundaries

What can be hostile, and where scribe stops it.

| What can be hostile | Where scribe stops it | Read |
|---|---|---|
| document text, file and folder names, git and command output | C0 controls (except `\n` and `\t`), DEL, C1 codes, bidi overrides and isolates, and the Kitty placeholder character removed before layout or status rendering | `style::text::sanitise` |
| paths git prints (a crafted index) | accepted only when non-empty and every path component is a plain name (rejecting `..`, `.`, and a leading `/`) | `explorer::files::is_inside` |
| the browsed repository's git config | `--no-optional-locks`, `core.fsmonitor=false`, `core.hooksPath=/dev/null`, `GIT_NO_LAZY_FETCH=1`, and repo-redirecting variables cleared; every configured filter driver blanked for `git status` and `git diff --numstat`, which also runs no external diff or textconv | `explorer::files::safe_git`, `explorer::status` |
| bytes from the terminal | terminal replies separated from keys; pastes capped at 64 KB and held sequences at 4 KB or 500 ms, with trailing bytes skipped to their terminator | `term::input::KeyDecoder` |
| links in a document | web and mailto links rebuilt from parsed parts (mailto fields allowlisted); local paths resolved through symlinks and restricted to document and image extensions | `nav::links` |
| FIFOs, devices and huge files | in the viewer, checked by `stat`, opened with `O_NONBLOCK`, re-checked with `fstat`, and capped (2 MB for browse previews; CLI file arguments still allow `<(cmd)` pipes) | `document::read::read_regular` |
| diagram source | rendered in a separate process killed after 20 s; source length, raster pixels, and PNG bytes capped, with SVG `<image>` and `<feImage>` tags stripped | `diagram::worker`, `diagram::service` |
| a shared cache folder | used only when it is a real directory owned by the current user and not writable by group or others; cache files opened with `O_NOFOLLOW` and `O_NONBLOCK` | `diagram::cache` |

## Where to read next

| To understand | Start at |
|---|---|
| startup and modes | `src/main.rs` |
| the event loop and threads | `ui::run::Session::event_loop` |
| keys and replies | `term::input::KeyDecoder::feed` |
| what a key does | `ui::viewer::Viewer::key` |
| parsing | `document::parse_markdown` |
| layout | `layout::layout` |
| keeping the reader's place | `nav::anchor` |
| change markers | `nav::diff`, `nav::changes` |
| browse mode and git | `ui::viewer::git`, `explorer::status` |
| diagrams | `diagram::service`, `diagram::worker` |
