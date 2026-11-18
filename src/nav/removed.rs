// Removed lines for `d`: the old lines each hunk deleted or replaced, laid out as code rows and
// put back just above where they were, so a file shown whole as code reads as a diff against HEAD.
// The old file is laid out whole, so its lines keep their syntax colours (the viewer tints the
// rows); in red instead when the terminal gives no background to tint. Pure: rows in, rows out.
//
// Removed rows share the code block's id (so no-wrap mode scrolls them with their neighbours) and
// carry a `code` range (so search and copy treat them as code), but have no source line: line
// numbering (`exact_lines`), the reading anchor and `e` skip them, and the current lines keep theirs.
use std::collections::HashMap;

use crate::document::{Block, parse_code};
use crate::layout::code::{CodeRange, CodeRow, render_code};
use crate::layout::{HighlightFn, Line, LineKind};
use crate::style::text::{Segment, Style, seg, segments_width};
use crate::style::theme;

use super::anchor::exact_lines;
use super::changes::{ChangeMarks, MarkKind, Target};
use super::diff::Hunk;

pub struct RemovedOptions<'a> {
    /// The width the layout was given, margins included.
    pub width: usize,
    pub wrap: bool,
    /// Cells each side, as the layout used.
    pub margin: usize,
    /// The shown file's language and highlighter, for the old lines' colours.
    pub lang: Option<&'a str>,
    pub highlight: Option<&'a HighlightFn<'a>>,
    /// The old lines' text in red instead of their syntax colours.
    pub red: bool,
}

pub struct RemovedView {
    pub lines: Vec<Line>,
    /// Removed row → the current line it sat above (the last line for a deletion at the end):
    /// where `e` opens.
    pub edit_at: HashMap<usize, usize>,
    /// `-` on removed rows, `+` on added or modified ones; one target per hunk, removed rows
    /// included.
    pub marks: ChangeMarks,
}

/// `lines` is the layout of a file shown whole as code (one bare code block), `hunks` turn `base`
/// into it. Each hunk's old lines go just above its new start: above their replacement, or above
/// the line after a pure deletion (after the last row for a deletion at the end).
pub fn with_removed(
    lines: &[Line],
    hunks: &[Hunk],
    base: &str,
    opts: &RemovedOptions,
) -> RemovedView {
    let exact = exact_lines(lines);
    let mut first_row: HashMap<usize, usize> = HashMap::new();
    let mut last_sourced: Option<usize> = None;
    for (i, line) in exact.iter().enumerate() {
        let Some(line) = line else { continue };
        first_row.entry(*line).or_insert(i);
        last_sourced = Some(i);
    }
    let end = last_sourced.map(|i| i + 1).unwrap_or(lines.len());
    let last_line = last_sourced.and_then(|i| exact[i]).unwrap_or(1);
    let block = lines
        .iter()
        .find(|l| l.kind == LineKind::Code && l.code.is_some())
        .and_then(|l| l.block);
    let old = old_rows(base, opts);

    let mut out: Vec<Line> = Vec::with_capacity(lines.len());
    let mut edit_at = HashMap::new();
    let mut removed_ranges: Vec<Option<(usize, usize)>> = Vec::with_capacity(hunks.len());
    let mut next = 0;
    for h in hunks {
        let at = first_row.get(&h.new_start).copied().unwrap_or(end);
        while next < at {
            out.push(lines[next].clone());
            next += 1;
        }
        let first = out.len();
        let old_end = (h.old_start - 1 + h.old_count).min(old.len());
        let old_from = (h.old_start - 1).min(old_end);
        for rows in &old[old_from..old_end] {
            for row in rows {
                edit_at.insert(out.len(), h.new_start.min(last_line));
                out.push(removed_line(row, block, opts));
            }
        }
        removed_ranges.push((out.len() > first).then(|| (first, out.len() - 1)));
    }
    out.extend(lines[next..].iter().cloned());

    let marks = diff_marks(&out, hunks, &removed_ranges);
    RemovedView {
        lines: out,
        edit_at,
        marks,
    }
}

