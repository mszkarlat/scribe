---
title: scribe visual check
purpose: one document that exercises every rendering case and every code-review fix
run: scribe tests/visual-check.md
---

# scribe visual check

Open this file with `scribe tests/visual-check.md` and scroll through it. Every section says what you should see. Above this heading there should be a dimmed front-matter block with a `yaml front matter` label, and this H1 should be bold, coloured, with a rule under it.

Keys to try while you are here. `Alt-j` (or `Option-j`) must do nothing, not quit. `Esc` never quits: it clears a selection or search, or closes a box or prompt, and with nothing left to dismiss the status bar says `press q to quit` while the reader stays open. Quit with `q` or `Ctrl-C`. Open help with `?`, then press `Ctrl-C`: it must quit, not just close the box. Scroll fast with the mouse wheel: nothing should quit or print garbage. Resize the window: the text re-wraps and the same section stays at the top.

## 1. Headings

### H3 is cyan

#### H4 is green

##### H5 is yellow

###### H6 is bold only

Each level has a dimmed `#` marker showing its depth. A heading long enough to wrap keeps its continuation lines indented past the marker, like this one which goes on and on and on past the width of any reasonable pane so that it has to wrap.

## 2. Inline styles

Plain, _emphasis_, **strong**, **_both_**, ~~strikethrough~~, `inline code`, a [link with text](https://example.com/some/path) followed by its dimmed URL, an autolink <https://example.com> shown once, and a footnote reference[^note]. Inline <span>html</span> is dimmed. Hard break here  
then the next line. A very long word, Pneumonoultramicroscopicsilicovolcanoconiosis_followed_by_more_characters_than_any_pane_is_wide, is hard-broken by grapheme rather than overflowing.

Wide characters: 日本語のテキストと絵文字 🎉 👍🏽 and combining marks: é café. Lines containing these must still end at the right margin, not past it.

Tabs in prose become single spaces. A tab in `inline	code` too.

![alt text for an image](https://example.com/picture.png)

## 3. Lists

- bullet level one
  - level two uses a hollow bullet
    - level three uses a square, and this item is long enough to wrap so you can see the continuation indent lining up under the text
  - back to level two
- [ ] an open task
- [x] a finished task, shown with a check mark

1. ordered one
2. ordered two
   with a lazy continuation line
3. ordered ten, so the markers are right-aligned

3) a list starting at three

- a loose list item

- another loose item with two paragraphs.

  The second paragraph is indented under the bullet.

## 4. Quotes and alerts

> A quote with a bar on the left.
>
> > A nested quote, with _styled_ text.

> [!NOTE]
> A note alert: blue title, blue bar.

> [!TIP]
> A tip: green.

> [!IMPORTANT]
> Important: magenta.

> [!WARNING]
> A warning with **bold** text and a list:
>
> - one
> - two

> [!CAUTION]
> Caution: red.

### 4.1 Deep nesting must not crash (review fix)

Thirty nested quotes. Before the fix this threw at 19 levels. Now it renders bars down to a single column and the text is cut at the right margin, never past it.

> > > > > > > > > > > > > > > > > > > > > > > > > > > > > > deep text 日本語 that would once have crashed the layout

## 5. Tables

| Left                     |  Center  |    Right |
| :----------------------- | :------: | -------: |
| a                        |    b     |        c |
| longer cell content here | 中文字符 | 👍 emoji |

Column widths follow the content. The wide table below shrinks its widest columns first, keeping words whole for as long as it can:

| A very wide table with many columns | second | third column | fourth | fifth column is here | sixth |
| ----------------------------------- | ------ | ------------ | ------ | -------------------- | ----- |
| 1                                   | 2      | 3            | 4      | 5                    | 6     |

Shrink the window to under 30 columns: the table becomes stacked `header: value` lines instead of a frame.

## 6. Code blocks

Every frame below has a label in the top border, and the top border is exactly as wide as the body (review fix: it was one cell short).

```ts
export function greet(name: string): string {
  // keywords magenta, strings green, comments dim, functions bright blue, types cyan
  const count: number = 42;
  return `hello ${name} ${count}`; // this comment is long enough that it has to wrap in an eighty-column pane, with a continuation marker
}
```

```python
def fib(n: int) -> int:
    """Docstring is a string, so green."""
    return n if n < 2 else fib(n - 1) + fib(n - 2)
```

```bash
#!/usr/bin/env bash
set -euo pipefail
for f in *.md; do echo "$f"; done
```

```json
{ "name": "scribe", "version": "0.1.0", "ok": true, "count": 3 }
```

```yaml
title: scribe
tags: [reader, terminal]
nested:
  key: value
```

```
no language: no label in the frame, plain text
	this line starts with a tab, expanded to four spaces
```

    an indented code block
    	with a tab inside

### 6.1 Control characters (review fix)

The inline code and the block below contain a literal ESC byte followed by `[31m`. The ESC is stripped, so you see the text `[31m` and nothing turns red: `a[31mb`.

```
x[31my[2Jz
```

## 7. Diagrams

In Ghostty or herdr with `kitty_graphics = true`, each fence below is an image in your terminal's colours a moment after the first paint. Elsewhere, or with `--no-images`, each is a framed text listing with a `· text` label. The sections name what to look for.

### 7.1 Tiny flowchart (review fix: small PNGs failed to come back from the worker)

```mermaid
graph TD
  A --> B
```

### 7.2 Flowchart with shapes, labels and a subgraph

```mermaid
graph LR
  start([Start]) --> check{Valid?}
  check -->|yes| work[Do the work]
  check -->|no| stop([Stop])
  subgraph group[Grouped]
    work --> db[(Database)]
    work -.-> log[[Log]]
  end
  db --> done([Done])
```

### 7.3 State diagram

```mermaid
stateDiagram-v2
  [*] --> Idle
  Idle --> Running: start
  Running --> Paused: pause
  Paused --> Running: resume
  Running --> Done: finish
  Running --> Failed: error
  Done --> [*]
  Failed --> [*]
```

### 7.4 Sequence diagram

```mermaid
sequenceDiagram
  participant U as User
  participant S as scribe
  participant T as Terminal
  U->>S: scribe FILE.md
  S->>T: probe (graphics, cell size, colours)
  T-->>S: replies
  S->>T: first paint
  S->>T: images
```

### 7.5 Class and ER diagrams (no text listing: with --no-images they show the source)

```mermaid
classDiagram
  class Viewer {
    +run()
    +relayout()
    -paint()
  }
  class Screen
  Viewer --> Screen
```

```mermaid
erDiagram
  DOCUMENT ||--o{ LINE : has
  LINE }o--|| BLOCK : belongs-to
```

### 7.6 C4 context with named arguments and apostrophes (review fix)

The developer's description below comes from `$descr=`, and the apostrophes stay as text.

```mermaid
C4Context
  title Reader context
  Person(dev, "Developer", $descr="Reads the team's docs in a terminal")
  System(scribe, "scribe", "Renders markdown, it's a pager")
  System_Ext(term, "Terminal", "Ghostty or herdr")
  Rel(dev, scribe, "runs")
  Rel(scribe, term, $label="draws into", $techn="Kitty graphics")
```

### 7.7 C4 container with a boundary, a database, and brackets in labels

External elements are muted. Labels with `[brackets]` and `(parens)` render in full.

```mermaid
C4Container
  title Reader containers
  Person(dev, "Developer")
  Container_Boundary(app, "scribe (one Rust binary)") {
    Container(cli, "CLI", "Node", "Parses args [and flags]")
    Container(viewer, "Viewer", "raw terminal", "Pager loop (keys, resize)")
    ContainerDb(cache, "Cache", "PNG + JSON", "~/.cache/scribe")
  }
  System_Ext(term, "Terminal", "Kitty graphics")
  Rel(dev, cli, "runs")
  Rel(cli, viewer, "starts")
  Rel(viewer, cache, "reads and writes")
  Rel(viewer, term, "draws", "escape codes")
```

### 7.8 Tall diagram (review fix: aspect ratio)

Taller than the pane. It must look proportioned, not squashed, and scroll smoothly half on and half off the screen.

```mermaid
stateDiagram-v2
  [*] --> S1
  S1 --> S2
  S2 --> S3
  S3 --> S4
  S4 --> S5
  S5 --> S6
  S6 --> S7
  S7 --> S8
  S8 --> S9
  S9 --> S10
  S10 --> S11
  S11 --> S12
  S12 --> S13
  S13 --> S14
  S14 --> S15
  S15 --> S16
  S16 --> S17
  S17 --> S18
  S18 --> S19
  S19 --> S20
  S20 --> [*]
```

### 7.9 A fence that cannot render

The renderer rejects a flowchart header without a direction. Expect a framed `mermaid` block with an `image failed:` line at the top, then the highlighted source, and the rest of the document unaffected.

```mermaid
graph XY
  A --> B
  B --> C
```

### 7.10 An unsupported diagram type

Pie charts are not drawn; the highlighted source is shown.

```mermaid
pie title Languages
  "TypeScript" : 80
  "Python" : 20
```

## 8. Other blocks

A thematic break:

---

An HTML block, dimmed and verbatim, with its tab expanded:

<div align="center">
	<b>html block</b>
</div>

Reference-style [link][ref] and an undefined [missing][nope] reference shown literally.

[ref]: https://example.com/reference

## 9. Live reload

With this file open in scribe, append a line to it from another pane:

```bash
echo "Appended at $(date +%T)" >> tests/visual-check.md
```

The status bar shows `updated HH:MM:SS` and your position does not move. Press `F`, append again: the view jumps to the end and stays there. Press `k`: the badge reads `follow paused`. Save the file from an editor that writes via rename (vim, VS Code): same result, no blank screen. Remember to remove the appended lines afterwards, or `git checkout tests/visual-check.md`.

### 9.1 Change markers and jump to change

Every change is compared line by line with what was on screen, and the rows it touched are marked in the first column of the left margin: a green `▎` for added or modified lines, a red `▔` on the row just below lines that were only deleted (a red `▁` on the last row when the end of the file was deleted). The first load shows no markers. Stay at the top of this file and run these one at a time from another pane (macOS `sed`; on Linux write `sed -i` without the `''`):

```bash
# 1. change one line in the middle (section 12.2): the view does not move
sed -i '' 's/^A needle, a NEEDLE and a Needle\.$/A needle, a NEEDLE and a Needle, EDITED./' tests/visual-check.md
# 2. change one code line (the python block in section 6)
sed -i '' 's/Docstring is a string, so green\./Docstring EDITED, still green./' tests/visual-check.md
# 3. delete one line (the "A thematic break:" paragraph in section 8)
sed -i '' '/^A thematic break:$/d' tests/visual-check.md
```

What to expect:

1. The status reads `updated HH:MM:SS, 1 line changed below` and the top of the screen does not move. Press `}`: the status says `change 1/1` and the view scrolls so the `A needle, a NEEDLE and a Needle, EDITED.` paragraph sits a third of the way down, with a green `▎` in column 0 and its text untouched.
2. Only the docstring line of the python block is marked, not the whole block. The first marker from step 1 is gone: markers always show the difference from the last content shown.
3. The status says `1 line removed`. The paragraph is gone, and the row just below the gap (the thematic break's `─` rule) carries a red `▔`.

Press `z`: the status bar shows `JUMP`. Run the first command again with another word (for example `s/EDITED\./EDITED TWICE./`): this time the view scrolls to the change by itself. Edit a line that is already on screen: the view does not move. Press `F`: `FOLLOW` replaces `JUMP` (only one of the two is ever on). Press `Esc` with markers shown: they disappear and scribe stays open; `}` then says the marks were cleared. Undo everything with `git checkout tests/visual-check.md`.

## 10. Footnote

The footnote referenced in section 2 is listed below the rule at the very end.

[^note]: This footnote text is long enough to wrap in a narrow pane, and its continuation lines are indented under the number.

## 11. Mermaid

```mermaid
flowchart TD
A([Start]) --> B[Check User Authentication]
B --> C{Is Logged In?}

C -- Yes --> D[Load Dashboard]
C -- No --> E[Redirect to Login Page]

E --> F[User Submits Credentials]
F --> G{Valid Credentials?}

G -- Yes --> D
G -- No --> H[Show Error Message]
H --> E

D --> I([End])
```

## 12. Navigation

Each feature below says how to try it here and what you should see.

### 12.1 Select and copy with the mouse

Drag across this sentence with the left button. The cells you cross turn inverse while you drag, and when you let go the status bar says `copied N characters` and the text is on the clipboard: paste it anywhere. A plain click (press and release without moving) clears the highlight and copies nothing. Double-click a word to copy just the word, triple-click to copy the whole line. Drag past the bottom of the window (onto the status bar) or the top row and hold still: the view keeps scrolling and the selection grows.

Now select across the whole code block below, from its top border row to its bottom border row, and paste: you should get the two lines of code only, with no `│`, `╭`, `↳` or border characters, and the long line comes back as one line even though it is shown wrapped.

```python
def greet(name):  # a long line that soft-wraps in a normal pane: it must paste back as one single line of code
    return f"hello {name}"
```

With `--no-mouse` the terminal keeps the mouse: dragging uses its own selection (and Shift-drag does so in most terminals even without the flag).

### 12.2 Search

Press `/`, type `needle` and press Enter. Every match in this document turns yellow and the current one green; the status bar shows `/needle 1/N`. Press `n` and `N` to step; past the last match the status says `search wrapped to the top`. While the prompt is open, typed letters go into the query (typing `q` does not quit). Search for `Needle` with a capital: case is ignored, so it finds the same matches as `needle`, including all three in the line below. Search for a word that is not in this file: the status says `no matches for "..."` with your word. `Esc` clears the highlights.

A needle, a NEEDLE and a Needle.

### 12.2a Numbered search results

While a search is active, every match also carries its number in black on bright magenta, drawn in the cells just before it, never over it (so `needle` reads `01needle` or `1needle`, with the number in place of the space before the word; a match at the start of a line takes its number in the left margin). The number is the match's place in the document, the same as the `/needle N/M` counter, and stays the same while you scroll. Search for `needle` again: the numbers have as many digits as the count has (fewer than 10 matches: one digit; 10 to 99: two, `01`, `02`, ...; 100 to 999: three). Type a number: as soon as its last digit is typed the view jumps to that match, even one far off screen, and the counter shows it. After the first of two digits the status bar shows `go to match 1_`; press `Esc` there and only the number is cancelled (the highlights stay); a second `Esc` clears the search. Type a number larger than the count: the status says `no match N, there are M` with the real numbers. A one-letter match is numbered too: search for `x` and every `x` that has room before it carries a two-digit number; type `05` and the view jumps to the fifth `x`, with `5/N` in the counter. Where two matches touch, only the first is numbered (the second's number would sit on the first), but the second can still be jumped to by its number. Search for `e`: well over 1,000 matches, so no numbers are drawn and the status says how many and that they are too many to number; `n` still steps. Select a numbered match with the mouse: the number stays inverse like the rest of the selection, and the paste has the original letters.

### 12.2b Line numbers and go to line

This file opens without numbers. Press `L`: a dim column of source line numbers appears left of the text; a wrapped row and the later rows of a paragraph have a blank number. Type `:120` and Enter: source line 120 is at the top (or inside the block at the top, when a paragraph merges it), unless the end of the file holds the view lower. Type `:999999` and Enter: the view goes to the last line and the status says so. Drag over some text: the copy holds no numbers. Press `L` again to hide them. A code file opens with the numbers on.

### 12.3 Outline and heading jumps

Press `O`: a box lists every heading in this file, indented by level, with the section you are reading preselected. Move with `j`/`k` (the list scrolls when it is taller than the window), press Enter to jump, or `Esc` to close. `]` jumps to the next heading, `[` to the previous one.

### 12.4 No-wrap mode and sideways scrolling

Press `w`: the status bar shows `NOWRAP`. The code block and table below keep their natural width instead of wrapping; a `›` in the right margin says there is more to the right. Press `l` (or the right arrow) to scroll the topmost wide block on screen sideways; a `‹` appears on the left. `h` scrolls back. Each block keeps its own offset, so scrolling one does not move the other: scroll the code block, then put the table at the top of the screen and scroll it. A horizontal wheel (or trackpad swipe) scrolls the block under the pointer. Press `w` again to return to wrapping.

```text
0123456789 column ruler 0123456789 0123456789 0123456789 0123456789 0123456789 0123456789 0123456789 0123456789 END
```

| id | description | owner | status | notes |
|---|---|---|---|---|
| 1 | a table wider than most panes, so no-wrap mode has something to scroll | someone@example.com | in progress | the last column is only visible after scrolling right |

### 12.5 Follow a link

Press `f`: the links on screen get numbers drawn over their first characters, and the status bar asks for one. Here is [an in-page link to the outline section](#123-outline-and-heading-jumps) and [an external link](https://example.com/scribe). Type the number of the in-page link: the view jumps to section 12.3. Press `f` again and type the external link's number: it opens in your browser. With more than nine links on screen the numbers have two digits (`01`, `02`, ...), so every number is complete without Enter. `Esc` cancels. With no links on screen, `f` says `no links on screen`. Local files open only when they are documents or images that really exist as regular files: [a missing file](no-such-file-here.md) says `not opened (target does not exist)`, and [a web page](page.html) is refused because web pages can run scripts (SVG and CSV likewise).

### 12.6 Remembered position

Scroll to this section and quit with `q`. Run `scribe tests/visual-check.md` again: it opens here, and the status bar says `back at line N, where you left off`. The position is exact: scroll so that a middle line of a long code block is at the top, quit, reopen, and that same code line is at the top; inside a long paragraph the same row is. `scribe --no-restore tests/visual-check.md` opens at the top and does not save its position. Positions are stored in `~/.local/state/scribe/positions.json` (or under `$XDG_STATE_HOME`).

### 12.7 Edit this file (`e`)

Scroll so that a line in the middle of the TypeScript block in section 6 is the top line on screen, then press `e`. scribe hands the terminal to `$VISUAL`, or `$EDITOR`, or `vi`, opened on exactly that code line of this file. Inside a code block the line is exact; in a paragraph it is the paragraph's first line. Clicking a line first makes `e` open at that line instead, as long as it is still on screen. In the editor, change a word in this paragraph and save and quit. scribe comes back at the same place with the change rendered and `edited` in the status bar. Quit without saving and it says `no changes`. Diagrams come back as images. Try `EDITOR=nosuchcmd scribe tests/visual-check.md` and press `e`: you get `editor not found: "nosuchcmd"` and the viewer keeps working. VS Code, Sublime, Zed and helix get `FILE:LINE` (with `--wait` where needed), everything else gets `+LINE FILE`.
