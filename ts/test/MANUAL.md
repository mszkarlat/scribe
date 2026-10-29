# Manual checklist

Run before tagging a release. Automated tests cover layout; this covers terminal behaviour.

Build first: `npm run build`. Use `node bin/scribe.js FILE` or the linked `scribe` command.

The quickest pass is `scribe spikes/visual-check.md`: one document that exercises every case below, each section stating what you should see.

## Viewer

- [ ] `scribe test/fixtures/architecture.md` opens in the alternate screen, cursor hidden, status bar on the last row.
- [ ] `j`/`k`, arrows, `d`/`u`, `J`/`K`, `space`/`b`, `PgUp`/`PgDn`, `g`/`G`, `Home`/`End` all move as expected; no scrolling past the end.
- [ ] Mouse wheel scrolls three lines; `--no-mouse` leaves the mouse to the terminal (its own text selection works, the wheel scrolls the terminal).
- [ ] `?` shows the help box; any key closes it.
- [ ] `r` shows "reloaded" in the status bar and picks up edits made to the file.
- [ ] Resize the window: the document re-wraps and the same source line stays at the top.
- [ ] `q` and `Ctrl-C` quit and restore the terminal (cursor visible, no mouse escape codes leaking, previous screen contents back).
- [ ] `Esc` with nothing selected, no search and no box or prompt open does not quit: the status bar shows `press q to quit` for a moment and the viewer keeps scrolling; `q` then quits.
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

## Other files

- [ ] `scribe` on a `.sh` file shows it as highlighted `sh` code with no frame or label: `#` comments stay comments (no headings or rules), indentation and line breaks are kept.
- [ ] A script with no extension and a `#!/usr/bin/env bash` line is shown the same way, labelled `bash`.
- [ ] `scribe ~/.bashrc` (no `#!` line) is highlighted as `bash`; `~/.zshrc` as `zsh`.
- [ ] A `.yaml` or `.yml` file (try `.github/workflows/ci.yml`) is highlighted as `yaml`: keys, values and `#` comments in different colours, list items and indentation kept.
- [ ] A `.json` file (try `package.json`) is highlighted as `json`: keys, strings, numbers and `true`/`null` in different colours, laid out exactly as written; `tsconfig.json` comments are dimmed.
- [ ] A `.txt` file or a file with no extension and no shell `#!` is shown as-is with no frame, unhighlighted: `#` lines and `*` lines are not turned into headings or lists.
- [ ] In a script, `e` opens the editor at the line on screen, and an edit marks exactly the changed line.

## Search

- [ ] `/` opens a prompt in the status bar; typed keys (including `q`, `j`) go into the query; Backspace edits; `Esc` cancels.
- [ ] Enter highlights all matches, the current one distinctly, with `/query 1/N` in the status bar; `n` / `N` step and wrap around with a `search wrapped` message.
- [ ] Search ignores case: `needle`, `Needle` and `NEEDLE` find the same matches.
- [ ] A query with no matches says `no matches for "query"`.
- [ ] Resize the window or edit the file: the highlights and counts follow the new layout.

## Numbered search results

- [ ] After a search every match shows its number in the cells just before it (searching `Search` shows `1Search`, never `1earch`), black on bright magenta, distinct from the yellow matches and the green current match, readable in both a dark and a light Ghostty theme.
- [ ] The width follows the count: up to 9 matches `1`-`9`, up to 99 `01`-`99`, up to 999 `001`-`999`; the number of a match is the same as its position in the `/query N/M` counter and does not change while scrolling.
- [ ] Type a number: it jumps as soon as the last digit is typed (no Enter), including to a match off screen; the counter shows that match; in no-wrap mode a match far to the right scrolls its block sideways into view.
- [ ] After the first digit of a two- or three-digit number the status shows `go to match 4_`; `Esc` cancels only the number (highlights stay), a second `Esc` clears the search.
- [ ] A number past the last match says `no match 23, there are 17`.
- [ ] A one-letter match gets a number too. A match whose number has no room (a match at the very start of a line with three-digit numbers, the second of two adjacent matches such as `aa` in `aaaa`, or in no-wrap mode a number scrolled out of view) shows no number but can still be jumped to.
- [ ] Select text across a numbered match with the mouse: the number cells stay inverse with the rest of the selection (bold, underlined), and the copied text has the original letters, not the digits.
- [ ] Search for a single common letter in a long file (the CommonMark spec): with 1,000 or more matches no numbers are drawn and the status says `N matches, too many to number` with the real count; `n` / `N` still step.
- [ ] Digits do nothing without a search, inside the `/` prompt (they are typed into the query), in link-hint mode (`f`) and in the outline.
- [ ] Resize the window or edit the file so the count drops below 10: the numbers lose their leading zero.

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
- [ ] Local links are checked before anything is opened (make these in a temp dir next to a test file, never point them at anything you mind launching): a link to a missing file says `not opened (target does not exist)`; to a directory named `dir.md`, or a symlink `notes.md -> /System/Applications/Calculator.app`, `not opened (not a regular file)`; a symlink `run.txt -> x.command`, `not opened (symlink to a file type that is not opened)`. Calculator, Finder or Terminal never open.
- [ ] Links to `.html`, `.svg` and `.csv` files are refused with a reason (scripts, formulas); `.md`, `.pdf` and `.png` files open.
- [ ] Press `F` at the end of a file whose last screen has links, `f`, then let the file grow (append from another shell): the hint numbers either follow what is on screen or hint mode closes; a number never opens a link that is not visible.

