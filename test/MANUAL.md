# Manual checklist

Run before tagging a release. Automated tests cover layout; this covers terminal behaviour.

Build first: `npm run build`. Use `node bin/scribe.js FILE` or the linked `scribe` command.

The quickest pass is `scribe spikes/visual-check.md`: one document that exercises every case below, each section stating what you should see.

## Viewer

- [ ] `scribe test/fixtures/architecture.md` opens in the alternate screen, cursor hidden, status bar on the last row.
- [ ] `j`/`k`, arrows, `d`/`u`, `space`/`b`, `PgUp`/`PgDn`, `g`/`G`, `Home`/`End` all move as expected; no scrolling past the end.
- [ ] Mouse wheel scrolls three lines; `--no-mouse` leaves the wheel to the terminal (text selection still works).
- [ ] `?` shows the help box; any key closes it.
- [ ] `r` shows "reloaded" in the status bar and picks up edits made to the file.
- [ ] Resize the window: the document re-wraps and the same source line stays at the top.
- [ ] `q`, `Esc` and `Ctrl-C` all quit and restore the terminal (cursor visible, no mouse escape codes leaking, previous screen contents back).
- [ ] Highlighted code blocks appear a moment after the first paint; the scroll position does not jump.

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
