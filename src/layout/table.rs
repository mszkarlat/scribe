// GFM tables with box-drawing borders, content-derived column widths and cell wrapping.
use crate::document::{Align, Inline};
use crate::style::text::{Segment, Style, pad_right, seg, segments_width, text_width};
use crate::style::theme;

use super::inline::{InlineContext, render_inline};
use super::wrap::wrap_segments;

const MIN_COL: usize = 3;

/// With `wrap` off the table keeps its natural column widths, however wide (the viewer clips it).
pub fn render_table(
    rows: &[Vec<Vec<Inline>>],
    align: &[Align],
    width: usize,
    ctx: &mut InlineContext,
    wrap: bool,
) -> Vec<Vec<Segment>> {
    if rows.is_empty() {
        return Vec::new();
    }
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    let cells: Vec<Vec<Vec<Segment>>> = rows
        .iter()
        .enumerate()
        .map(|(ri, row)| {
            let style = if ri == 0 {
                theme::TABLE_HEADER
            } else {
                Style::PLAIN
            };
            (0..cols)
                .map(|ci| {
                    row.get(ci)
                        .map(|cell| render_inline(cell, &style, ctx))
                        .unwrap_or_default()
                })
                .collect()
        })
        .collect();

    // Natural widths, then shrink the widest columns until the table fits.
    let natural: Vec<usize> = (0..cols)
        .map(|ci| {
            cells
                .iter()
                .map(|r| segments_width(&r[ci]))
                .max()
                .unwrap_or(0)
                .max(1)
        })
        .collect();
    // Borders, plus one space of padding each side.
    let chrome = cols + 1 + 2 * cols;
    let available = width as isize - chrome as isize;
    if wrap && available < (cols * MIN_COL) as isize {
        return render_stacked(&cells, width);
    }
    let mut widths = natural;
    // The floor per column: its longest word, so words stay whole for as long as possible.
    let min_word: Vec<usize> = (0..cols)
        .map(|ci| {
            cells
                .iter()
                .map(|r| {
                    let text: String = r[ci].iter().map(|s| s.text.as_str()).collect();
                    text.split(' ').map(text_width).max().unwrap_or(0)
                })
                .max()
                .unwrap_or(0)
                .max(MIN_COL)
        })
        .collect();
    if wrap {
        shrink(&mut widths, available, |ci| min_word[ci]);
        shrink(&mut widths, available, |_| MIN_COL);
    }

    let border = &theme::TABLE_BORDER;
    let hline = |l: &str, m: &str, r: &str| {
        let parts: Vec<String> = widths.iter().map(|w| "─".repeat(w + 2)).collect();
        vec![seg(format!("{l}{}{r}", parts.join(m)), border)]
    };
    let mut out = vec![hline("┌", "┬", "┐")];
    for (ri, row) in cells.iter().enumerate() {
        let wrapped: Vec<Vec<Vec<Segment>>> = row
            .iter()
            .enumerate()
            .map(|(ci, c)| {
                if c.is_empty() {
                    vec![Vec::new()]
                } else {
                    wrap_segments(c, widths[ci])
                }
            })
            .collect();
        let height = wrapped.iter().map(Vec::len).max().unwrap_or(0);
        for li in 0..height {
            let mut line = vec![seg("│", border)];
            for ci in 0..cols {
                let piece = wrapped[ci].get(li).cloned().unwrap_or_default();
                line.push(seg(" ", &Style::PLAIN));
                line.extend(align_cell(
                    piece,
                    widths[ci],
                    align.get(ci).copied().unwrap_or(Align::None),
                ));
                line.push(seg(" ", &Style::PLAIN));
                line.push(seg("│", border));
            }
            out.push(line);
        }
        if ri == 0 && rows.len() > 1 {
            out.push(hline("├", "┼", "┤"));
        }
    }
    out.push(hline("└", "┴", "┘"));
    out
}

/// Narrow the widest column above its floor, one cell at a time, until the total fits.
fn shrink(widths: &mut [usize], available: isize, floor: impl Fn(usize) -> usize) {
    let mut total: isize = widths.iter().sum::<usize>() as isize;
    while total > available {
        let mut idx: Option<usize> = None;
        for i in 0..widths.len() {
            if widths[i] > floor(i) && idx.is_none_or(|j| widths[i] > widths[j]) {
                idx = Some(i);
            }
        }
        let Some(i) = idx else { break };
        widths[i] -= 1;
        total -= 1;
    }
}

fn align_cell(segs: Vec<Segment>, width: usize, align: Align) -> Vec<Segment> {
    let w = segments_width(&segs);
    if w >= width {
        return segs;
    }
    let pad = width - w;
    match align {
        Align::Right => {
            let mut out = vec![seg(" ".repeat(pad), &Style::PLAIN)];
            out.extend(segs);
            out
        }
        Align::Center => {
            let left = pad / 2;
            let mut out = vec![seg(" ".repeat(left), &Style::PLAIN)];
            out.extend(segs);
            out.push(seg(" ".repeat(pad - left), &Style::PLAIN));
            out
        }
        Align::Left | Align::None => pad_right(segs, width, &Style::PLAIN),
    }
}

/// For panes too narrow for a bordered table: "header: value" lines per row, none for an empty
/// cell (a short row's missing ones included).
fn render_stacked(cells: &[Vec<Vec<Segment>>], width: usize) -> Vec<Vec<Segment>> {
    let mut out = Vec::new();
    let header = &cells[0];
    for (ri, row) in cells.iter().skip(1).enumerate() {
        if ri > 0 {
            out.push(Vec::new());
        }
        for (ci, cell) in row.iter().enumerate() {
            if cell.is_empty() {
                continue;
            }
            let mut line: Vec<Segment> = Vec::new();
            if let Some(h) = header.get(ci).filter(|h| !h.is_empty()) {
                line.extend(
                    h.iter()
                        .map(|s| seg(s.text.clone(), &s.style.merge(&theme::TABLE_HEADER))),
                );
                line.push(seg(": ", &theme::TABLE_BORDER));
            }
            line.extend(cell.iter().cloned());
            out.extend(wrap_segments(&line, width));
        }
    }
    if cells.len() == 1 {
        for cell in header {
            out.extend(wrap_segments(cell, width));
        }
    }
    out
}
