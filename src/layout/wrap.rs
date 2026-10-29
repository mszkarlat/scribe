// Width-aware wrapping of styled segments.
use crate::style::text::{Segment, Style, seg, segments_width, split_by_width, text_width};

struct Atom<'a> {
    text: &'a str,
    style: &'a Style,
    width: usize,
    space: bool,
}

/// Segments as alternating runs of spaces and non-space text.
fn atomise(segs: &[Segment]) -> Vec<Atom<'_>> {
    let mut atoms = Vec::new();
    for s in segs {
        let text = s.text.as_str();
        let mut start = 0;
        while start < text.len() {
            let space = text.as_bytes()[start] == b' ';
            let len = text[start..]
                .find(|c: char| (c == ' ') != space)
                .unwrap_or(text.len() - start);
            let part = &text[start..start + len];
            let width = if space { part.len() } else { text_width(part) };
            atoms.push(Atom {
                text: part,
                style: &s.style,
                width,
                space,
            });
            start += len;
        }
    }
    atoms
}

/// Word-wrap one paragraph of segments to `width` columns. A `\n` in a segment forces a line
/// break. Leading spaces of wrapped lines are dropped.
pub fn wrap_segments(segs: &[Segment], width: usize) -> Vec<Vec<Segment>> {
    let width = width.max(1);
    let mut paragraphs: Vec<Vec<Segment>> = vec![Vec::new()];
    for s in segs {
        for (i, piece) in s.text.split('\n').enumerate() {
            if i > 0 {
                paragraphs.push(Vec::new());
            }
            if !piece.is_empty() {
                let last = paragraphs.len() - 1;
                paragraphs[last].push(seg(piece, &s.style));
            }
        }
    }
    let mut out = Vec::new();
    for para in &paragraphs {
        out.extend(wrap_paragraph(para, width));
    }
    out
}

fn to_segments(atoms: &[Atom<'_>]) -> Vec<Segment> {
    atoms.iter().map(|a| seg(a.text, a.style)).collect()
}

fn wrap_paragraph(segs: &[Segment], width: usize) -> Vec<Vec<Segment>> {
    let atoms = atomise(segs);
    let mut lines: Vec<Vec<Segment>> = Vec::new();
    let mut line: Vec<Segment> = Vec::new();
    let mut line_w = 0;
    let mut i = 0;
    while i < atoms.len() {
        // Gather optional spaces, then a word (consecutive non-space atoms).
        let space_start = i;
        let mut space_w = 0;
        while i < atoms.len() && atoms[i].space {
            space_w += atoms[i].width;
            i += 1;
        }
        let word_start = i;
        let mut word_w = 0;
        while i < atoms.len() && !atoms[i].space {
            word_w += atoms[i].width;
            i += 1;
        }
        let spaces = &atoms[space_start..word_start];
        let word = &atoms[word_start..i];
        // Trailing spaces are dropped.
        if word.is_empty() {
            break;
        }
        if line_w > 0 && line_w + space_w + word_w <= width {
            line.extend(to_segments(spaces));
            line.extend(to_segments(word));
            line_w += space_w + word_w;
            continue;
        }
        if line_w > 0 {
            lines.push(std::mem::take(&mut line));
        }
        if word_w > width {
            let mut parts = split_by_width(&to_segments(word), width, width);
            let last = parts.pop().unwrap_or_default();
            lines.extend(parts);
            line_w = segments_width(&last);
            line = last;
        } else {
            line.extend(to_segments(word));
            line_w = word_w;
        }
    }
    if !line.is_empty() || lines.is_empty() {
        lines.push(line);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(lines: &[Vec<Segment>]) -> Vec<String> {
        lines
            .iter()
            .map(|l| l.iter().map(|s| s.text.as_str()).collect())
            .collect()
    }

    #[test]
    fn wraps_at_spaces_and_drops_leading_spaces() {
        let lines = wrap_segments(&[seg("one two  three", &Style::PLAIN)], 7);
        assert_eq!(texts(&lines), ["one two", "three"]);
    }

    #[test]
    fn breaks_a_word_longer_than_the_width() {
        let lines = wrap_segments(&[seg("abcdefgh", &Style::PLAIN)], 3);
        assert_eq!(texts(&lines), ["abc", "def", "gh"]);
    }

    #[test]
    fn hard_breaks_start_a_line() {
        let lines = wrap_segments(&[seg("a\nb", &Style::PLAIN)], 10);
        assert_eq!(texts(&lines), ["a", "b"]);
    }
}
