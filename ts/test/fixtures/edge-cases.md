---
title: Edge cases
tags: [scribe, test]
---

# Edge cases

A paragraph with *emphasis*, **strong**, ~~struck~~, `inline code`, a [link](https://example.com/path?q=1), an autolink <https://example.com>, and a footnote[^1]. Then a very long word: Pneumonoultramicroscopicsilicovolcanoconiosis_and_then_some_more_characters_to_push_it_past_forty.

Line one with a hard break  
line two after the break.

## Lists

- top level
  - nested level two
    - nested level three with enough text to wrap around the pane width at forty columns
  - back to two
- [ ] an open task
- [x] a finished task
1. ordered one
2. ordered two
   with a lazy continuation
10. ordered ten

3) parenthesised start

- loose item one

- loose item two has two paragraphs.

  Second paragraph of item two.

## Quotes and alerts

> A quote with a nested quote:
>
> > nested and *styled*

> [!NOTE]
> This is a note alert.

> [!WARNING]
> This warning has **bold** text and a list:
> - one
> - two

## Tables

| Left | Center | Right |
|:-----|:------:|------:|
| a | b | c |
| longer cell content here | 中文字符 | 👍 emoji |

| A very wide table with many columns | second | third column | fourth | fifth column is here | sixth |
|---|---|---|---|---|---|
| 1 | 2 | 3 | 4 | 5 | 6 |

## Code

```ts
export function greet(name: string): string {
  // a comment
  return `hello ${name}`; // returns a template literal that is quite long and will need to wrap in a narrow pane
}
```

    indented code block
    	with a tab

```
no language
```

```mermaid
stateDiagram-v2
  [*] --> Idle
  Idle --> Running: start
  Running --> [*]
```

## Misc

Term with CJK 日本語のテキストと絵文字 🎉 mixed in, and combining marks: é café.

<div align="center">
  <b>html block</b>
</div>

Inline <span>html</span> too.

![alt text](https://example.com/image.png)

***

Reference [link][ref] and an undefined [missing][nope].

[ref]: https://example.com/ref

[^1]: The footnote text, which is long enough to wrap when the pane is narrow like forty columns.
