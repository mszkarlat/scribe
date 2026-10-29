// The reading anchor: what is at the top of the screen, precisely enough to put the same content
// back at the top after a re-layout (resize, file change, `w`, a diagram arriving, the highlight
// pass) and across runs (the remembered position).
//
// - Code: the exact source line, plus the row within that line's soft-wrap continuation rows.
// - Any other block: the block's first source line plus the row offset inside the block. When the
//   block's height changed (a resize re-wraps a paragraph), the offset is scaled proportionally
//   and clamped to the new height.
use crate::layout::{Line, LineKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Anchor {
    /// Exact source line (1-based) of the first row at or below the top that has one.
    pub line: usize,
    /// Offset of that row inside its group: the block's rows, or one code line's wrapped rows.
    pub row: usize,
    /// How many rows the group had.
    pub rows: usize,
    /// Rows without a source (blank separators) between the top and that row.
    pub lead: usize,
}

/// The exact source line of every row, in one pass: code rows count logical code lines within
/// their block (soft-wrap continuations count as their line), the top border maps to the opening
/// fence and the bottom border to the closing one, and every other row to its block's first line.
/// None for rows with no source (blank separators, the footnote rule).
pub fn exact_lines(lines: &[Line]) -> Vec<Option<usize>> {
    let mut out = vec![None; lines.len()];
    let mut i = 0;
    while i < lines.len() {
        let block = lines[i].block;
        let mut last = i;
        while last + 1 < lines.len() && lines[last + 1].block == block {
            last += 1;
        }
        for k in i..=last {
            let Some(source) = lines[k].source else {
                continue;
            };
            if lines[k].kind != LineKind::Code {
                out[k] = Some(source.start);
                continue;
            }
            // A code block: count its logical lines once, then number the rows.
            let total = (i..=last)
                .filter(|&q| lines[q].code.is_some_and(|c| !c.cont))
                .count();
            let (start, end) = (source.start, source.end);
            let offset = if (end - start + 1) as isize - total as isize >= 1 {
                1
            } else {
                0
            };
            let mut before = 0;
            for q in i..=last {
                let row = &lines[q];
                if row.source.is_none() {
                    continue;
                }
                if row.code.is_some_and(|c| !c.cont) {
                    before += 1;
                }
                out[q] = Some(match row.code {
                    Some(_) => end.min(start + offset + before.max(1) - 1),
                    None if q == i => start,
                    None => end,
                });
            }
            break;
        }
        i = last + 1;
    }
    out
}

/// Rows [first, last] of the group row `i` belongs to (see `Anchor::row`).
fn group_of(lines: &[Line], i: usize) -> (usize, usize) {
    let l = &lines[i];
    let (mut first, mut last) = (i, i);
    if l.kind == LineKind::Code {
        // A frame border is a group of its own.
        if l.code.is_none() {
            return (i, i);
        }
        while first > 0
            && lines[first].code.is_some_and(|c| c.cont)
            && lines[first - 1].block == l.block
        {
            first -= 1;
        }
        while last + 1 < lines.len()
            && lines[last + 1].block == l.block
            && lines[last + 1].code.is_some_and(|c| c.cont)
        {
            last += 1;
        }
        return (first, last);
    }
    while first > 0 && lines[first - 1].block == l.block {
        first -= 1;
    }
    while last + 1 < lines.len() && lines[last + 1].block == l.block {
        last += 1;
    }
    (first, last)
}

/// The anchor for a screen whose top row is `top`; None when no row from there on has a source.
pub fn anchor_at(lines: &[Line], top: usize) -> Option<Anchor> {
    let exact = exact_lines(lines);
    for (i, found) in exact.iter().enumerate().skip(top) {
        let Some(line) = *found else { continue };
        let (first, last) = group_of(lines, i);
        return Some(Anchor {
            line,
            row: i - first,
            rows: last - first + 1,
            lead: i - top,
        });
    }
    None
}

/// The top row that puts `a` back at the top of `lines` (not clamped to the last screen; the
/// caller does that). Falls back to the first row at or after the anchored line when that exact
/// line is gone, and to the last row when the anchor is past the end.
pub fn top_for(lines: &[Line], a: &Anchor) -> usize {
    let exact = exact_lines(lines);
    if let Some(at) = exact.iter().position(|e| *e == Some(a.line)) {
        let (first, last) = group_of(lines, at);
        let rows = last - first + 1;
        let offset = if rows == a.rows {
            a.row
        } else {
            ((a.row * rows) as f64 / a.rows.max(1) as f64).round() as usize
        };
        return (first + offset.min(rows - 1)).saturating_sub(a.lead);
    }
    for (i, e) in exact.iter().enumerate() {
        let Some(e) = *e else { continue };
        let Some(source) = lines[i].source else {
            continue;
        };
        let inside =
            lines[i].kind != LineKind::Code && source.start <= a.line && a.line <= source.end;
        if e >= a.line || inside {
            return i;
        }
    }
    lines.len().saturating_sub(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::parse_markdown;
    use crate::layout::{LayoutOptions, layout};

    fn lines(source: &str, width: usize) -> Vec<Line> {
        layout(&parse_markdown(source), &LayoutOptions::new(width))
    }

    #[test]
    fn code_rows_map_to_their_exact_source_lines() {
        let ls = lines("# T\n\n```\none\ntwo\n```\n", 40);
        let exact = exact_lines(&ls);
        let code_rows: Vec<Option<usize>> = ls
            .iter()
            .zip(&exact)
            .filter(|(l, _)| l.kind == LineKind::Code)
            .map(|(_, e)| *e)
            .collect();
        // Opening fence, one, two, closing fence.
        assert_eq!(code_rows, [Some(3), Some(4), Some(5), Some(6)]);
    }

    #[test]
    fn a_resize_keeps_the_same_paragraph_at_the_top() {
        let para = "word ".repeat(60);
        let source = format!("# T\n\n{para}\n\nsecond paragraph\n");
        let wide = lines(&source, 80);
        let top = wide
            .iter()
            .position(|l| l.source.is_some_and(|s| s.start == 3))
            .unwrap()
            + 1;
        let anchor = anchor_at(&wide, top).unwrap();
        let narrow = lines(&source, 40);
        let new_top = top_for(&narrow, &anchor);
        assert_eq!(narrow[new_top].source.map(|s| s.start), Some(3));
        assert!(
            new_top
                > narrow
                    .iter()
                    .position(|l| l.source.is_some_and(|s| s.start == 3))
                    .unwrap()
        );
    }
}
