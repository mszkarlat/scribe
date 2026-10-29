// The document's headings, from the line model, for the outline box and `[` / `]`.
use crate::layout::Line;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Heading {
    pub line: usize,
    pub level: u8,
    pub text: String,
}

pub fn headings(lines: &[Line]) -> Vec<Heading> {
    lines
        .iter()
        .enumerate()
        .filter_map(|(i, l)| {
            l.heading.as_ref().map(|h| Heading {
                line: i,
                level: h.level,
                text: h.text.clone(),
            })
        })
        .collect()
}

/// The section the reader is in: the last heading at or above line `top`.
pub fn current_heading(hs: &[Heading], top: usize) -> Option<usize> {
    hs.iter().rposition(|h| h.line <= top)
}

/// The nearest heading above line `top` (strictly).
pub fn prev_heading(hs: &[Heading], top: usize) -> Option<&Heading> {
    hs.iter().rev().find(|h| h.line < top)
}

/// The nearest heading below line `top` (strictly).
pub fn next_heading(hs: &[Heading], top: usize) -> Option<&Heading> {
    hs.iter().find(|h| h.line > top)
}

/// A GitHub-style anchor slug: lower case, punctuation dropped, spaces to hyphens.
pub fn slug(text: &str) -> String {
    text.to_lowercase()
        .trim()
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace() || *c == '_' || *c == '-')
        .map(|c| if c.is_whitespace() { '-' } else { c })
        .collect()
}

/// The anchor id of each heading as GitHub makes them: the slug, with `-1`, `-2`… on repeats.
pub fn anchor_ids(hs: &[Heading]) -> Vec<String> {
    let mut seen: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    hs.iter()
        .map(|h| {
            let s = slug(&h.text);
            let n = seen.entry(s.clone()).or_insert(0);
            let id = if *n > 0 { format!("{s}-{n}") } else { s };
            *n += 1;
            id
        })
        .collect()
}

/// "3 headings", "1 heading", "no headings".
pub fn heading_count(n: usize) -> String {
    match n {
        0 => "no headings".to_string(),
        1 => "1 heading".to_string(),
        n => format!("{n} headings"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_and_repeats_follow_github() {
        assert_eq!(slug("Third section!"), "third-section");
        let hs = [
            Heading {
                line: 0,
                level: 1,
                text: "Intro".into(),
            },
            Heading {
                line: 5,
                level: 2,
                text: "Intro".into(),
            },
        ];
        assert_eq!(anchor_ids(&hs), ["intro", "intro-1"]);
    }
}
