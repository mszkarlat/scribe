// The explorer's mode bar in a git folder: which of its three views is on (every file, `c`'s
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

/// Each view's key is its label's first letter (`a`, `c`, `d`).
const LABELS: [Label; 3] = [
    (View::All, "All "),
    (View::Changed, "Changed "),
    (View::Diff, "Diff "),
];

fn cells(labels: &[Label]) -> usize {
    labels.iter().map(|(_, text)| text_width(text)).sum()
}

/// The labels that fit in `width`: all three, else only the view that is on.
fn labels(view: View, width: usize) -> Vec<Label> {
    if cells(&LABELS) <= width {
        return LABELS.to_vec();
    }
    LABELS.into_iter().filter(|(v, _)| *v == view).collect()
}

/// The bar, exactly `width` cells. `keys`: `a`, `c` and `d` still mean these views (not
/// remapped), so a view that is off has its first letter, its key, in bold.
/// `tint`: the sidebar's background; the view that is on keeps the document's, as an active tab.
pub fn bar(view: View, width: usize, keys: bool, tint: Option<&Style>) -> Vec<Segment> {
    let surface = tint.cloned().unwrap_or(Style::PLAIN);
    let off = theme::EXPLORER_MODE.merge(&surface);
    let key = theme::EXPLORER_MODE_KEY.merge(&surface);
    let mut row = Vec::new();
    for (v, text) in labels(view, width) {
        if v == view {
            row.push(seg(text, &theme::EXPLORER_MODE_ON));
            continue;
        }
        if !keys {
            row.push(seg(text, &off));
            continue;
        }
        // The labels are ASCII: the first byte is the first letter.
        let (initial, rest) = text.split_at(1);
        row.push(seg(initial, &key));
        row.push(seg(rest, &off));
    }
    let pad = width.saturating_sub(segments_width(&row));
    row.push(seg(" ".repeat(pad), &surface));
    row
}

/// The view whose label is at column `col` of the bar; None past the labels.
pub fn view_at(col: usize, view: View, width: usize) -> Option<View> {
    let mut start = 0;
    for (v, text) in labels(view, width) {
        let end = start + text_width(text);
        if (start..end).contains(&col) {
            return Some(v);
        }
        start = end;
    }
    None
}

/// The status bar's tag: empty with every file listed; `span` names the picked commits
/// (`commits::Span::label`).
pub fn tag(view: View, span: Option<&str>) -> String {
    let name = match view {
        View::All => return String::new(),
        View::Changed => "CHANGED",
        View::Diff => "DIFF",
    };
    match span {
        Some(span) => format!(" {name} {span} "),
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
    fn the_bar_drops_the_views_that_are_off_and_fills_the_width() {
        assert_eq!(text(View::Diff, 20, true), "All Changed Diff    ");
        assert_eq!(text(View::Diff, 17, false), "All Changed Diff ");
        assert_eq!(text(View::Changed, 16, true), "Changed         ");
    }

    #[test]
    fn only_the_view_that_is_on_keeps_the_document_background() {
        let tint = Style {
            bg_sgr: Some("48;2;1;2;3".into()),
            ..Style::PLAIN
        };
        let row = bar(View::Changed, 26, false, Some(&tint));
        assert_eq!(row[0].style.bg_sgr, tint.bg_sgr);
        assert_eq!(row[1].style, theme::EXPLORER_MODE_ON);
        assert_eq!(row[2].style.bg_sgr, tint.bg_sgr);
        assert_eq!(row[3].style, tint);
    }

    #[test]
    fn a_view_that_is_off_has_its_key_in_bold_unless_remapped() {
        let row = bar(View::Changed, 26, true, None);
        let drawn: Vec<(&str, bool, bool)> = row
            .iter()
            .map(|s| (s.text.as_str(), s.style.bold, s.style.dim))
            .collect();
        assert_eq!(drawn[0], ("A", true, false));
        assert_eq!(drawn[1], ("ll ", false, true));
        assert_eq!(drawn[2].0, "Changed ");
        assert_eq!(drawn[3], ("D", true, false));
        assert_eq!(drawn[4], ("iff ", false, true));
        let remapped = bar(View::Changed, 26, false, None);
        assert_eq!(remapped[0].text, "All ");
        assert!(!remapped[0].style.bold);
    }

    #[test]
    fn a_column_names_the_label_drawn_there() {
        assert_eq!(view_at(0, View::All, 26), Some(View::All));
        assert_eq!(view_at(3, View::All, 26), Some(View::All));
        assert_eq!(view_at(4, View::All, 26), Some(View::Changed));
        assert_eq!(view_at(11, View::All, 26), Some(View::Changed));
        assert_eq!(view_at(12, View::All, 26), Some(View::Diff));
        assert_eq!(view_at(17, View::All, 30), None);
        // Only the view that is on is drawn: nothing else can be clicked.
        assert_eq!(view_at(0, View::Diff, 16), Some(View::Diff));
        assert_eq!(view_at(5, View::Diff, 16), None);
    }

    #[test]
    fn the_tag_names_the_view_and_the_picked_commit() {
        assert_eq!(tag(View::All, Some("a1b2c3d")), "");
        assert_eq!(tag(View::Changed, None), " CHANGED ");
        assert_eq!(tag(View::Diff, None), " DIFF ");
        assert_eq!(
            tag(View::Diff, Some("a1b2c3d to work tree")),
            " DIFF a1b2c3d to work tree "
        );
    }
}
