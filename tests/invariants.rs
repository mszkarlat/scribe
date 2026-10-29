// Layout invariants over the fixtures and the CommonMark and GFM spec corpora: no text the parser
// produced is dropped, no line is wider than the layout, and every styled line closes its style.
mod common;

use common::{fixture_files, fixtures_dir, read_fixture, render};
use scribe_md::document::{Block, Inline, parse_markdown};
use scribe_md::layout::{Line, LineKind};
use scribe_md::style::text::text_width;
use std::collections::BTreeMap;

fn inline_texts(nodes: &[Inline], out: &mut Vec<String>) {
    for n in nodes {
        match n {
            Inline::Text(t) | Inline::Code(t) | Inline::Html(t) | Inline::Deep(t) => {
                out.push(t.clone())
            }
            Inline::Emphasis(c)
            | Inline::Strong(c)
            | Inline::Delete(c)
            | Inline::Link { children: c, .. } => inline_texts(c, out),
            Inline::Image { .. } | Inline::Break | Inline::FootnoteRef(_) => {}
        }
    }
}

/// Every text value the parser produced, as it must appear in the output.
fn text_values(blocks: &[Block], out: &mut Vec<String>) {
    for b in blocks {
        match b {
            Block::Paragraph { inlines, .. } | Block::Heading { inlines, .. } => {
                inline_texts(inlines, out)
            }
            Block::Code { value, .. }
            | Block::Html { value, .. }
            | Block::FrontMatter { value, .. } => out.push(value.clone()),
            Block::Deep { text, .. } => out.push(text.clone()),
            Block::Table { rows, .. } => {
                for cell in rows.iter().flatten() {
                    inline_texts(cell, out);
                }
            }
            Block::BlockQuote { children, .. } | Block::FootnoteDefinition { children, .. } => {
                text_values(children, out)
            }
            Block::List { items, .. } => {
                for item in items {
                    text_values(&item.children, out);
                }
            }
            Block::ThematicBreak { .. } => {}
        }
    }
}

/// Without whitespace and the frame and marker characters layout puts between pieces of a text.
fn norm(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '│' | '↳' | '▌'))
        .collect()
}

/// GFM alert markers are rendered as a title ("[!NOTE]" → "NOTE").
fn without_alert_marker(s: &str) -> String {
    for kind in ["NOTE", "TIP", "IMPORTANT", "WARNING", "CAUTION"] {
        if let Some(rest) = s.strip_prefix(&format!("[!{kind}]")) {
            return format!("{kind}{rest}");
        }
    }
    s.to_string()
}

/// The rendered text as one searchable pool. Table cells may wrap across rows, so each table's
/// lines are split on the column border and re-joined column by column first.
fn output_pool(lines: &[Line]) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut tables: BTreeMap<u32, Vec<Vec<String>>> = BTreeMap::new();
    for l in lines {
        let visible = l.render(false);
        let Some(block) = l.block.filter(|_| l.kind == LineKind::Table) else {
            parts.push(visible);
            continue;
        };
        let table = tables.entry(block).or_default();
        for (i, col) in visible.split('│').enumerate() {
            if table.len() <= i {
                table.push(Vec::new());
            }
            table[i].push(col.to_string());
        }
    }
    for table in tables.values() {
        for col in table {
            parts.push(col.concat());
        }
    }
    norm(&parts.join("\n"))
}

/// The last SGR sequence (`ESC [ digits/semicolons m`) in a line.
fn last_sgr(text: &str) -> Option<&str> {
    let start = text.rfind("\x1b[")?;
    let rest = &text[start + 2..];
    let len = rest.find(|c: char| !(c.is_ascii_digit() || c == ';'))?;
    if rest.as_bytes()[len] != b'm' {
        return None;
    }
    Some(&text[start..start + 2 + len + 1])
}

fn check(source: &str, width: usize) -> Vec<String> {
    let lines = render(source, width);
    let mut problems = Vec::new();
    let pool = output_pool(&lines);
    let mut values = Vec::new();
    text_values(&parse_markdown(source).blocks, &mut values);
    for value in values {
        for word in without_alert_marker(&value).split_whitespace() {
            let w = norm(word);
            if !w.is_empty() && !pool.contains(&w) {
                problems.push(format!("missing {word:?} at width {width}"));
            }
        }
    }
    for l in &lines {
        let visible = l.render(false);
        if text_width(&visible) > width {
            problems.push(format!("too wide at {width}: {visible}"));
        }
        if l.width != text_width(&visible) {
            problems.push(format!(
                "width {} but {} measured: {visible}",
                l.width,
                text_width(&visible)
            ));
        }
        let text = l.render(true);
        if text.contains("\x1b[") && last_sgr(&text) != Some("\x1b[0m") {
            problems.push(format!("style not closed: {text:?}"));
        }
    }
    problems
}

fn spec_examples(file: &str) -> Vec<String> {
    let text = std::fs::read_to_string(fixtures_dir().join(file)).expect("spec corpus");
    let examples: Vec<serde_json::Value> = serde_json::from_str(&text).expect("spec json");
    examples
        .iter()
        .map(|e| e["markdown"].as_str().expect("markdown field").to_string())
        .collect()
}

#[test]
fn fixtures_keep_their_text_and_width() {
    let mut problems = Vec::new();
    for name in fixture_files() {
        for width in [40, 80, 120] {
            problems.extend(
                check(&read_fixture(&name), width)
                    .into_iter()
                    .map(|p| format!("{name}: {p}")),
            );
        }
    }
    assert!(problems.is_empty(), "{problems:#?}");
}

#[test]
fn commonmark_and_gfm_examples_keep_their_text_and_width() {
    let mut problems = Vec::new();
    for file in ["commonmark-spec.json", "gfm-spec.json"] {
        for (i, example) in spec_examples(file).iter().enumerate() {
            for width in [40, 80] {
                problems.extend(
                    check(example, width)
                        .into_iter()
                        .map(|p| format!("{file} #{}: {p}", i + 1)),
                );
            }
        }
    }
    assert!(
        problems.is_empty(),
        "{} problems: {:#?}",
        problems.len(),
        &problems[..problems.len().min(20)]
    );
}
