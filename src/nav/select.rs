// Mouse selection held in document coordinates (line index, cell column), and its text.
use crate::layout::{Line, LineKind};
use crate::style::cells::{Cell, slice_cells, to_cells};
use crate::style::text::graphemes;

use super::search::is_placeholder_row;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pos {
    pub line: usize,
    pub col: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub anchor: Pos,
    pub head: Pos,
}

/// Start and end of a selection in reading order.
pub fn ordered(sel: &Selection) -> (Pos, Pos) {
    let (a, b) = (sel.anchor, sel.head);
    if (a.line, a.col) <= (b.line, b.col) {
        (a, b)
    } else {
        (b, a)
    }
}

/// The selected cells [start, end) of line `i`, or None. Both end points are inclusive cells.
pub fn line_range(sel: &Selection, i: usize) -> Option<(usize, usize)> {
    let (a, b) = ordered(sel);
    if i < a.line || i > b.line {
        return None;
    }
    let start = if i == a.line { a.col } else { 0 };
    let end = if i == b.line { b.col + 1 } else { usize::MAX };
    (end > start).then_some((start, end))
}

/// The text of cells [start, end), widened outwards so a wide character the range touches is whole.
fn grapheme_text(cells: &[Cell], start: usize, end: usize) -> String {
    let (mut s, mut e) = (start.min(cells.len()), end.min(cells.len()));
    while s > 0 && cells.get(s).is_some_and(|c| c.w == 0) {
        s -= 1;
    }
    while e < cells.len() && cells[e].w == 0 {
        e += 1;
    }
    slice_cells(cells, s, e)
        .iter()
        .filter(|c| c.w > 0)
        .map(|c| c.g.as_str())
        .collect()
}

/// The text of a selection: the left margin and trailing spaces removed. Inside framed blocks only
/// the code is taken (no `│`, `↳` or borders), and a soft-wrapped code line is re-joined, so a
/// selection inside a block pastes as code. Image placeholder rows are skipped.
pub fn selection_text(lines: &[Line], sel: &Selection, margin: usize) -> String {
    let (a, b) = ordered(sel);
    let mut parts: Vec<String> = Vec::new();
    let mut prev_code_block: Option<Option<u32>> = None;
    let last = b.line.min(lines.len().saturating_sub(1));
    for (i, line) in lines.iter().enumerate().take(last + 1).skip(a.line) {
        let Some((r0, r1)) = line_range(sel, i).filter(|_| !is_placeholder_row(line)) else {
            prev_code_block = None;
            continue;
        };
        let framed = matches!(line.kind, LineKind::Code | LineKind::Diagram);
        // Frame border rows.
        if framed && line.code.is_none() {
            prev_code_block = None;
            continue;
        }
        let cells = to_cells(&line.segs);
        if let Some(code) = line.code {
            let (s, e) = (r0.max(code.start), r1.min(code.end));
            let text = if e > s {
                grapheme_text(&cells, s, e)
            } else {
                String::new()
            };
            if code.cont && prev_code_block == Some(line.block) && !parts.is_empty() {
                let last = parts.len() - 1;
                parts[last].push_str(&text);
                continue;
            }
            prev_code_block = Some(line.block);
            parts.push(text);
            continue;
        }
        prev_code_block = None;
        let (s, e) = (r0.max(margin), r1.min(line.width));
        let text = if e > s {
            grapheme_text(&cells, s, e).trim_end().to_string()
        } else {
            String::new()
        };
        parts.push(text);
    }
    parts
        .iter()
        .map(|p| p.trim_end())
        .collect::<Vec<_>>()
        .join("\n")
}

/// "copied 1 character", "copied 42 characters", or "nothing to copy". Characters as a reader
/// counts them: grapheme clusters.
pub fn copied_message(text: &str) -> String {
    match graphemes(text).len() {
        0 => "nothing to copy".to_string(),
        1 => "copied 1 character".to_string(),
        n => format!("copied {n} characters"),
    }
}

fn not_word(g: &str) -> bool {
    let mut chars = g.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else {
        return false;
    };
    c.is_whitespace() || ('\u{2500}'..='\u{257f}').contains(&c) || c == '▌' || c == '↳'
}

/// The word under cell `col`: [start, end) cells, or None on a space or frame character.
pub fn word_at(cells: &[Cell], col: usize) -> Option<(usize, usize)> {
    let mut c = col;
    while c > 0 && cells.get(c).is_some_and(|x| x.w == 0) {
        c -= 1;
    }
    let at = cells.get(c)?;
    if not_word(&at.g) {
        return None;
    }
    let mut s = c;
    while s > 0 {
        let mut p = s - 1;
        while p > 0 && cells[p].w == 0 {
            p -= 1;
        }
        if not_word(&cells[p].g) {
            break;
        }
        s = p;
    }
    let mut e = c + usize::from(at.w);
    while e < cells.len() && cells[e].w > 0 && !not_word(&cells[e].g) {
        e += usize::from(cells[e].w);
    }
    Some((s, e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::parse_markdown;
    use crate::layout::{LayoutOptions, layout};

    #[test]
    fn a_selection_in_a_code_block_copies_code_only() {
        let lines = layout(
            &parse_markdown("```\nlet a = 1;\nlet b = 2;\n```\n"),
            &LayoutOptions::new(40),
        );
        let first = lines.iter().position(|l| l.code.is_some()).unwrap();
        let sel = Selection {
            anchor: Pos {
                line: first,
                col: 0,
            },
            head: Pos {
                line: first + 1,
                col: 39,
            },
        };
        assert_eq!(selection_text(&lines, &sel, 2), "let a = 1;\nlet b = 2;");
    }

    #[test]
    fn words_stop_at_spaces_and_frames() {
        let cells = to_cells(&[crate::style::text::seg(
            "│ hello world │",
            &crate::style::text::Style::PLAIN,
        )]);
        assert_eq!(word_at(&cells, 4), Some((2, 7)));
        assert_eq!(word_at(&cells, 0), None);
        assert_eq!(copied_message("héllo"), "copied 5 characters");
    }
}
