// The source line numbers beside the document (`L`) and the row a `:N` jump lands on. The column
// is drawn outside the laid-out rows, so no cell position in a `Line` depends on it.
use crate::layout::Line;
use crate::nav::anchor::{Anchor, exact_lines, top_for};

/// Cells around the digits: one space before them, then a space and the bar.
const CHROME: usize = 3;
/// The fewest digits the column holds, so files under 10,000 lines line their text up alike.
const MIN_DIGITS: usize = 4;
/// The narrowest document column the numbers may leave.
const MIN_TEXT_COLS: usize = 20;
/// The most digits `:` takes: no line number is longer, and it always parses.
pub const MAX_GOTO_DIGITS: usize = 12;

/// How many lines `source` has, counting a lone carriage return as a line end as the markdown
/// parser does, so a number never outgrows the column.
pub fn line_count(source: &str) -> usize {
    let bytes = source.as_bytes();
    let mut count = 0;
    for (i, byte) in bytes.iter().enumerate() {
        let lone_return = *byte == b'\r' && bytes.get(i + 1) != Some(&b'\n');
        if *byte == b'\n' || lone_return {
            count += 1;
        }
    }
    let unterminated = bytes.last().is_some_and(|b| *b != b'\n' && *b != b'\r');
    count + usize::from(unterminated)
}

/// The column's width for a file of `total` lines in a pane `pane` cells wide, at least
/// `MIN_DIGITS` digits; 0 when the text would be left too narrow.
pub fn gutter_cols(total: usize, pane: usize) -> usize {
    let digits = total.to_string().len().max(MIN_DIGITS);
    let cols = digits + CHROME;
    if pane < cols + MIN_TEXT_COLS {
        return 0;
    }
    cols
}

/// The number each row shows: its source line on the first row of that line, None on a wrapped
/// row, the later rows of a paragraph, and rows with no source line.
pub fn row_numbers(lines: &[Line]) -> Vec<Option<usize>> {
    let exact = exact_lines(lines);
    let mut previous = None;
    let mut numbers = Vec::with_capacity(exact.len());
    for line in exact {
        let repeated = line.is_some() && line == previous;
        numbers.push(if repeated { None } else { line });
        previous = line;
    }
    numbers
}

/// One row of the column, `cols` cells wide.
pub fn gutter_text(number: Option<usize>, cols: usize) -> String {
    let digits = cols.saturating_sub(CHROME);
    match number {
        Some(number) => format!(" {number:>digits$} │"),
        None => format!(" {:digits$} │", ""),
    }
}

/// The row source line `line` starts on: inside a merged paragraph its block's first row, on a
/// blank line the next row with text, past the end the last row.
pub fn row_of_line(lines: &[Line], line: usize) -> usize {
    let anchor = Anchor {
        line: line.max(1),
        row: 0,
        rows: 1,
        lead: 0,
    };
    top_for(lines, &anchor)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{parse_code, parse_markdown};
    use crate::layout::{LayoutOptions, layout};

    #[test]
    fn counts_lines_with_any_line_ending() {
        assert_eq!(line_count(""), 0);
        assert_eq!(line_count("a"), 1);
        assert_eq!(line_count("a\nb\n"), 2);
        assert_eq!(line_count("a\r\nb"), 2);
        assert_eq!(line_count("a\rb\r"), 2);
    }

    #[test]
    fn the_column_holds_four_digits_or_the_longest_number_and_gives_way_in_a_narrow_pane() {
        assert_eq!(gutter_cols(0, 80), 7);
        assert_eq!(gutter_cols(44, 80), 7);
        assert_eq!(gutter_cols(2_246, 80), 7);
        assert_eq!(gutter_cols(12_345, 80), 8);
        assert_eq!(gutter_cols(44, 27), 7);
        assert_eq!(gutter_cols(44, 26), 0);
        assert_eq!(gutter_text(Some(7), 7), "    7 │");
        assert_eq!(gutter_text(None, 7), "      │");
    }

    #[test]
    fn a_wrapped_code_line_is_numbered_once() {
        let source = format!("short\n{}\nend\n", "long ".repeat(10));
        let lines = layout(&parse_code(&source, "text"), &LayoutOptions::new(20));
        let shown: Vec<usize> = row_numbers(&lines).into_iter().flatten().collect();
        assert!(lines.len() > 3);
        assert_eq!(shown, [1, 2, 3]);
    }

    #[test]
    fn a_paragraph_shows_its_first_source_line_and_a_jump_inside_it_lands_on_it() {
        let lines = layout(
            &parse_markdown("# T\n\none\ntwo\n\nnext\n"),
            &LayoutOptions::new(40),
        );
        let shown: Vec<usize> = row_numbers(&lines).into_iter().flatten().collect();
        assert_eq!(shown, [1, 3, 6]);
        let paragraph = row_of_line(&lines, 3);
        assert_eq!(row_of_line(&lines, 4), paragraph);
        assert_eq!(row_of_line(&lines, 0), row_of_line(&lines, 1));
        assert_eq!(row_of_line(&lines, 999), lines.len() - 1);
    }
}