## Editing hand-off (`e`)

- [ ] With `EDITOR=vim` (and again with `nvim`, `nano`, `hx`, `code -w` if installed): scroll into a long fenced code block so a middle code line is at the top, press `e`. The editor opens on exactly that code line. Quit without saving: back in scribe at the same place, status `no changes`.
- [ ] Click a paragraph line, press `e`: the editor opens at that paragraph's first source line. Scroll the clicked line off screen, press `e`: it opens at the top line instead.
- [ ] Add a line and save: back in scribe the new text is rendered, status `edited` (not `updated HH:MM:SS` as well), the top line is the same source line as before.
- [ ] In the editor every keystroke goes to the editor (none lost to scribe). `Ctrl-C` in the editor does not quit scribe. While the editor is open, nothing from scribe flashes over it: no status message, no redraw on resize or when diagrams finish rendering.
- [ ] Resize the terminal while in the editor: on return the layout fits the new size.
- [ ] With diagrams shown as images (Ghostty, and herdr with `kitty_graphics = true`): after returning from the editor every diagram on screen is drawn again, none missing or garbled.
- [ ] Add a fenced block in a new language (`rust`, say) in the editor: on return it gets highlighted shortly after.
- [ ] `EDITOR=nosuchcmd scribe file.md`, press `e`: back at once with `editor not found: "nosuchcmd"`, the viewer scrolls and quits normally, and the shell is fine after quitting (echo on, cursor visible, no mouse junk).
- [ ] `--no-mouse`: after returning from the editor the terminal's own mouse selection still works (no mouse reporting turned on).
- [ ] `e` does nothing in the `/` prompt (it is typed), in the outline, in link-hint mode; with a half-typed search number it only cancels the number.

## Remembered position

- [ ] Scroll, quit, reopen the same file: it opens at the same place with a `where you left off` message.
- [ ] Scroll so that a line in the middle of a long code block is at the top (say line 83 of the block): resize the window, press `w` twice, and save the file from an editor; that same code line stays at the top each time. Quit and reopen: the same code line is at the top. Inside a long wrapped paragraph the top stays on the same row (scaled when a resize re-wraps it).
- [ ] Press `q` within half a second of starting (before the terminal has answered the capability probe): the position is still saved, and `--timing` still prints its timings.
- [ ] `--no-restore` opens at the top and does not overwrite the saved position.
- [ ] Make `~/.local/state/scribe` unwritable: scribe still opens and quits normally.

## Live reload

- [ ] Open a file, edit it in another pane: the view updates in place, `updated HH:MM:SS` appears in the status bar, the top line stays put.
- [ ] Save from an editor that writes via rename (vim, VS Code) and from one that truncates in place: both reload, neither blanks the screen.
- [ ] `F` shows `FOLLOW`, jumps to the end, and each later change stays at the end; `k` shows `follow paused`; `F` again resumes.
- [ ] Delete the file while viewing: "file missing" message, last render stays; recreate it: it reloads.
- [ ] `--no-watch` ignores edits until `r`.

## Change markers and jump to change (`z`, `{` `}`)

- [ ] Open a long file and, from another pane, change one line in the middle (`sed -i '' '40s/$/ EDITED/' FILE` on macOS, `sed -i` on Linux): the view does not move and the status says `updated HH:MM:SS, 1 line changed below`. Edit a line on screen: its rows flash green for about a second and a half, leaving the `▎` marker; the flash reads well on dark and light themes. Scroll there: that paragraph has a green `▎` in the first column, nothing covers its text.
- [ ] The marker colours read well on a dark and on a light terminal theme (green `▎`, red `▔` / `▁`).
- [ ] Delete a line inside a code block: the code line just below the gap gets a red `▔`; delete the last lines of the file: the last row gets a red `▁`.
- [ ] Change a line inside a code block: only that code line (and its `↳` rows) is marked. Change one word of a wrapped paragraph, a table cell, a list item, a quote, the front matter: the whole block is marked.
- [ ] Change a mermaid fence with images on: the image rows get the marker in column 0 and the image itself is intact.
- [ ] Edit above the screen: the text at the top stays where it was, and the status says `above`.
- [ ] Press `z`: the status bar shows `JUMP`. Edit something far below: the view scrolls so the change sits a third of the way down. Edit a line that is already on screen: the view does not move.
- [ ] With `JUMP` on, open the help (`?`) or the outline (`o`), or start typing a search number, then edit the file: the view stays put; after closing, `}` goes to the change.
- [ ] `F` turns `JUMP` off (status `follow on, jump to change off`); `z` turns `FOLLOW` off.
- [ ] Make two separate edits: `}` and `{` step between them (`change 1/2`, `change 2/2`) and wrap around with a note.
- [ ] `Esc` with markers shown clears them (no quit, no `press q to quit`); `}` then says the marks were cleared. A partly typed number and a search are cleared before the markers.
- [ ] Resize the window and press `w`: the markers stay on the changed rows.
- [ ] `e`, change a line in the editor, quit: back at the same place, the change is marked, no jump even with `JUMP` on.
- [ ] Search for a word at the start of a marked paragraph with 10 or more matches: the two-digit number takes the margin and covers the marker; clearing the search shows the marker again.
- [ ] Save the same content again (`:w` in vim without changes): no new `updated` message, markers unchanged. `r` on unchanged content says `reloaded, no changes` and keeps the markers.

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
