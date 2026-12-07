// The finder's modal (`o` / `p`, `l`, `b`): where it sits over the body, how it is split between
// the list and the preview, and its frame drawn round the two. Pure: sizes and rows in, framed
// rows out; laying them over the body is the viewer's.
use crate::style::text::{Segment, Style, pad_right, seg, truncate_segments};
use crate::style::theme;

/// Cells left clear on each side of the box, and rows above and below it.
const MARGIN_COLS: usize = 2;
const MARGIN_ROWS: usize = 1;
/// The margin is kept only while the box is at least this big; below, the box fills the body.
const MIN_WIDTH: usize = 40;
const MIN_HEIGHT: usize = 10;
/// The preview goes beside the list from a box this wide, under it from a box this tall.
const SIDE_FROM_WIDTH: usize = 120;
const STACKED_FROM_HEIGHT: usize = 24;
/// The list's share of the room left after the divider, in percent.
const LIST_SHARE: usize = 40;

/// How the box's inside is shared. Sizes are inside the frame, the divider's cell or row not
/// counted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Split {
    /// List and preview side by side: their widths, a `│` divider between.
    Side { list: usize, preview: usize },
    /// The list over the preview: their heights, a `─` divider between.
    Stacked { list: usize, preview: usize },
    /// The list alone: no preview asked for, or no room for one.
    ListOnly,
}

/// The box over the body: its first cell and row, its outer size (the frame included), and its
/// split.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Geometry {
    pub left: usize,
    pub top: usize,
    pub width: usize,
    pub height: usize,
    pub split: Split,
}

impl Geometry {
    /// The list's pane inside the frame: cells across, rows down.
    pub fn list_size(&self) -> (usize, usize) {
        let (inner_w, inner_h) = (self.width - 2, self.height - 2);
        match self.split {
            Split::Side { list, .. } => (list, inner_h),
            Split::Stacked { list, .. } => (inner_w, list),
            Split::ListOnly => (inner_w, inner_h),
        }
    }

    /// The preview's pane inside the frame, cells across and rows down; None for a list alone.
    pub fn preview_size(&self) -> Option<(usize, usize)> {
        let (inner_w, inner_h) = (self.width - 2, self.height - 2);
        match self.split {
            Split::Side { preview, .. } => Some((preview, inner_h)),
            Split::Stacked { preview, .. } => Some((inner_w, preview)),
            Split::ListOnly => None,
        }
    }

    /// The row of the list's pane (0-based, its prompt row first) under the body cell at `col`,
    /// `row` (0-based); None outside the pane. Every split puts the list just inside the frame's
    /// top-left corner.
    pub fn list_row(&self, col: usize, row: usize) -> Option<usize> {
        let (width, height) = self.list_size();
        let (left, top) = (self.left + 1, self.top + 1);
        let inside = (left..left + width).contains(&col) && (top..top + height).contains(&row);
        if !inside {
            return None;
        }
        Some(row - top)
    }

    /// Whether the body cell at `col`, `row` (0-based) lies in the preview's pane.
    pub fn in_preview(&self, col: usize, row: usize) -> bool {
        let Some((width, height)) = self.preview_size() else {
            return false;
        };
        // Past the frame's left edge and top, and past the list and the divider.
        let (left, top) = match self.split {
            Split::Side { list, .. } => (self.left + 1 + list + 1, self.top + 1),
            Split::Stacked { list, .. } => (self.left + 1, self.top + 1 + list + 1),
            Split::ListOnly => return false,
        };
        (left..left + width).contains(&col) && (top..top + height).contains(&row)
    }
}

/// The box for a body of `cols` × `height` cells. `preview` is false for the boxes that have
/// none (folders, commits). None when there is no room for a frame around one row.
pub fn finder_geometry(cols: usize, height: usize, preview: bool) -> Option<Geometry> {
    if cols < 4 || height < 3 {
        return None;
    }
    let width = with_margin(cols, MARGIN_COLS, MIN_WIDTH);
    let box_height = with_margin(height, MARGIN_ROWS, MIN_HEIGHT);
    let split = if preview {
        split_for(width, box_height)
    } else {
        Split::ListOnly
    };
    Some(Geometry {
        left: (cols - width) / 2,
        top: (height - box_height) / 2,
        width,
        height: box_height,
        split,
    })
}

