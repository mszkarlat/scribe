// Styled text primitives: segments, ANSI rendering, and width measurement.
use std::sync::Arc;

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// A text style. Colours are ANSI 16-colour indices: 0-7 normal, 8-15 bright. The theme never
/// uses 24-bit colour except through the raw SGR fields.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub fg: Option<u8>,
    pub bg: Option<u8>,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub inverse: bool,
    /// Raw SGR foreground parameters (e.g. `38;5;42`), used to carry a Kitty image id.
    pub fg_sgr: Option<Arc<str>>,
    /// Raw SGR background parameters (e.g. `48;2;40;41;52`): a tint of the terminal's own background.
    pub bg_sgr: Option<Arc<str>>,
    /// Link target. Not drawn: it rides on the style so it survives wrapping and truncation, and
    /// layout turns it into per-line link cell ranges.
    pub href: Option<Arc<str>>,
}

impl Style {
    pub const PLAIN: Style = Style {
        fg: None,
        bg: None,
        bold: false,
        dim: false,
        italic: false,
        underline: false,
        strike: false,
        inverse: false,
        fg_sgr: None,
        bg_sgr: None,
        href: None,
    };

    /// `self` with `over` laid on top: `over` wins on conflicts. A background is one colour, so
    /// `over`'s (palette or raw) replaces both of `self`'s.
    pub fn merge(&self, over: &Style) -> Style {
        let over_bg = over.bg.is_some() || over.bg_sgr.is_some();
        let (bg, bg_sgr) = if over_bg {
            (over.bg, over.bg_sgr.clone())
        } else {
            (self.bg, self.bg_sgr.clone())
        };
        Style {
            fg: over.fg.or(self.fg),
            bg,
            bold: self.bold || over.bold,
            dim: self.dim || over.dim,
            italic: self.italic || over.italic,
            underline: self.underline || over.underline,
            strike: self.strike || over.strike,
            inverse: self.inverse || over.inverse,
            fg_sgr: over.fg_sgr.clone().or_else(|| self.fg_sgr.clone()),
            bg_sgr,
            href: over.href.clone().or_else(|| self.href.clone()),
        }
    }

    /// The same look on screen (the link target is not drawn, so it is ignored).
    fn same_look(&self, other: &Style) -> bool {
        self.fg == other.fg
            && self.bg == other.bg
            && self.bold == other.bold
            && self.dim == other.dim
            && self.italic == other.italic
            && self.underline == other.underline
            && self.strike == other.strike
            && self.inverse == other.inverse
            && self.fg_sgr == other.fg_sgr
            && self.bg_sgr == other.bg_sgr
    }

