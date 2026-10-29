// Numbered search results: every match carries its document-order number, drawn in the cells just
// before the match (the match itself stays readable), and typing that number jumps to it.
use super::changes::group_thousands;

/// More matches than this get no numbers: four-key labels would be slower than `n`, and noisier.
const MAX_NUMBERED: usize = 999;

/// Digits per label for `count` matches: 1 up to 9, 2 up to 99, 3 up to 999; 0 when unnumbered.
pub fn label_width(count: usize) -> usize {
    if count == 0 || count > MAX_NUMBERED {
        return 0;
    }
    count.to_string().len()
}

/// The label of match `index` (0-based) among `count`: zero-padded to the common width.
pub fn match_label(index: usize, count: usize) -> String {
    format!("{:0w$}", index + 1, w = label_width(count))
}

/// One match on a line: its document-order index and its cell range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineMatch {
    pub index: usize,
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placed {
    pub index: usize,
    pub start: usize,
    pub label: String,
}

/// Which labels to draw on one line. A label ends where its match starts. It is skipped (its
/// number stays valid to type) when it would start left of column 0, when any of its cells is off
/// screen (`visible`), or when it would cover a match or a label already placed; matches are
/// walked in document order, so the earlier match wins a conflict.
pub fn place_labels(
    matches: &[LineMatch],
    count: usize,
    visible: impl Fn(usize, usize) -> bool,
) -> Vec<Placed> {
    let w = label_width(count);
    if w == 0 {
        return Vec::new();
    }
    let mut sorted = matches.to_vec();
    sorted.sort_by_key(|m| m.index);
    let mut out: Vec<Placed> = Vec::new();
    for m in sorted {
        let Some(s) = m.start.checked_sub(w) else {
            continue;
        };
        let e = m.start;
        if !visible(s, e) {
            continue;
        }
        let hits_match = matches.iter().any(|o| o.start < e && s < o.end);
        let hits_label = out.iter().any(|p| p.start < e && s < p.start + w);
        if hits_match || hits_label {
            continue;
        }
        out.push(Placed {
            index: m.index,
            start: s,
            label: match_label(m.index, count),
        });
    }
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DigitResult {
    Pending(String),
    Jump(usize),
    Missing(String),
    Ignored,
}

/// Feed one digit to a partly typed label. The number is complete when it has the label width.
pub fn feed_digit(typed: &str, digit: char, count: usize) -> DigitResult {
    let w = label_width(count);
    if w == 0 || !digit.is_ascii_digit() {
        return DigitResult::Ignored;
    }
    let next = if typed.len() >= w {
        digit.to_string()
    } else {
        format!("{typed}{digit}")
    };
    if next.len() < w {
        return DigitResult::Pending(next);
    }
    let n: usize = next.parse().unwrap_or(0);
    if n < 1 || n > count {
        return DigitResult::Missing(next);
    }
    DigitResult::Jump(n - 1)
}

/// "" while numbers are shown; the reason when there are too many.
pub fn numbering_status(count: usize) -> String {
    if count > MAX_NUMBERED {
        format!("{} matches, too many to number", group_thousands(count))
    } else {
        String::new()
    }
}

/// A complete number with no such match.
pub fn missing_message(typed: &str, count: usize) -> String {
    if count == 1 {
        return format!("no match {typed}, there is only 1");
    }
    format!("no match {typed}, there are {}", group_thousands(count))
}

/// The status while a label is partly typed.
pub fn typing_prompt(typed: &str, count: usize) -> String {
    let w = label_width(count);
    format!(
        "go to match {typed}{}  Esc cancels the number",
        "_".repeat(w.saturating_sub(typed.len()))
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_sit_before_their_match_and_never_cover_one() {
        let matches = [
            LineMatch {
                index: 0,
                start: 1,
                end: 3,
            },
            LineMatch {
                index: 1,
                start: 3,
                end: 5,
            },
        ];
        let placed = place_labels(&matches, 2, |_, _| true);
        assert_eq!(
            placed,
            [Placed {
                index: 0,
                start: 0,
                label: "1".into()
            }]
        );
    }

    #[test]
    fn digits_jump_when_the_number_is_complete() {
        assert_eq!(feed_digit("", '4', 12), DigitResult::Pending("4".into()));
        assert_eq!(feed_digit("0", '4', 12), DigitResult::Jump(3));
        assert_eq!(feed_digit("", '7', 3), DigitResult::Missing("7".into()));
        assert_eq!(numbering_status(1200), "1,200 matches, too many to number");
        assert_eq!(
            typing_prompt("4", 120),
            "go to match 4__  Esc cancels the number"
        );
    }
}
