// Change markers: which rendered rows a set of hunks touches, how to word an update in the status
// bar, and stepping between changes. Pure functions over lines and hunks; the viewer holds the
// state and paints the markers in the first margin cell.
//
// Precision follows the line model (as `e` and the reading anchor do): a code row is matched by
// its exact source line; every other row by its block's whole source range, so a change anywhere
// in a block marks all of its rows.
use std::collections::HashMap;

use crate::layout::{Line, LineKind};

use super::anchor::exact_lines;
use super::diff::Hunk;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkKind {
    /// This row shows added or modified source lines.
    Change,
    /// Lines were deleted just above this row (or a change touched nothing that renders, such as
    /// blank lines, just above it).
    Above,
    /// The same, just below this row (only at the end of the document).
    Below,
    /// `d`: this row shows a line added or modified since HEAD.
    Added,
    /// `d`: this row is a line HEAD has and the file lost.
    Removed,
}

/// The rows of one change: first and last row index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    pub first: usize,
    pub last: usize,
}

impl Target {
    /// `target` grown to cover rows `first..=last`; those rows alone when there is none yet.
    pub fn cover(target: Option<Target>, first: usize, last: usize) -> Target {
        match target {
            Some(t) => Target {
                first: t.first.min(first),
                last: t.last.max(last),
            },
            None => Target { first, last },
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChangeMarks {
    pub rows: HashMap<usize, MarkKind>,
    /// One per distinct place, sorted by first row: what `{` / `}` and jump mode go to.
    pub targets: Vec<Target>,
}

struct Row {
    i: usize,
    s: usize,
    e: usize,
    code: bool,
    block: Option<u32>,
}

pub fn change_marks(lines: &[Line], hunks: &[Hunk]) -> ChangeMarks {
    let mut rows: HashMap<usize, MarkKind> = HashMap::new();
    let exact = exact_lines(lines);
    // Sourced rows sorted by their start line (stable: document order within one start).
    let mut sorted: Vec<Row> = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        let Some(source) = l.source else { continue };
        let code_line = if l.kind == LineKind::Code {
            exact[i]
        } else {
            None
        };
        let (s, e) = match code_line {
            Some(line) => (line, line),
            None => (source.start, source.end),
        };
        sorted.push(Row {
            i,
            s,
            e,
            code: code_line.is_some(),
            block: l.block,
        });
    }
    sorted.sort_by_key(|r| (r.s, r.i));
    let first_at_or_after = |line: usize| sorted.partition_point(|r| r.s < line);
    let mut targets: Vec<Target> = Vec::new();
    let mut mark = |r: &Row, kind: MarkKind, t: &mut Option<Target>| {
        if kind == MarkKind::Change || !rows.contains_key(&r.i) {
            rows.insert(r.i, kind);
        }
        *t = Some(Target::cover(*t, r.i, r.i));
    };
    for h in hunks {
        let mut t: Option<Target> = None;
        if h.new_count > 0 {
            let (a, b) = (h.new_start, h.new_start + h.new_count - 1);
            let k = first_at_or_after(a);
            // A block that starts above the hunk and reaches into it.
            for q in (0..k).rev() {
                if sorted[q].e < a {
                    break;
                }
                mark(&sorted[q], MarkKind::Change, &mut t);
            }
            for row in sorted.iter().skip(k) {
                if row.s > b {
                    break;
                }
                mark(row, MarkKind::Change, &mut t);
            }
        }
        if t.is_none() && !sorted.is_empty() {
            // Nothing rendered from these lines: mark the point where they were (or are).
            let p = h.new_start;
            let k = first_at_or_after(p);
            let before = if k > 0 { sorted.get(k - 1) } else { None };
            match before {
                // Inside a block (a line removed from a paragraph): the block changed.
                Some(before) if !before.code && before.e >= p => {
                    let block = before.block;
                    for q in (0..k).rev() {
                        if sorted[q].block != block {
                            break;
                        }
                        mark(&sorted[q], MarkKind::Change, &mut t);
                    }
                }
                _ if k < sorted.len() => mark(&sorted[k], MarkKind::Above, &mut t),
                _ => {
                    let last = sorted.iter().max_by_key(|r| r.i).expect("not empty");
                    mark(last, MarkKind::Below, &mut t);
                }
            }
        }
        if let Some(t) = t {
            targets.push(t);
        }
    }
    // Two hunks in one block are one place to go to.
    targets.sort_by_key(|t| (t.first, t.last));
    let mut merged: Vec<Target> = Vec::new();
    for t in targets {
        match merged.last_mut() {
            Some(prev) if t.first <= prev.last => prev.last = prev.last.max(t.last),
            _ => merged.push(t),
        }
    }
    ChangeMarks {
        rows,
        targets: merged,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChangeSummary {
    /// New lines added or modified.
    pub changed: usize,
    /// Old lines removed without a replacement.
    pub removed: usize,
}

pub fn summarize(hunks: &[Hunk]) -> ChangeSummary {
    let changed = hunks.iter().map(|h| h.new_count).sum();
    let removed = hunks
        .iter()
        .map(|h| h.old_count.saturating_sub(h.new_count))
        .sum();
    ChangeSummary { changed, removed }
}

/// 1234567 as "1,234,567".
pub fn group_thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// "3 lines changed", "1 line changed, 2 removed", "2 lines removed"; "" for nothing. The short
/// form ("3 changed, 2 removed") drops the word "lines" for a narrow status bar.
pub fn count_text(s: ChangeSummary, short: bool) -> String {
    let first = |n: usize| {
        if short {
            group_thousands(n)
        } else {
            format!(
                "{} {}",
                group_thousands(n),
                if n == 1 { "line" } else { "lines" }
            )
        }
    };
    match (s.changed, s.removed) {
        (0, 0) => String::new(),
        (c, 0) => format!("{} changed", first(c)),
        (0, r) => format!("{} removed", first(r)),
        (c, r) => format!("{} changed, {} removed", first(c), group_thousands(r)),
    }
}

fn visible(t: &Target, top: usize, height: usize) -> bool {
    t.last >= top && t.first < top + height
}

/// Where the changes are relative to the screen: "" when any of them is on screen.
pub fn where_of(targets: &[Target], top: usize, height: usize) -> &'static str {
    if targets.is_empty() || targets.iter().any(|t| visible(t, top, height)) {
        return "";
    }
    let above = targets.iter().any(|t| t.last < top);
    let below = targets.iter().any(|t| t.first >= top + height);
    match (above, below) {
        (true, true) => "above and below",
        (true, false) => "above",
        _ => "below",
    }
}

/// What a content change's status note says, before it is fitted to the status bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeNote {
    /// What happened: "updated 12:03:07", "reloaded", or the editor outcome.
    pub lead: String,
    /// The lead with the least important part dropped ("updated"); same as `lead` if none.
    pub short: String,
    /// None: the content was identical.
    pub summary: Option<ChangeSummary>,
    pub place: &'static str,
}

/// The status note for a content change, fitted to `width` cells. Dropped first to last: the time
/// ("updated 12:03:07" → "updated"), the word "lines", the counts ("updated, changes below"),
/// then where; the lead is never dropped, only cut as a last resort.
pub fn change_status(n: &ChangeNote, width: usize) -> String {
    let tail = |counts: &str| {
        if counts.is_empty() {
            return String::new();
        }
        let place = if n.place.is_empty() {
            String::new()
        } else {
            format!(" {}", n.place)
        };
        format!(", {counts}{place}")
    };
    let mut candidates: Vec<String> = Vec::new();
    match n.summary {
        None => {
            candidates.push(format!("{}, no changes", n.lead));
            candidates.push(format!("{}, no changes", n.short));
            candidates.push(n.short.clone());
        }
        Some(summary) => {
            let full = count_text(summary, false);
            let short = count_text(summary, true);
            candidates.push(format!("{}{}", n.lead, tail(&full)));
            candidates.push(format!("{}{}", n.short, tail(&full)));
            candidates.push(format!("{}{}", n.short, tail(&short)));
            if !n.place.is_empty() && !full.is_empty() {
                candidates.push(format!("{}, changes {}", n.short, n.place));
            }
            candidates.push(n.short.clone());
        }
    }
    for c in &candidates {
        if c.chars().count() <= width {
            return c.clone();
        }
    }
    n.short.chars().take(width).collect()
}

/// The change `{` / `}` goes to, and whether the step wrapped. With a current change on screen,
/// the next or previous one; otherwise the first on screen or below (`}`), or the last on screen
/// or above (`{`). Wraps around at either end.
pub fn step_target(
    targets: &[Target],
    current: Option<usize>,
    top: usize,
    height: usize,
    forward: bool,
) -> Option<(usize, bool)> {
    let n = targets.len();
    if n == 0 {
        return None;
    }
    if let Some(cur) = current.filter(|&c| c < n && visible(&targets[c], top, height)) {
        if forward {
            return Some(if cur + 1 >= n {
                (0, true)
            } else {
                (cur + 1, false)
            });
        }
        return Some(if cur == 0 {
            (n - 1, true)
        } else {
            (cur - 1, false)
        });
    }
    if forward {
        return Some(match targets.iter().position(|t| t.last >= top) {
            Some(i) => (i, false),
            None => (0, true),
        });
    }
    Some(match targets.iter().rposition(|t| t.first < top + height) {
        Some(i) => (i, false),
        None => (n - 1, true),
    })
}

/// Why there is nothing for `{` / `}` to go to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoMarks {
    Unchanged,
    Cleared,
    NothingShown,
    /// `d`: the file is as HEAD (or the commit picked with `B`) has it.
    SameAsHead,
}

pub fn no_marks_message(why: NoMarks) -> &'static str {
    match why {
        NoMarks::Unchanged => "no changes since the file was opened",
        NoMarks::Cleared => "change marks cleared; the next change marks again",
        NoMarks::NothingShown => "the last change left nothing on screen to mark",
        NoMarks::SameAsHead => "no changes in this file",
    }
}