/// `size` less a margin on both ends, unless that leaves less than `min`.
fn with_margin(size: usize, margin: usize, min: usize) -> usize {
    let inside = size.saturating_sub(2 * margin);
    if inside < min {
        return size;
    }
    inside
}

/// Side by side when the box is wide enough, stacked when it is tall enough, else the list alone.
fn split_for(width: usize, height: usize) -> Split {
    if width >= SIDE_FROM_WIDTH {
        let (list, preview) = share(width - 2);
        return Split::Side { list, preview };
    }
    if height >= STACKED_FROM_HEIGHT {
        let (list, preview) = share(height - 2);
        return Split::Stacked { list, preview };
    }
    Split::ListOnly
}

/// `inner` cells (or rows) less the divider, shared between the list and the preview.
fn share(inner: usize) -> (usize, usize) {
    let room = inner - 1;
    let list = room * LIST_SHARE / 100;
    (list, room - list)
}

/// The whole box, `height` rows of `width` cells: the frame (blue), `list` in its pane and
/// `preview` in its own, the divider between them. Rows past a pane's height are left out, a
/// pane's missing rows are blank, and a row too wide for its pane is cut.
pub fn draw_panes(
    geometry: &Geometry,
    list: &[Vec<Segment>],
    preview: &[Vec<Segment>],
) -> Vec<Vec<Segment>> {
    let border = &theme::FINDER_BORDER;
    let inner_w = geometry.width - 2;
    let inner_h = geometry.height - 2;
    let (list_w, list_h) = geometry.list_size();
    let mut rows = Vec::with_capacity(geometry.height);
    match geometry.split {
        Split::Side {
            list: lw,
            preview: pw,
        } => {
            rows.push(vec![seg(
                format!("╭{}┬{}╮", "─".repeat(lw), "─".repeat(pw)),
                border,
            )]);
            for r in 0..inner_h {
                let mut line = vec![seg("│", border)];
                line.extend(pane_row(list.get(r), lw));
                line.push(seg("│", border));
                line.extend(pane_row(preview.get(r), pw));
                line.push(seg("│", border));
                rows.push(line);
            }
            rows.push(vec![seg(
                format!("╰{}┴{}╯", "─".repeat(lw), "─".repeat(pw)),
                border,
            )]);
        }
        Split::Stacked {
            list: lh,
            preview: ph,
        } => {
            rows.push(vec![seg(format!("╭{}╮", "─".repeat(inner_w)), border)]);
            rows.extend((0..lh).map(|r| framed(list.get(r), inner_w)));
            rows.push(vec![seg(format!("├{}┤", "─".repeat(inner_w)), border)]);
            rows.extend((0..ph).map(|r| framed(preview.get(r), inner_w)));
            rows.push(vec![seg(format!("╰{}╯", "─".repeat(inner_w)), border)]);
        }
        Split::ListOnly => {
            rows.push(vec![seg(format!("╭{}╮", "─".repeat(list_w)), border)]);
            rows.extend((0..list_h).map(|r| framed(list.get(r), list_w)));
            rows.push(vec![seg(format!("╰{}╯", "─".repeat(list_w)), border)]);
        }
    }
    rows
}

/// One pane's row between two frame edges.
fn framed(row: Option<&Vec<Segment>>, width: usize) -> Vec<Segment> {
    let border = &theme::FINDER_BORDER;
    let mut line = vec![seg("│", border)];
    line.extend(pane_row(row, width));
    line.push(seg("│", border));
    line
}