/// The old file laid out as the shown one is (cleaned up by `parse_code`, wrapped, highlighted),
/// as each line's rows: a line's first row is the one that is not a continuation.
fn old_rows(base: &str, opts: &RemovedOptions) -> Vec<Vec<CodeRow>> {
    let lang = opts.lang.unwrap_or("text");
    let doc = parse_code(base, lang);
    let Some(Block::Code { value, .. }) = doc.blocks.first() else {
        return Vec::new();
    };
    let width = opts.width.saturating_sub(2 * opts.margin).max(10);
    let highlight = if opts.red { None } else { opts.highlight };
    let rows = render_code(value, Some(lang), width, highlight, opts.wrap, true);
    let mut grouped: Vec<Vec<CodeRow>> = Vec::new();
    for row in rows {
        let cont = row.code.is_some_and(|c| c.cont);
        match grouped.last_mut() {
            Some(last) if cont => last.push(row),
            _ => grouped.push(vec![row]),
        }
    }
    // An empty old file lays out no rows; its one (empty) line still shows it was removed.
    if grouped.is_empty() && !base.is_empty() {
        grouped.push(vec![CodeRow {
            segs: Vec::new(),
            code: Some(CodeRange {
                start: 0,
                end: 0,
                cont: false,
            }),
        }]);
    }
    grouped
}

/// One row of an old line, in its syntax colours or, with `red`, red.
fn removed_line(row: &CodeRow, block: Option<u32>, opts: &RemovedOptions) -> Line {
    let cont = row.code.is_some_and(|c| c.cont);
    // A continuation row starts with its `↳` marker, which keeps its own style.
    let segs: Vec<Segment> = row
        .segs
        .iter()
        .enumerate()
        .map(|(k, s)| {
            if opts.red && !(cont && k == 0) {
                seg(s.text.clone(), &theme::REMOVED_LINE)
            } else {
                s.clone()
            }
        })
        .collect();
    let total = segments_width(&segs);
    let line_width = if segs.is_empty() {
        0
    } else {
        opts.margin + total
    };
    let mut line_segs = Vec::with_capacity(segs.len() + 1);
    if !segs.is_empty() {
        line_segs.push(seg(" ".repeat(opts.margin), &Style::PLAIN));
        line_segs.extend(segs);
    }
    Line {
        segs: line_segs,
        width: line_width,
        source: None,
        block,
        kind: LineKind::Code,
        heading: None,
        links: Vec::new(),
        code: row.code.map(|c| CodeRange {
            start: opts.margin + c.start,
            end: line_width.min(opts.margin + c.end),
            cont: c.cont,
        }),
        scroll_from: (!opts.wrap).then_some(opts.margin),
    }
}

