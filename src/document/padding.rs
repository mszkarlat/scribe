// How many empty cells comrak would add to a document's tables. GFM fills every row out to the
// header's columns, and comrak makes a node of each cell it fills in (it caps that only per table,
// at 500,000): a 250-column header over 2,000 rows of `|b|` is 9 KB of source and half a million
// nodes. A source has at most as many real cells as bytes; only these filled-in ones multiply.

/// Past this many filled-in cells a document's tables are read as text. A real table leaves out
/// a cell here and there (a 50-column table with 2,000 one-cell rows stays under it); at the
/// limit comrak's nodes take about 20 MB and the whole file shows in under 0.05 s and 110 MB,
/// where the 14 million of a 250 KB file took 3 GB and 17 s.
pub const MAX_TABLE_PADDING: usize = 100_000;

/// At least as many cells as comrak fills in for `source`, as it reaches comrak (newlines `\n`).
///
/// A table runs from its delimiter row (`|---|:-:|`) to the next blank line: spaces and tabs
/// alone, as comrak has it (a lone NBSP is a row). Every other line after a delimiter row is
/// counted as a row, short of the most columns of any delimiter row since the last blank line by
/// the fewest cells comrak can find in it. Lines that are not rows (a quote's own blank line, a
/// heading) count too, so the bound never falls short. A delimiter row is never the first line of
/// a list item (its header comes first), so only spaces, tabs and `>` can come before it.
pub fn padding_bound(source: &str) -> usize {
    let mut total: usize = 0;
    // The most columns of a delimiter row since the last blank line; 0 outside a table.
    let mut columns: usize = 0;
    for line in source.split('\n') {
        if line.trim_matches([' ', '\t']).is_empty() {
            columns = 0;
            continue;
        }
        let rest = line.trim_start_matches([' ', '\t', '>']);
        // A delimiter row may also be a row of the table above it.
        total = total.saturating_add(columns.saturating_sub(fewest_cells(rest)));
        if let Some(count) = delimiter_columns(rest) {
            columns = columns.max(count);
        }
    }
    total
}

/// The cells of a delimiter row: `|`-separated parts of hyphens with an optional colon each side,
/// spaces around. None for any other line.
fn delimiter_columns(line: &str) -> Option<usize> {
    let delimiter_char = |c: char| matches!(c, '|' | '-' | ':' | ' ' | '\t' | '\x0b' | '\x0c');
    if !line.chars().all(delimiter_char) {
        return None;
    }
    let count = line.split('|').filter(|part| part.contains('-')).count();
    if count == 0 {
        return None;
    }
    Some(count)
}

/// The fewest cells comrak can split `line` into: one per `|` that no `\` escapes, less one for the
/// pipes at either end, and never less than one. A `\\|` counts as escaped, which only lowers it.
fn fewest_cells(line: &str) -> usize {
    let mut pipes: usize = 0;
    let mut previous = ' ';
    for c in line.chars() {
        if c == '|' && previous != '\\' {
            pipes += 1;
        }
        previous = c;
    }
    pipes.saturating_sub(1).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use comrak::nodes::NodeValue;
    use comrak::{Arena, Options, parse_document};

    /// Table cells comrak makes with no content: the filled-in ones (the shapes below write none
    /// empty themselves).
    fn empty_cells(source: &str) -> usize {
        let mut options = Options::default();
        options.extension.table = true;
        let arena = Arena::new();
        let root = parse_document(&arena, source, &options);
        root.descendants()
            .filter(|node| {
                matches!(node.data.borrow().value, NodeValue::TableCell)
                    && node.first_child().is_none()
            })
            .count()
    }

    fn wide_table(prefix: &str, row: &str, rows: usize) -> String {
        let header = format!("{prefix}|{}\n", "a|".repeat(40));
        let delimiter = format!("{prefix}|{}\n", "-|".repeat(40));
        let body = format!("{prefix}{row}\n").repeat(rows);
        format!("{header}{delimiter}{body}")
    }

    #[test]
    fn bounds_the_cells_comrak_fills_in_however_the_table_is_nested_or_its_rows_written() {
        let shapes = [
            wide_table("", "|b|", 50),
            wide_table("> ", "|b|", 50),
            wide_table("> > ", "b", 50),
            wide_table("", "b", 50),
            wide_table("", r"|b\|c|", 50),
            wide_table("", r"|b\\|c|", 50),
            format!("- item\n{}", wide_table("  ", "|b|", 50)),
            format!("1. a\n\n   > x\n{}", wide_table("   > ", "|b", 50)),
            format!(
                "{}\n{}",
                wide_table("", "|b|c|d|", 20),
                wide_table("", "b", 20)
            ),
            // Rows of whitespace that is not a space or tab.
            wide_table("", "\u{a0}", 50),
            wide_table("", "\u{3000}", 50),
            wide_table("> ", "\u{a0}", 50),
            // Rows that look like delimiter rows, and a narrower table's rows read by a wider one.
            wide_table("", "|-|", 30),
            format!("| x | y |\n|---|---|\n{}", wide_table("", "|b|", 30)),
        ];
        for shape in &shapes {
            let filled = empty_cells(shape);
            assert!(filled > 0, "no table in {shape:?}");
            assert!(padding_bound(shape) >= filled, "{shape:?}");
        }
    }

    #[test]
    fn counts_nothing_for_full_rows_or_text_without_tables() {
        let full = format!("| a | b |\n|---|:-:|\n{}", "| 1 | 2 |\n".repeat(1000));
        assert_eq!(padding_bound(&full), 0);
        assert_eq!(padding_bound("Title\n-----\nsome text\n\n---\nmore\n"), 0);
        assert_eq!(
            padding_bound("| a | b | c |\n|---|---|---|\n| 1 |\n\nafter\n"),
            2
        );
    }
}
