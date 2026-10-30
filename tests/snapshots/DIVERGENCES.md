# Where the Rust render differs from the TypeScript one, on purpose

`tests/snapshots.rs` compares every plain render with `tests/snapshots/reference/snapshots.snap` (the TS snapshots, kept from the `archive/ts-reference` tag).
A file in `accepted/` replaces the TS snapshot for that fixture and width; each one is listed here.

## Text-presentation emoji are one cell wide

`edge-cases.md@40`, `edge-cases.md@80`, `readme-example-keys.md@40`, `@80`, `@120`.

TS measures with `string-width`, which counts any character with the Emoji property as two cells,
including ones whose default presentation is text: `▪` (the third-level bullet), `↔`, `©`, `✔`.
Terminals draw those one cell wide (wcwidth), so in TS a table row holding `↔` ends one cell short of
its border, and the text under a `▪` bullet is indented one cell too far. Rust measures with
`unicode-width`, which matches the terminal. Emoji with emoji presentation (`👍`, `❤️` with VS16)
are two cells in both.

## Found by the spec-corpus differential (not fixtures, so no files)

Rendering all 676 CommonMark and GFM spec examples through both binaries at width 80 (2026-10-29)
differs in 4 examples: CommonMark 294 and 307 (the bullet width above), and:

- **GFM 7, a table row with more cells than the header.** The GFM spec ignores the excess cells and
  comrak does; remark keeps them as extra columns.
- **CommonMark 173, an unclosed `<style>` block running to the end of the file.** remark keeps the
  final line ending in the block's value, which TS shows as one trailing blank row; comrak does not.

## Mermaid fences shown as source are not highlighted

`two-face` (bat's grammar collection) has no mermaid grammar; shiki has one. A mermaid fence shown as
its source (piped output, or a type with no text listing) is plain in Rust. Every other fence in the
fixtures (TypeScript, YAML, bash) is highlighted byte for byte as TS does, colours included
(`tests/snapshots.rs`, the colour test).

## Quotes nested deeper than the width

Each quote level takes two columns for its bar. TS kept drawing bars past the width, so a quote
nested deeper than about half the width lost its text to the right edge. Rust stops drawing bars once
fewer than 10 columns would be left, and the text shows (`layout::blockquote`, found by the
invariants test over `visual-check.md`). No fixture snapshot nests that deep.

## Unreferenced footnote definitions

Not a divergence any more: comrak dropped footnote definitions nothing references, which TS lists
last. The parser now keeps them (`leave_footnote_definitions`), as `tests/security.rs` checks.
