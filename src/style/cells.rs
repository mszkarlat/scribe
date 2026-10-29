// Cell-accurate edits of a styled line: restyle a cell range, cut one, overwrite cells. Used for
// the selection, search highlights, link hints, match numbers and sideways clipping.
//
// A line becomes one entry per terminal column. A wide character fills its first column; the
// second holds a filler, so column arithmetic stays simple. Each column keeps the style it was
// drawn in, and an optional overlay laid on top of it.
use super::text::{Segment, Style, graphemes, seg};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cell {
    /// The grapheme; "" for the filler half of a wide character.
    pub g: String,
    /// 2 for a wide character's first column, 1 for a normal one, 0 for a filler.
    pub w: u8,
    pub style: Style,
    /// A style laid over `style` (an overlay, a written label).
    pub over: Option<Style>,
}

impl Cell {
    fn shown_style(&self) -> Style {
        match &self.over {
            Some(over) => self.style.merge(over),
            None => self.style.clone(),
        }
    }
}

pub fn to_cells(segs: &[Segment]) -> Vec<Cell> {
    let mut cells: Vec<Cell> = Vec::new();
    for s in segs {
        for (g, w) in graphemes(&s.text) {
            if w == 0 {
                // A zero-width cluster on its own (rare): attach it to the previous cell.
                if let Some(prev) = cells.last_mut() {
                    prev.g.push_str(g);
                }
                continue;
            }
            cells.push(Cell {
                g: g.to_string(),
                w: w as u8,
                style: s.style.clone(),
                over: None,
            });
            for _ in 1..w {
                cells.push(Cell {
                    g: String::new(),
                    w: 0,
                    style: s.style.clone(),
                    over: None,
                });
            }
        }
    }
    cells
}

/// Back to segments, adjacent cells of one look merged.
pub fn to_segments(cells: &[Cell]) -> Vec<Segment> {
    let mut out: Vec<Segment> = Vec::new();
    for c in cells {
        if c.w == 0 {
            continue;
        }
        let style = c.shown_style();
        match out.last_mut() {
            Some(last) if last.style == style => last.text.push_str(&c.g),
            _ => out.push(seg(c.g.clone(), &style)),
        }
    }
    out
}

/// Widen [start, end) so it never splits a wide character.
fn snap(cells: &[Cell], start: usize, end: usize) -> (usize, usize) {
    let mut s = start.min(cells.len());
    let mut e = end.min(cells.len());
    while s > 0 && cells.get(s).is_some_and(|c| c.w == 0) {
        s -= 1;
    }
    while e < cells.len() && cells[e].w == 0 {
        e += 1;
    }
    (s, e)
}

/// Lay `style` over cells [start, end) (in place); a later overlay replaces an earlier one.
pub fn overlay_cells(cells: &mut [Cell], start: usize, end: usize, style: &Style) {
    let (s, e) = snap(cells, start, end);
    for c in &mut cells[s..e.max(s)] {
        c.over = Some(style.clone());
    }
}

/// Overwrite cells from `start` with `text` (narrow characters only) in `style`.
pub fn write_cells(cells: &mut [Cell], start: usize, text: &str, style: &Style) {
    let chars: Vec<char> = text.chars().collect();
    // Clear any wide character the write would split.
    let (s, e) = snap(cells, start, start + chars.len());
    for c in &mut cells[s..e.max(s)] {
        if c.w != 1 {
            c.g = " ".to_string();
            c.w = 1;
        }
    }
    for (i, ch) in chars.into_iter().enumerate() {
        if let Some(c) = cells.get_mut(start + i) {
            c.g = ch.to_string();
            c.w = 1;
            c.over = Some(style.clone());
        }
    }
}

/// Cut cells [start, end). A wide character split by either edge becomes a space in its style, so
/// the result is exactly `end - start` cells wide (or less if the line is shorter).
pub fn slice_cells(cells: &[Cell], start: usize, end: usize) -> Vec<Cell> {
    let e = end.min(cells.len());
    let s = start.min(e);
    let mut out = Vec::with_capacity(e - s);
    for (i, c) in cells.iter().enumerate().take(e).skip(s) {
        let split = (c.w == 0 && i == s) || (c.w == 2 && i + 1 >= e);
        if split {
            out.push(Cell {
                g: " ".to_string(),
                w: 1,
                ..c.clone()
            });
        } else {
            out.push(c.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(cells: &[Cell]) -> String {
        to_segments(cells).iter().map(|s| s.text.as_str()).collect()
    }

    #[test]
    fn wide_characters_take_two_cells_and_slices_never_split_them() {
        let cells = to_cells(&[seg("a日b", &Style::PLAIN)]);
        assert_eq!(cells.len(), 4);
        assert_eq!(text(&slice_cells(&cells, 0, 2)), "a ");
        assert_eq!(text(&slice_cells(&cells, 2, 4)), " b");
    }

    #[test]
    fn overlays_and_writes_style_cells() {
        let mut cells = to_cells(&[seg("hello world", &Style::PLAIN)]);
        let bold = Style {
            bold: true,
            ..Style::PLAIN
        };
        overlay_cells(&mut cells, 6, 11, &bold);
        write_cells(&mut cells, 0, "1", &bold);
        let segs = to_segments(&cells);
        assert_eq!(
            segs.iter()
                .map(|s| (s.text.as_str(), s.style.bold))
                .collect::<Vec<_>>(),
            [("1", true), ("ello ", false), ("world", true)]
        );
    }
}