    fn is_plain(&self) -> bool {
        self.fg.is_none()
            && self.bg.is_none()
            && self.fg_sgr.is_none()
            && self.bg_sgr.is_none()
            && !self.bold
            && !self.dim
            && !self.italic
            && !self.underline
            && !self.strike
            && !self.inverse
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Segment {
    pub text: String,
    pub style: Style,
}

pub fn seg(text: impl Into<String>, style: &Style) -> Segment {
    Segment {
        text: text.into(),
        style: style.clone(),
    }
}

/// The SGR opening sequence for a style, or "" for plain.
pub fn sgr(s: &Style) -> String {
    let mut params: Vec<String> = Vec::new();
    if s.bold {
        params.push("1".into());
    }
    if s.dim {
        params.push("2".into());
    }
    if s.italic {
        params.push("3".into());
    }
    if s.underline {
        params.push("4".into());
    }
    if s.inverse {
        params.push("7".into());
    }
    if s.strike {
        params.push("9".into());
    }
    if let Some(fg) = s.fg {
        let code = if fg < 8 {
            30 + u32::from(fg)
        } else {
            90 + u32::from(fg - 8)
        };
        params.push(code.to_string());
    }
    if let Some(bg) = s.bg {
        let code = if bg < 8 {
            40 + u32::from(bg)
        } else {
            100 + u32::from(bg - 8)
        };
        params.push(code.to_string());
    }
    if let Some(raw) = &s.fg_sgr {
        params.push(raw.to_string());
    }
    if let Some(raw) = &s.bg_sgr {
        params.push(raw.to_string());
    }
    if params.is_empty() {
        return String::new();
    }
    format!("\x1b[{}m", params.join(";"))
}

pub const RESET: &str = "\x1b[0m";

/// Render segments to one ANSI string. Every styled run is closed with a full reset, so a
/// rendered line never leaks style into the next one.
pub fn render_segments(segs: &[Segment], color: bool) -> String {
    let mut out = String::new();
    let mut open: Option<&Style> = None;
    for s in segs {
        if s.text.is_empty() {
            continue;
        }
        if !color {
            out.push_str(&s.text);
            continue;
        }
        if s.style.is_plain() {
            if open.is_some() {
                out.push_str(RESET);
                open = None;
            }
            out.push_str(&s.text);
            continue;
        }
        let same = open.is_some_and(|current| current.same_look(&s.style));
        if !same {
            if open.is_some() {
                out.push_str(RESET);
            }
            out.push_str(&sgr(&s.style));
            open = Some(&s.style);
        }
        out.push_str(&s.text);
    }
    if open.is_some() {
        out.push_str(RESET);
    }
    out
}

pub fn segments_width(segs: &[Segment]) -> usize {
    segs.iter().map(|s| text_width(&s.text)).sum()
}

fn is_ascii_printable(s: &str) -> bool {
    s.bytes().all(|b| (0x20..=0x7e).contains(&b))
}

/// Display width of a string in terminal cells (wide-character aware).
pub fn text_width(s: &str) -> usize {
    if is_ascii_printable(s) {
        return s.len();
    }
    s.graphemes(true).map(grapheme_width).sum()
}

/// One grapheme cluster's width: 0 for controls, 2 for wide characters and emoji, else 1.
fn grapheme_width(g: &str) -> usize {
    let Some(first) = g.chars().next() else {
        return 0;
    };
    if first.is_control() {
        return 0;
    }
    g.width().min(2)
}

/// Grapheme clusters of `s`, each with its display width.
pub fn graphemes(s: &str) -> Vec<(&str, usize)> {
    if is_ascii_printable(s) {
        return (0..s.len()).map(|i| (&s[i..i + 1], 1)).collect();
    }
    s.graphemes(true).map(|g| (g, grapheme_width(g))).collect()
}

/// Pad segments with spaces on the right to `width` cells.
pub fn pad_right(mut segs: Vec<Segment>, width: usize, style: &Style) -> Vec<Segment> {
    let w = segments_width(&segs);
    if w < width {
        segs.push(seg(" ".repeat(width - w), style));
    }
    segs
}

/// Characters a document must not be able to send to the terminal. C0 (except `\n` and `\t`),
/// DEL, and the C1 range, which some terminals read as 8-bit CSI/OSC; the bidi embedding,
/// override and isolate controls, which reverse displayed text ("Trojan Source"); and U+10EEEE,
/// Kitty's image placeholder, which would let a document place images anywhere on screen.
fn is_forbidden(c: char) -> bool {
    matches!(c,
        '\u{0}'..='\u{8}' | '\u{b}'..='\u{1f}' | '\u{7f}' | '\u{80}'..='\u{9f}'
        | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{10eeee}')
}

/// Remove characters a document must not be able to send to the terminal (keeps `\n` and `\t`).
pub fn sanitise(s: &str) -> String {
    if !s.chars().any(is_forbidden) {
        return s.to_string();
    }
    s.chars().filter(|&c| !is_forbidden(c)).collect()
}

/// Break segments by display width, never inside a grapheme: the first line gets `first` cells,
/// later ones `rest`. Every character is kept, and a grapheme wider than the limit still gets a
/// line of its own. An empty input gives one empty line.
pub fn split_by_width(segs: &[Segment], first: usize, rest: usize) -> Vec<Vec<Segment>> {
    let mut lines: Vec<Vec<Segment>> = Vec::new();
    let mut line: Vec<Segment> = Vec::new();
    let mut w = 0;
    let mut limit = first.max(1);
    for s in segs {
        if s.text.is_empty() {
            continue;
        }
        let mut cur = String::new();
        for (g, gw) in graphemes(&s.text) {
            if w + gw > limit && w > 0 {
                if !cur.is_empty() {
                    line.push(seg(std::mem::take(&mut cur), &s.style));
                }
                lines.push(std::mem::take(&mut line));
                w = 0;
                limit = rest.max(1);
            }
            cur.push_str(g);
            w += gw;
        }
        if !cur.is_empty() {
            line.push(seg(cur, &s.style));
        }
    }
    lines.push(line);
    lines
}

/// Cut segments to at most `width` cells (a last-resort guard; layout should never need it).
pub fn truncate_segments(segs: &[Segment], width: usize) -> Vec<Segment> {
    let mut out = Vec::new();
    let mut w = 0;
    for s in segs {
        let sw = text_width(&s.text);
        if w + sw <= width {
            out.push(s.clone());
            w += sw;
            continue;
        }
        let mut cur = String::new();
        for (g, gw) in graphemes(&s.text) {
            if w + gw > width {
                break;
            }
            cur.push_str(g);
            w += gw;
        }
        if !cur.is_empty() {
            out.push(seg(cur, &s.style));
        }
        break;
    }
    out
}

/// Expand tabs to the next multiple of `size`; the column starts over at each line break.
pub fn expand_tabs(s: &str, size: usize) -> String {
    if !s.contains('\t') {
        return s.to_string();
    }
    let mut out = String::new();
    let mut col = 0;
    for (g, w) in graphemes(s) {
        if g == "\t" {
            let n = size - (col % size);
            out.push_str(&" ".repeat(n));
            col += n;
        } else if g == "\n" {
            out.push('\n');
            col = 0;
        } else {
            out.push_str(g);
            col += w;
        }
    }
    out
}

/// Fit plain text into `width` cells, ending with '…' when it had to be cut.
pub fn fit_text(s: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if text_width(s) <= width {
        return s.to_string();
    }
    let mut out = String::new();
    let mut w = 0;
    for (g, gw) in graphemes(s) {
        if w + gw > width - 1 {
            break;
        }
        out.push_str(g);
        w += gw;
    }
    out.push('…');
    out
}

/// Fit plain text into `width` cells keeping its end, starting with '…' when it had to be cut.
pub fn fit_tail(s: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if text_width(s) <= width {
        return s.to_string();
    }
    let gs = graphemes(s);
    let mut kept: Vec<&str> = Vec::new();
    let mut w = 0;
    for (g, gw) in gs.iter().rev() {
        if w + gw > width - 1 {
            break;
        }
        kept.push(g);
        w += gw;
    }
    kept.reverse();
    format!("…{}", kept.concat())
}

/// Every run of whitespace as one space, trimmed (as JavaScript's `replace(/\s+/g, ' ').trim()`).
pub fn collapse_whitespace(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths_count_wide_and_combining_characters() {
        assert_eq!(text_width("abc"), 3);
        assert_eq!(text_width("日本"), 4);
        assert_eq!(text_width("e\u{301}"), 1);
        assert_eq!(text_width("👍🏽"), 2);
        assert_eq!(text_width("│ "), 2);
    }

    #[test]
    fn sanitise_removes_controls_but_keeps_newlines_and_tabs() {
        assert_eq!(
            sanitise("a\x1b[31mb\u{202e}c\n\td\u{10eeee}"),
            "a[31mbc\n\td"
        );
    }

    #[test]
    fn split_by_width_never_splits_a_grapheme() {
        let lines = split_by_width(&[seg("日本語", &Style::PLAIN)], 3, 3);
        let texts: Vec<String> = lines
            .iter()
            .map(|l| l.iter().map(|s| s.text.as_str()).collect())
            .collect();
        assert_eq!(texts, ["日", "本", "語"]);
    }

    #[test]
    fn an_overlay_background_replaces_a_raw_one() {
        let tint = Style {
            bg_sgr: Some("48;2;1;2;3".into()),
            ..Style::PLAIN
        };
        let search = Style {
            bg: Some(3),
            ..Style::PLAIN
        };
        let shown = tint.merge(&search);
        assert_eq!((shown.bg, shown.bg_sgr), (Some(3), None));
        let kept = tint.merge(&Style {
            bold: true,
            ..Style::PLAIN
        });
        assert_eq!(kept.bg_sgr.as_deref(), Some("48;2;1;2;3"));
    }

    #[test]
    fn styled_runs_close_with_a_reset() {
        let bold = Style {
            bold: true,
            ..Style::PLAIN
        };
        let out = render_segments(
            &[seg("a", &bold), seg("b", &bold), seg("c", &Style::PLAIN)],
            true,
        );
        assert_eq!(out, "\x1b[1mab\x1b[0mc");
    }
}
