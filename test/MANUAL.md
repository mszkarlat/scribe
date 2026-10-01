# Manual checklist

Run before tagging a release. Automated tests cover layout; this covers terminal behaviour.

Build first: `npm run build`. Use `node bin/scribe.js FILE` or the linked `scribe` command.

The quickest pass is `scribe spikes/visual-check.md`: one document that exercises every case below, each section stating what you should see.

## Viewer

- [ ] `scribe test/fixtures/architecture.md` opens in the alternate screen, cursor hidden, status bar on the last row.
- [ ] `j`/`k`, arrows, `d`/`u`, `space`/`b`, `PgUp`/`PgDn`, `g`/`G`, `Home`/`End` all move as expected; no scrolling past the end.
- [ ] Mouse wheel scrolls three lines; `--no-mouse` leaves the mouse to the terminal (its own text selection works, the wheel scrolls the terminal).
- [ ] `?` shows the help box; any key closes it.
- [ ] `r` shows "reloaded" in the status bar and picks up edits made to the file.
- [ ] Resize the window: the document re-wraps and the same source line stays at the top.
- [ ] `q`, `Esc` (with nothing selected and no search) and `Ctrl-C` all quit and restore the terminal (cursor visible, no mouse escape codes leaking, previous screen contents back).
- [ ] Highlighted code blocks appear a moment after the first paint; the scroll position does not jump.

## Mouse selection

- [ ] Drag across text: the cells turn inverse while dragging; on release the status says `copied N characters` and the text pastes elsewhere (try once in bare Ghostty and once in a herdr pane, where only `pbcopy` may get through if OSC 52 is blocked).
- [ ] Selecting one character says `copied 1 character`; selecting only a diagram image says `nothing to copy`.
- [ ] A plain click clears the highlight and copies nothing.
- [ ] Double-click copies a word, triple-click a line.
- [ ] Select across a framed code block, including a wrapped line: the paste is the code only, no frame or `↳`, the wrapped line in one piece.
- [ ] Drag onto the status bar or the top row and hold: the view scrolls and the selection grows; release copies all of it.
- [ ] Scroll with the wheel after selecting: the highlight stays on the same text.
- [ ] Shift-drag still gives the terminal's own selection; with `--no-mouse` plain dragging does.
- [ ] `Esc` clears a selection without quitting.

## Search

- [ ] `/` opens a prompt in the status bar; typed keys (including `q`, `j`) go into the query; Backspace edits; `Esc` cancels.
- [ ] Enter highlights all matches, the current one distinctly, with `/query 1/N` in the status bar; `n` / `N` step and wrap around with a `search wrapped` message.
- [ ] A lower-case query ignores case; one with a capital matches case exactly.
- [ ] A query with no matches says `no matches for "query"`.
- [ ] Resize the window or edit the file: the highlights and counts follow the new layout.

## Outline and headings

- [ ] `o` lists all headings indented by level with the current section selected; `j`/`k` move, Enter jumps, `Esc` or `o` closes.
- [ ] In a document with more headings than rows (the CommonMark spec, or a narrow window), the list scrolls and shows `a-b of N`.
- [ ] A document without headings says `no headings in this document`.
- [ ] `[` and `]` jump to the previous and next heading.

## No-wrap mode

- [ ] `w` shows `NOWRAP`; wide code blocks and tables keep their width and show `›` where they continue.
- [ ] `h`/`l` and the arrows scroll the topmost wide block on screen; `‹` shows on the left once scrolled; other blocks do not move.
- [ ] A horizontal wheel or trackpad swipe scrolls the block under the pointer.
- [ ] No row is ever wider than the window (no wrapping onto a second terminal line), including with CJK in a table.
- [ ] `w` again returns to soft-wrap; `h`/`l` then say sideways scrolling needs no-wrap mode.

## Links

- [ ] `f` numbers the links on screen and the status bar asks for a number; typing it opens the URL in the browser (macOS `open`, Linux `xdg-open`).
- [ ] An in-page link (`#heading`) jumps to the heading instead.
- [ ] More than nine links on screen: two-digit labels, opened without Enter.
- [ ] `Esc` cancels; no links on screen says `no links on screen`.

## Remembered position

- [ ] Scroll, quit, reopen the same file: it opens at the same place with a `where you left off` message.
- [ ] `--no-restore` opens at the top and does not overwrite the saved position.
- [ ] Make `~/.local/state/scribe` unwritable: scribe still opens and quits normally.

## Live reload

- [ ] Open a file, edit it in another pane: the view updates in place, `updated HH:MM:SS` appears in the status bar, the top line stays put.
- [ ] Save from an editor that writes via rename (vim, VS Code) and from one that truncates in place: both reload, neither blanks the screen.
- [ ] `F` shows `FOLLOW`, jumps to the end, and each later change stays at the end; `k` shows `follow paused`; `F` again resumes.
- [ ] Delete the file while viewing: "file missing" message, last render stays; recreate it: it reloads.
- [ ] `--no-watch` ignores edits until `r`.

## Diagrams

- [ ] `scribe test/fixtures/architecture.md` in Ghostty: the three mermaid fences show as images a moment after the first paint, sized to the pane, in the terminal's colours.
- [ ] Same in a herdr pane with `kitty_graphics = true`; switch panes and back, the images are still there.
- [ ] Scroll an image half off the top and the bottom: the visible part stays correct.
- [ ] Resize the window narrower: the images shrink to fit after the re-layout.
- [ ] `--no-images`: each fence becomes a framed text listing with a `· text` label.
- [ ] Break a fence while viewing (delete a line mid-diagram): the listing with "image failed" appears, the rest of the document is unchanged; fix it: the image returns.
- [ ] Second open of the same file is instant (cache under `~/.cache/scribe/`); `--no-cache` re-renders.

## Environments

- [ ] Bare Ghostty window.
- [ ] herdr pane, including after switching panes and back.
- [ ] Very narrow pane (30 columns): tables fall back to stacked "header: value" lines, code blocks keep their frames.
- [ ] Piped: `scribe FILE | head` prints plain text without escape codes; `--color` keeps colour; `--width 60` changes the wrap.

## Content

- [ ] `test/fixtures/edge-cases.md`: front matter header, all six heading levels, task lists, nested quotes, alerts, tables with CJK and emoji, tabs in code, footnotes.
- [ ] A half-written file (unclosed code fence) renders the fence to end of file without crashing.