/// A pane's row exactly `width` cells: cut if wider, padded with plain cells if narrower, blank
/// if missing.
fn pane_row(row: Option<&Vec<Segment>>, width: usize) -> Vec<Segment> {
    let segs = match row {
        Some(segs) => truncate_segments(segs, width),
        None => Vec::new(),
    };
    pad_right(segs, width, &Style::PLAIN)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn geometry(cols: usize, height: usize, preview: bool) -> Geometry {
        finder_geometry(cols, height, preview).expect("room for a box")
    }

    #[test]
    fn a_wide_body_puts_the_preview_beside_the_list() {
        let g = geometry(200, 50, true);
        assert_eq!((g.left, g.top, g.width, g.height), (2, 1, 196, 48));
        // 194 inside, 1 for the divider: 40% of 193 is 77.
        assert_eq!(
            g.split,
            Split::Side {
                list: 77,
                preview: 116
            }
        );
    }

    #[test]
    fn side_by_side_starts_at_a_box_of_120_columns() {
        assert!(matches!(geometry(124, 30, true).split, Split::Side { .. }));
        assert!(matches!(
            geometry(123, 30, true).split,
            Split::Stacked { .. }
        ));
    }

    #[test]
    fn a_narrow_tall_body_stacks_the_preview_under_the_list() {
        let g = geometry(100, 40, true);
        assert_eq!((g.width, g.height), (96, 38));
        // 36 rows inside, 1 for the divider: 40% of 35 is 14.
        assert_eq!(
            g.split,
            Split::Stacked {
                list: 14,
                preview: 21
            }
        );
    }

    #[test]
    fn stacking_starts_at_a_box_of_24_rows() {
        assert!(matches!(
            geometry(100, 26, true).split,
            Split::Stacked { .. }
        ));
        assert_eq!(geometry(100, 25, true).split, Split::ListOnly);
    }

    #[test]
    fn a_standard_terminal_has_no_room_for_a_preview() {
        // 80 × 24 leaves a body of 23 rows under the status bar.
        let g = geometry(80, 23, true);
        assert_eq!((g.left, g.top, g.width, g.height), (2, 1, 76, 21));
        assert_eq!(g.split, Split::ListOnly);
    }

    #[test]
    fn a_box_without_a_preview_is_list_only_however_large() {
        assert_eq!(geometry(200, 50, false).split, Split::ListOnly);
    }

    #[test]
    fn a_small_body_drops_the_margin_and_fills_it() {
        let g = geometry(43, 11, true);
        assert_eq!((g.left, g.top, g.width, g.height), (0, 0, 43, 11));
        let g = geometry(44, 12, true);
        assert_eq!((g.left, g.top, g.width, g.height), (2, 1, 40, 10));
    }

    #[test]
    fn no_box_without_room_for_a_framed_row() {
        assert_eq!(finder_geometry(3, 20, true), None);
        assert_eq!(finder_geometry(80, 2, true), None);
        assert!(finder_geometry(4, 3, true).is_some());
    }

    fn text(row: &[Segment]) -> String {
        row.iter().map(|s| s.text.as_str()).collect()
    }

    fn rows(texts: &[&str]) -> Vec<Vec<Segment>> {
        texts.iter().map(|t| vec![seg(*t, &Style::PLAIN)]).collect()
    }

    fn boxed(split: Split, width: usize, height: usize) -> Geometry {
        Geometry {
            left: 0,
            top: 0,
            width,
            height,
            split,
        }
    }

    #[test]
    fn the_preview_pane_starts_past_the_list_and_the_divider() {
        // 12 × 6: frame, 4 list cells, divider, 5 preview cells, frame.
        let side = boxed(
            Split::Side {
                list: 4,
                preview: 5,
            },
            12,
            6,
        );
        assert!(side.in_preview(6, 1) && side.in_preview(10, 4));
        assert!(!side.in_preview(5, 1), "the divider");
        assert!(!side.in_preview(11, 1), "the right edge");
        assert!(
            !side.in_preview(6, 0) && !side.in_preview(6, 5),
            "the frame"
        );
        // 10 × 9: frame, 3 list rows, divider, 3 preview rows, frame.
        let stacked = boxed(
            Split::Stacked {
                list: 3,
                preview: 3,
            },
            10,
            9,
        );
        assert!(stacked.in_preview(1, 5) && stacked.in_preview(8, 7));
        assert!(!stacked.in_preview(1, 4), "the divider");
        assert!(!stacked.in_preview(1, 3), "the list");
        assert!(!boxed(Split::ListOnly, 10, 9).in_preview(1, 5));
    }

    #[test]
    fn the_list_pane_is_found_inside_the_frame_before_the_divider() {
        // 12 × 6 at (2, 1): frame, 4 list cells, divider, 5 preview cells, frame.
        let mut side = boxed(
            Split::Side {
                list: 4,
                preview: 5,
            },
            12,
            6,
        );
        side.left = 2;
        side.top = 1;
        assert_eq!(side.list_row(3, 2), Some(0), "the prompt row");
        assert_eq!(side.list_row(6, 5), Some(3));
        assert_eq!(side.list_row(7, 2), None, "the divider");
        assert_eq!(side.list_row(2, 2), None, "the left edge");
        assert_eq!(side.list_row(3, 1), None, "the top edge");
        assert_eq!(side.list_row(3, 6), None, "the bottom edge");
        // 10 × 9: frame, 3 list rows, divider, 3 preview rows, frame.
        let stacked = boxed(
            Split::Stacked {
                list: 3,
                preview: 3,
            },
            10,
            9,
        );
        assert_eq!(stacked.list_row(8, 3), Some(2));
        assert_eq!(stacked.list_row(1, 4), None, "the divider");
        assert_eq!(boxed(Split::ListOnly, 10, 9).list_row(1, 7), Some(6));
    }

    #[test]
    fn each_split_gives_the_list_and_the_preview_their_panes() {
        let side = boxed(
            Split::Side {
                list: 4,
                preview: 5,
            },
            12,
            6,
        );
        assert_eq!(side.list_size(), (4, 4));
        let stacked = boxed(
            Split::Stacked {
                list: 2,
                preview: 3,
            },
            10,
            8,
        );
        assert_eq!(stacked.list_size(), (8, 2));
        assert_eq!(stacked.preview_size(), Some((8, 3)));
        assert_eq!(side.preview_size(), Some((5, 4)));
        let alone = boxed(Split::ListOnly, 10, 5);
        assert_eq!(alone.list_size(), (8, 3));
        assert_eq!(alone.preview_size(), None);
    }

    #[test]
    fn side_by_side_draws_a_divider_through_the_box() {
        let g = boxed(
            Split::Side {
                list: 4,
                preview: 5,
            },
            12,
            5,
        );
        let drawn = draw_panes(&g, &rows(&["ab", "toolong"]), &rows(&["x"]));
        let texts: Vec<String> = drawn.iter().map(|r| text(r)).collect();
        assert_eq!(
            texts,
            [
                "╭────┬─────╮",
                "│ab  │x    │",
                "│tool│     │",
                "│    │     │",
                "╰────┴─────╯",
            ]
        );
    }

    #[test]
    fn stacked_draws_the_list_over_the_preview() {
        let g = boxed(
            Split::Stacked {
                list: 1,
                preview: 2,
            },
            6,
            6,
        );
        let drawn = draw_panes(&g, &rows(&["ab", "dropped"]), &rows(&["x", "y", "z"]));
        let texts: Vec<String> = drawn.iter().map(|r| text(r)).collect();
        assert_eq!(
            texts,
            ["╭────╮", "│ab  │", "├────┤", "│x   │", "│y   │", "╰────╯"]
        );
    }

    #[test]
    fn list_only_ignores_any_preview() {
        let g = boxed(Split::ListOnly, 6, 3);
        let drawn = draw_panes(&g, &rows(&["ab"]), &rows(&["x"]));
        let texts: Vec<String> = drawn.iter().map(|r| text(r)).collect();
        assert_eq!(texts, ["╭────╮", "│ab  │", "╰────╯"]);
    }

    #[test]
    fn the_frame_is_blue_and_the_panes_keep_their_own_style() {
        let g = boxed(
            Split::Side {
                list: 2,
                preview: 2,
            },
            7,
            3,
        );
        let drawn = draw_panes(&g, &rows(&["ab"]), &[]);
        assert!(drawn[0].iter().all(|s| s.style == theme::FINDER_BORDER));
        let edges: Vec<&Segment> = drawn[1].iter().filter(|s| s.text == "│").collect();
        assert_eq!(edges.len(), 3);
        assert!(edges.iter().all(|s| s.style == theme::FINDER_BORDER));
        assert!(
            drawn[1]
                .iter()
                .any(|s| s.text == "ab" && s.style == Style::PLAIN)
        );
    }
}
