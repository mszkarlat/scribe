---
title: scribe visual check
purpose: one document that exercises every rendering case and every code-review fix
run: scribe spikes/visual-check.md
---

# scribe visual check

Open this file with `scribe spikes/visual-check.md` and scroll through it. Every section says what you should see. Above this heading there should be a dimmed front-matter block with a `yaml front matter` label, and this H1 should be bold, coloured, with a rule under it.

Keys to try while you are here. `Alt-j` (or `Option-j`) must do nothing, not quit. `Esc` quits. Open help with `?`, then press `Ctrl-C`: it must quit, not just close the box. Scroll fast with the mouse wheel: nothing should quit or print garbage. Resize the window: the text re-wraps and the same section stays at the top.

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
  Container_Boundary(app, "scribe (one Node process)") {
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
echo "Appended at $(date +%T)" >> spikes/visual-check.md
```

The status bar shows `updated HH:MM:SS` and your position does not move. Press `F`, append again: the view jumps to the end and stays there. Press `k`: the badge reads `follow paused`. Save the file from an editor that writes via rename (vim, VS Code): same result, no blank screen. Remember to remove the appended lines afterwards, or `git checkout spikes/visual-check.md`.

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
