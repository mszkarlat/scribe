// One row as drawn: the line with its overlays (search matches, selection, change flash and
// current change), its margin marker, link hint labels, match numbers, and in no-wrap mode its
// sideways clip with ‹ › markers.
use crate::layout::Line;
use crate::style::cells::{Cell, overlay_cells, slice_cells, to_cells, to_segments, write_cells};
use crate::style::text::{Segment, Style};

use super::search::is_placeholder_row;

/// A style over cells [start, end).
#[derive(Clone, Debug)]
pub struct Mark {
    pub start: usize,
    pub end: usize,
    pub style: Style,
}

/// No-wrap mode: the row's block is scrolled `offset` cells; the pane is `cols` wide.
#[derive(Clone, Copy, Debug)]
pub struct HScroll {
    pub offset: usize,
    pub cols: usize,
    pub margin: usize,
}

#[derive(Clone, Debug, Default)]
pub struct RowOptions {
    pub gutter: Option<(&'static str, Style)>,
    /// A background under the whole row, padded out to this many cells: `d`'s row tints.
    pub fill: Option<(Style, usize)>,
    /// Applied in order; a later one replaces an earlier one where they overlap.
    pub marks: Vec<Mark>,
    /// Link hint labels: (start cell, label), in the hint style.
    pub hints: Vec<(usize, String)>,
    pub hint_style: Style,
    /// Match numbers: (start cell, label).
    pub labels: Vec<(usize, String)>,
    pub label_style: Style,
    /// A number inside the selection keeps the selection's look.
    pub label_selected_style: Style,
    pub selected: Option<(usize, usize)>,
    pub hscroll: Option<HScroll>,
    pub scroll_mark_style: Style,
}

/// The width of the scrolling part of a row.
pub fn scroll_width(from: usize, cols: usize, margin: usize) -> usize {
    cols.saturating_sub(margin + from)
}

/// How far a row can scroll: its width past the visible area (0 if it fits).
pub fn row_overflow(line: &Line, cols: usize, margin: usize) -> usize {
    let Some(from) = line.scroll_from else {
        return 0;
    };
    line.width
        .saturating_sub(from + scroll_width(from, cols, margin))
}

pub fn render_row(line: &Line, o: &RowOptions) -> Vec<Segment> {
    let mut cells = to_cells(&line.segs);
    // Image placeholder rows: any overlay would break the colour that carries the image id.
    if !is_placeholder_row(line) {
        for m in &o.marks {
            overlay_cells(&mut cells, m.start, m.end, &m.style);
        }
    }
    if let Some((glyph, style)) = &o.gutter {
        if cells.is_empty() {
            cells.push(Cell {
                g: " ".into(),
                w: 1,
                style: Style::PLAIN,
                over: None,
            });
        }
        write_cells(&mut cells, 0, glyph, style);
    }
    if !is_placeholder_row(line) {
        for (start, label) in &o.hints {
            write_cells(&mut cells, *start, label, &o.hint_style);
        }
        for (start, label) in &o.labels {
            for (k, ch) in label.chars().enumerate() {
                let col = start + k;
                let in_selection = o.selected.is_some_and(|(s, e)| col >= s && col < e);
                let style = if in_selection {
                    &o.label_selected_style
                } else {
                    &o.label_style
                };
                write_cells(&mut cells, col, &ch.to_string(), style);
            }
        }
    }
    let (Some(scroll), Some(from)) = (o.hscroll, line.scroll_from) else {
        return to_segments(&filled(cells, o.fill.as_ref()));
    };
    let avail = scroll_width(from, scroll.cols, scroll.margin);
    let mut out: Vec<Cell> = slice_cells(&cells, 0, from.min(scroll.cols));
    out.extend(slice_cells(
        &cells,
        from + scroll.offset,
        from + scroll.offset + avail,
    ));
    let mark = |g: &str| Cell {
        g: g.to_string(),
        w: 1,
        style: Style::PLAIN,
        over: Some(o.scroll_mark_style.clone()),
    };
    if scroll.offset > 0 && cells.len() > from && scroll.margin >= 1 && out.len() >= scroll.margin {
        out[scroll.margin - 1] = mark("‹");
    }
    if cells.len() > from + scroll.offset + avail && avail > 0 {
        let mut w: usize = out.iter().map(|c| usize::from(c.w)).sum();
        while w < from + avail {
            out.push(Cell {
                g: " ".into(),
                w: 1,
                style: Style::PLAIN,
                over: None,
            });
            w += 1;
        }
        if w < scroll.cols {
            out.push(mark("›"));
        }
    }
    to_segments(&filled(out, o.fill.as_ref()))
}

/// `cells` on the fill's background, padded to its width; unchanged without one. A cell's own
/// background (an overlay's, the gutter's) stays on top.
fn filled(cells: Vec<Cell>, fill: Option<&(Style, usize)>) -> Vec<Cell> {
    let Some((style, width)) = fill else {
        return cells;
    };
    let mut out: Vec<Cell> = cells
        .into_iter()
        .map(|c| Cell {
            style: style.merge(&c.style),
            ..c
        })
        .collect();
    let mut w: usize = out.iter().map(|c| usize::from(c.w)).sum();
    while w < *width {
        out.push(Cell {
            g: " ".into(),
            w: 1,
            style: style.clone(),
            over: None,
        });
        w += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::parse_code;
    use crate::layout::{LayoutOptions, layout};
    use crate::style::text::segments_width;

    #[test]
    fn a_fill_spans_the_row_under_its_overlays_and_gutter() {
        let lines = layout(&parse_code("ab\n", "text"), &LayoutOptions::new(20));
        let line = lines.iter().find(|l| l.width > 0).unwrap();
        let tint = Style {
            bg_sgr: Some("48;2;1;2;3".into()),
            ..Style::PLAIN
        };
        let gutter = Style {
            bg_sgr: Some("48;2;9;9;9".into()),
            ..Style::PLAIN
        };
        let search = Style {
            bg: Some(3),
            ..Style::PLAIN
        };
        let options = RowOptions {
            gutter: Some(("+", gutter.clone())),
            fill: Some((tint.clone(), 10)),
            marks: vec![Mark {
                start: 2,
                end: 3,
                style: search.clone(),
            }],
            ..RowOptions::default()
        };
        let segs = render_row(line, &options);
        assert_eq!(segments_width(&segs), 10);
        assert_eq!(segs[0].text, "+");
        assert_eq!(segs[0].style.bg_sgr, gutter.bg_sgr);
        let a = segs.iter().find(|s| s.text.starts_with('a')).unwrap();
        assert_eq!((a.style.bg, a.style.bg_sgr.clone()), (Some(3), None));
        assert_eq!(segs.last().unwrap().style.bg_sgr, tint.bg_sgr);
    }
}
