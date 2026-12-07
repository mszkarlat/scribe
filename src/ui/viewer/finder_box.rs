// The finder's modal (`o` / `p`, `l`, `b`): where it sits over the body and how it is split
// between the list and the preview. Pure: sizes in, sizes out; drawing is the viewer's.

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
}
