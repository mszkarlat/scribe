// Framed code blocks with a language label and soft-wrapped long lines.
use crate::style::text::{
    Segment, Style, expand_tabs, pad_right, sanitise, seg, segments_width, split_by_width,
    text_width,
};
use crate::style::theme;

use super::HighlightFn;

const CONTINUATION: &str = "↳ ";

/// The cell range of the code itself within a row: frame, gutter, continuation marker and right
/// padding excluded, so a selection copies code, not box drawing. `cont` marks a soft-wrap
/// continuation of the previous row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CodeRange {
    pub start: usize,
    pub end: usize,
    pub cont: bool,
}

/// One row of a framed block. Border rows have no code range.
#[derive(Clone, Debug)]
pub struct CodeRow {
    pub segs: Vec<Segment>,
    pub code: Option<CodeRange>,
}

fn widest(lines: &[Vec<Segment>]) -> usize {
    lines.iter().map(|l| segments_width(l)).max().unwrap_or(0)
}

pub fn render_code(
    value: &str,
    lang: Option<&str>,
    width: usize,
    highlight: Option<&HighlightFn<'_>>,
    wrap: bool,
    bare: bool,
) -> Vec<CodeRow> {
    if value.is_empty() {
        return if bare {
            Vec::new()
        } else {
            frame_lines(&[], lang.map(str::trim).unwrap_or(""), width, wrap)
        };
    }
    let source: Vec<String> = sanitise(value)
        .split('\n')
        .map(|l| expand_tabs(l, 4))
        .collect();
    let highlighted = match (lang, highlight) {
        (Some(lang), Some(highlight)) => highlight(&source.join("\n"), lang),
        _ => None,
    };
    // Rows the highlighter has done are styled; the rest are plain until it gets there.
    let lines: Vec<Vec<Segment>> = source
        .iter()
        .enumerate()
        .map(|(i, l)| match highlighted.as_ref().and_then(|h| h.get(i)) {
            Some(styled) => styled.clone(),
            None => vec![seg(l.as_str(), &Style::PLAIN)],
        })
        .collect();
    if bare {
        return bare_lines(&lines, width, wrap);
    }
    frame_lines(&lines, lang.map(str::trim).unwrap_or(""), width, wrap)
}

/// Pre-styled lines with no frame or label, for a whole file shown as code: long lines wrap with
/// a continuation marker, or, with `wrap` off, keep their natural width (the viewer scrolls them).
fn bare_lines(lines: &[Vec<Segment>], width: usize, wrap: bool) -> Vec<CodeRow> {
    let w = width.max(1);
    let cont_w = text_width(CONTINUATION);
    let mut out = Vec::new();
    for l in lines {
        let pieces = if wrap && w > cont_w + 4 {
            split_by_width(l, w, w - cont_w)
        } else {
            vec![l.clone()]
        };
        for (i, p) in pieces.into_iter().enumerate() {
            let pw = segments_width(&p);
            if i == 0 {
                out.push(CodeRow {
                    segs: p,
                    code: Some(CodeRange {
                        start: 0,
                        end: pw,
                        cont: false,
                    }),
                });
                continue;
            }
            let mut segs = vec![seg(CONTINUATION, &theme::CODE_CONTINUATION)];
            segs.extend(p);
            out.push(CodeRow {
                segs,
                code: Some(CodeRange {
                    start: cont_w,
                    end: cont_w + pw,
                    cont: true,
                }),
            });
        }
    }
    out
}

/// Put pre-styled lines in a rounded frame with a label. Long lines wrap with a continuation
/// marker, or, with `wrap` off, the frame grows to the widest line.
pub fn frame_lines(lines: &[Vec<Segment>], label: &str, width: usize, wrap: bool) -> Vec<CodeRow> {
    let inner = if wrap {
        width as isize - 4
    } else {
        (width as isize - 4).max(widest(lines) as isize)
    };
    if inner < 4 {
        // Too narrow for a frame: plain wrapped text.
        let w = width.max(1);
        let mut out = Vec::new();
        for l in lines {
            for (i, segs) in split_by_width(l, w, w).into_iter().enumerate() {
                let end = segments_width(&segs);
                out.push(CodeRow {
                    segs,
                    code: Some(CodeRange {
                        start: 0,
                        end,
                        cont: i > 0,
                    }),
                });
            }
        }
        return out;
    }
    let inner = inner as usize;
    let frame = &theme::CODE_FRAME;
    let mut out = Vec::new();
    let label_w = text_width(label);
    if !label.is_empty() && label_w + 4 <= inner {
        out.push(CodeRow {
            segs: vec![
                seg("╭─ ", frame),
                seg(label, &theme::CODE_LABEL),
                seg(format!(" {}╮", "─".repeat(inner - label_w - 1)), frame),
            ],
            code: None,
        });
    } else {
        out.push(CodeRow {
            segs: vec![seg(format!("╭{}╮", "─".repeat(inner + 2)), frame)],
            code: None,
        });
    }
    let cont_w = text_width(CONTINUATION);
    for l in lines {
        let pieces = if wrap {
            split_by_width(l, inner, inner - cont_w)
        } else {
            vec![l.clone()]
        };
        for (i, p) in pieces.into_iter().enumerate() {
            let pw = segments_width(&p);
            let mut segs = vec![seg("│ ", frame)];
            let code = if i == 0 {
                segs.extend(pad_right(p, inner, &Style::PLAIN));
                CodeRange {
                    start: 2,
                    end: 2 + pw,
                    cont: false,
                }
            } else {
                segs.push(seg(CONTINUATION, &theme::CODE_CONTINUATION));
                segs.extend(pad_right(p, inner - cont_w, &Style::PLAIN));
                CodeRange {
                    start: 2 + cont_w,
                    end: 2 + cont_w + pw,
                    cont: true,
                }
            };
            segs.push(seg(" │", frame));
            out.push(CodeRow {
                segs,
                code: Some(code),
            });
        }
    }
    out.push(CodeRow {
        segs: vec![seg(format!("╰{}╯", "─".repeat(inner + 2)), frame)],
        code: None,
    });
    out
}