/// Marks and `{` / `}` targets over the spliced rows: each hunk's removed rows, then its new ones.
fn diff_marks(lines: &[Line], hunks: &[Hunk], removed: &[Option<(usize, usize)>]) -> ChangeMarks {
    let exact = exact_lines(lines);
    let mut rows_of: HashMap<usize, (usize, usize)> = HashMap::new();
    for (i, line) in exact.iter().enumerate() {
        let Some(line) = line else { continue };
        rows_of
            .entry(*line)
            .and_modify(|r| r.1 = i)
            .or_insert((i, i));
    }

    let mut rows = HashMap::new();
    let mut targets = Vec::new();
    for (h, gone) in hunks.iter().zip(removed) {
        let mut target: Option<Target> = None;
        let mut widen = |first: usize, last: usize| {
            target = Some(Target::cover(target, first, last));
        };
        if let Some((first, last)) = *gone {
            for i in first..=last {
                rows.insert(i, MarkKind::Removed);
            }
            widen(first, last);
        }
        for line in h.new_start..h.new_start + h.new_count {
            let Some(&(first, last)) = rows_of.get(&line) else {
                continue;
            };
            for i in first..=last {
                rows.insert(i, MarkKind::Added);
            }
            widen(first, last);
        }
        if let Some(t) = target {
            targets.push(t);
        }
    }
    ChangeMarks { rows, targets }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::parse_code;
    use crate::layout::{LayoutOptions, layout};
    use crate::nav::diff::diff_lines;

    fn view(old: &str, new: &str) -> (Vec<String>, RemovedView) {
        let doc = parse_code(new, "text");
        let lines = layout(&doc, &LayoutOptions::new(40));
        let hunks = diff_lines(old, new);
        let v = with_removed(
            &lines,
            &hunks,
            old,
            &RemovedOptions {
                width: 40,
                wrap: true,
                margin: 2,
                lang: None,
                highlight: None,
                red: true,
            },
        );
        let text = v
            .lines
            .iter()
            .map(|l| l.render(false).trim().to_string())
            .collect();
        (text, v)
    }

    #[test]
    fn old_lines_go_above_their_replacement_and_marks_cover_both() {
        let (text, v) = view("a\nb\nc\n", "a\nB\nc\n");
        assert_eq!(text, ["", "a", "b", "B", "c"]);
        assert_eq!(v.marks.rows.get(&2), Some(&MarkKind::Removed));
        assert_eq!(v.marks.rows.get(&3), Some(&MarkKind::Added));
        assert_eq!(v.marks.targets, [Target { first: 2, last: 3 }]);
        // `e` on the removed row opens the line that replaced it.
        assert_eq!(v.edit_at.get(&2), Some(&2));
    }

    /// The removed row's text segments after the margin, for "b" removed from "a\nb\n".
    fn removed_segs(red: bool) -> Vec<Segment> {
        let bold = Style {
            bold: true,
            ..Style::PLAIN
        };
        // A stand-in highlighter: every line of the block in bold.
        let highlight = |code: &str, _: &str| {
            let lines = code.split('\n').map(|l| vec![seg(l, &bold)]).collect();
            Some(std::sync::Arc::new(lines))
        };
        let lines = layout(&parse_code("a\n", "rust"), &LayoutOptions::new(40));
        let v = with_removed(
            &lines,
            &diff_lines("a\nb\n", "a\n"),
            "a\nb\n",
            &RemovedOptions {
                width: 40,
                wrap: true,
                margin: 2,
                lang: Some("rust"),
                highlight: Some(&highlight),
                red,
            },
        );
        v.lines[2].segs[1..].to_vec()
    }

    #[test]
    fn removed_lines_keep_their_syntax_colours_unless_red() {
        let bold = Style {
            bold: true,
            ..Style::PLAIN
        };
        assert_eq!(removed_segs(false), [seg("b", &bold)]);
        assert_eq!(removed_segs(true), [seg("b", &theme::REMOVED_LINE)]);
    }

    #[test]
    fn a_wrapped_old_line_and_an_empty_one_keep_their_rows() {
        let (text, v) = view(
            "a\n\n0123456789012345678901234567890123456789\nb\n",
            "a\nb\n",
        );
        assert_eq!(text[2], "");
        assert!(text[3].starts_with("0123"));
        assert!(text[4].starts_with('↳'));
        assert_eq!(text[5], "b");
        for row in 2..=4 {
            assert_eq!(v.marks.rows.get(&row), Some(&MarkKind::Removed));
        }
    }

    #[test]
    fn a_deletion_at_the_end_goes_after_the_last_row() {
        let (text, v) = view("a\nb\n", "a\n");
        assert_eq!(text, ["", "a", "b"]);
        assert_eq!(v.marks.rows.get(&2), Some(&MarkKind::Removed));
        assert_eq!(v.edit_at.get(&2), Some(&1));
    }
}