/// "change 2/5", plus where the step wrapped.
pub fn step_message(index: usize, count: usize, wrapped: bool, forward: bool) -> String {
    let base = format!("change {}/{count}", index + 1);
    if !wrapped || count < 2 {
        return base;
    }
    format!(
        "{base}, wrapped to the {}",
        if forward { "top" } else { "bottom" }
    )
}

/// `d`: `{` / `}` stopped at the file's first / last change, with another file to go on to
/// (the same step again goes there) or none.
pub fn edge_message(forward: bool, more_files: bool) -> &'static str {
    match (forward, more_files) {
        (true, true) => "last change: press again for the next file",
        (false, true) => "first change: press again for the previous file",
        (true, false) => "last change of the last file",
        (false, false) => "first change of the first file",
    }
}

/// The glyph for a marker in the first margin cell.
pub fn mark_glyph(kind: MarkKind) -> &'static str {
    match kind {
        MarkKind::Change => "▎",
        MarkKind::Above => "▔",
        MarkKind::Below => "▁",
        MarkKind::Added => "+",
        MarkKind::Removed => "-",
    }
}

/// Green for what the file has, red for what it lost.
pub fn mark_is_addition(kind: MarkKind) -> bool {
    matches!(kind, MarkKind::Change | MarkKind::Added)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::parse_markdown;
    use crate::layout::{LayoutOptions, layout};
    use crate::nav::diff::diff_lines;

    #[test]
    fn a_changed_paragraph_marks_all_its_rows_and_a_deletion_marks_the_row_below() {
        let old = "# T\n\none\n\ntwo\n\nthree\n";
        let new = "# T\n\nONE\n\nthree\n";
        let lines = layout(&parse_markdown(new), &LayoutOptions::new(40));
        let marks = change_marks(&lines, &diff_lines(old, new));
        let marked: Vec<(String, MarkKind)> = {
            let mut v: Vec<_> = marks
                .rows
                .iter()
                .map(|(i, k)| (lines[*i].render(false).trim().to_string(), *k))
                .collect();
            v.sort_by(|a, b| a.0.cmp(&b.0));
            v
        };
        assert_eq!(marked, [("ONE".to_string(), MarkKind::Change)]);
        assert_eq!(marks.targets.len(), 1);
    }

    #[test]
    fn status_wording_shrinks_to_fit() {
        let note = ChangeNote {
            lead: "updated 12:03:07".into(),
            short: "updated".into(),
            summary: Some(ChangeSummary {
                changed: 3,
                removed: 2,
            }),
            place: "below",
        };
        assert_eq!(
            change_status(&note, 80),
            "updated 12:03:07, 3 lines changed, 2 removed below"
        );
        assert_eq!(
            change_status(&note, 36),
            "updated, 3 changed, 2 removed below"
        );
        assert_eq!(change_status(&note, 22), "updated, changes below");
        assert_eq!(change_status(&note, 3), "upd");
        assert_eq!(
            count_text(
                ChangeSummary {
                    changed: 1234,
                    removed: 0
                },
                false
            ),
            "1,234 lines changed"
        );
    }

    #[test]
    fn stepping_wraps_around() {
        let targets = [
            Target { first: 5, last: 6 },
            Target {
                first: 40,
                last: 40,
            },
        ];
        assert_eq!(step_target(&targets, None, 0, 20, true), Some((0, false)));
        assert_eq!(
            step_target(&targets, Some(0), 0, 20, true),
            Some((1, false))
        );
        assert_eq!(
            step_target(&targets, Some(1), 30, 20, true),
            Some((0, true))
        );
        assert_eq!(
            step_target(&targets, Some(0), 0, 20, false),
            Some((1, true))
        );
        assert_eq!(
            step_message(0, 2, true, true),
            "change 1/2, wrapped to the top"
        );
    }
}
