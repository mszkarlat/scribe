// The explorer's mode bar in a git folder: which of its three views is on (every file, `D`'s
// changed files, `d`'s diff), drawn on one row that a click can switch, and the status bar's tag.
use crate::style::text::{Segment, Style, seg, segments_width, text_width};
use crate::style::theme;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    All,
    Changed,
    Diff,
}

type Label = (View, &'static str);

const WITH_KEYS: [Label; 3] = [
    (View::All, " All "),
    (View::Changed, " D Changed "),
    (View::Diff, " d Diff "),
];
const PLAIN: [Label; 3] = [
    (View::All, " All "),
    (View::Changed, " Changed "),
    (View::Diff, " Diff "),
];

fn cells(labels: &[Label]) -> usize {
    labels.iter().map(|(_, text)| text_width(text)).sum()
}

/// The labels that fit in `width`: with their keys, else without, else only the view that is on.
fn labels(view: View, width: usize, keys: bool) -> Vec<Label> {
    if keys && cells(&WITH_KEYS) <= width {
        return WITH_KEYS.to_vec();
    }
    if cells(&PLAIN) <= width {
        return PLAIN.to_vec();
    }
    PLAIN.into_iter().filter(|(v, _)| *v == view).collect()
}

/// The bar, exactly `width` cells. `keys`: `d` and `D` still mean these views (not remapped).
/// `tint`: the sidebar's background; the view that is on keeps the document's, as an active tab.
pub fn bar(view: View, width: usize, keys: bool, tint: Option<&Style>) -> Vec<Segment> {
    let surface = tint.cloned().unwrap_or(Style::PLAIN);
    let off = theme::EXPLORER_MODE.merge(&surface);
    let mut row = Vec::new();
    for (v, text) in labels(view, width, keys) {
        let style = if v == view {
            &theme::EXPLORER_MODE_ON
        } else {
            &off
        };
        row.push(seg(text, style));
    }
    let pad = width.saturating_sub(segments_width(&row));
    row.push(seg(" ".repeat(pad), &surface));
    row
}

/// The view whose label is at column `col` of the bar; None past the labels.
pub fn view_at(col: usize, view: View, width: usize, keys: bool) -> Option<View> {
    let mut start = 0;
    for (v, text) in labels(view, width, keys) {
        let end = start + text_width(text);
        if (start..end).contains(&col) {
            return Some(v);
        }
        start = end;
    }
    None
}

/// The status bar's tag: empty with every file listed; `since` is the picked commit's short hash.
pub fn tag(view: View, since: Option<&str>) -> String {
    let name = match view {
        View::All => return String::new(),
        View::Changed => "CHANGED",
        View::Diff => "DIFF",
    };
    match since {
        Some(short) => format!(" {name} since {short} "),
        None => format!(" {name} "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(view: View, width: usize, keys: bool) -> String {
        bar(view, width, keys, None)
            .iter()
            .map(|s| s.text.as_str())
            .collect()
    }

    #[test]
    fn the_bar_drops_its_keys_then_the_views_that_are_off_and_fills_the_width() {
        assert_eq!(text(View::Diff, 26, true), " All  D Changed  d Diff   ");
        assert_eq!(text(View::Diff, 23, true), " All  Changed  Diff    ");
        assert_eq!(text(View::Diff, 26, false), " All  Changed  Diff       ");
        assert_eq!(text(View::Changed, 18, true), " Changed          ");
    }

    #[test]
    fn only_the_view_that_is_on_keeps_the_document_background() {
        let tint = Style {
            bg_sgr: Some("48;2;1;2;3".into()),
            ..Style::PLAIN
        };
        let row = bar(View::Changed, 26, true, Some(&tint));
        assert_eq!(row[0].style.bg_sgr, tint.bg_sgr);
        assert_eq!(row[1].style, theme::EXPLORER_MODE_ON);
        assert_eq!(row[2].style.bg_sgr, tint.bg_sgr);
        assert_eq!(row[3].style, tint);
    }

    #[test]
    fn a_column_names_the_label_drawn_there() {
        assert_eq!(view_at(0, View::All, 24, true), Some(View::All));
        assert_eq!(view_at(4, View::All, 24, true), Some(View::All));
        assert_eq!(view_at(5, View::All, 24, true), Some(View::Changed));
        assert_eq!(view_at(15, View::All, 24, true), Some(View::Changed));
        assert_eq!(view_at(16, View::All, 24, true), Some(View::Diff));
        assert_eq!(view_at(24, View::All, 30, true), None);
        // Only the view that is on is drawn: nothing else can be clicked.
        assert_eq!(view_at(0, View::Diff, 18, true), Some(View::Diff));
        assert_eq!(view_at(7, View::Diff, 18, true), None);
    }

    #[test]
    fn the_tag_names_the_view_and_the_picked_commit() {
        assert_eq!(tag(View::All, Some("a1b2c3d")), "");
        assert_eq!(tag(View::Changed, None), " CHANGED ");
        assert_eq!(tag(View::Diff, None), " DIFF ");
        assert_eq!(tag(View::Diff, Some("a1b2c3d")), " DIFF since a1b2c3d ");
    }
}
