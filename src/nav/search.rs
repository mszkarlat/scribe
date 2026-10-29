// Case-insensitive substring search over the visible text of the laid-out lines.
use crate::layout::{Line, LineKind};
use crate::style::cells::to_cells;

/// One occurrence: the line and its cell range [start, end).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Match {
    pub line: usize,
    pub start: usize,
    pub end: usize,
}

const PLACEHOLDER: char = '\u{10EEEE}';

/// Kitty image placeholder rows have no readable text: never searched, copied or highlighted.
pub fn is_placeholder_row(line: &Line) -> bool {
    line.kind == LineKind::Diagram && line.segs.iter().any(|s| s.text.contains(PLACEHOLDER))
}

/// One character lower-cased, kept as is when lower-casing would change the character count, so
/// positions still line up with the original.
fn fold(c: char) -> char {
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(l), None) => l,
        _ => c,
    }
}

/// Every non-overlapping occurrence of `query`, as cell ranges, in document order.
pub fn find_matches(lines: &[Line], query: &str) -> Vec<Match> {
    if query.is_empty() {
        return Vec::new();
    }
    let needle: Vec<char> = query.chars().map(fold).collect();
    let mut out = Vec::new();
    for (li, line) in lines.iter().enumerate() {
        if line.segs.is_empty() || is_placeholder_row(line) {
            continue;
        }
        // The line's characters, each with the cell range of the grapheme it belongs to.
        let mut hay: Vec<char> = Vec::new();
        let mut cols: Vec<(usize, usize)> = Vec::new();
        for (col, cell) in to_cells(&line.segs).iter().enumerate() {
            if cell.w == 0 {
                continue;
            }
            for c in cell.g.chars() {
                hay.push(fold(c));
                cols.push((col, col + usize::from(cell.w)));
            }
        }
        let mut from = 0;
        while from + needle.len() <= hay.len() {
            match (from..=hay.len() - needle.len())
                .find(|&i| hay[i..i + needle.len()] == needle[..])
            {
                Some(i) => {
                    out.push(Match {
                        line: li,
                        start: cols[i].0,
                        end: cols[i + needle.len() - 1].1,
                    });
                    from = i + needle.len();
                }
                None => break,
            }
        }
    }
    out
}

/// The index of the first match at or after line `top`, wrapping to 0; None when there are none.
pub fn first_from(matches: &[Match], top: usize) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    Some(matches.iter().position(|m| m.line >= top).unwrap_or(0))
}

/// "3/17", or a message for no matches.
pub fn match_status(query: &str, count: usize, current: usize) -> String {
    if count == 0 {
        return format!("no matches for \"{query}\"");
    }
    format!("{}/{count}", current + 1)
}
