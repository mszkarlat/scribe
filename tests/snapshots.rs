// Parity with the TypeScript renderer: every plain snapshot in ts/test/__snapshots__ must come out
// byte for byte, except the cases in tests/snapshots/accepted/, where the Rust output is the
// expectation and DIVERGENCES.md says why.
mod common;

use std::collections::BTreeMap;
use std::path::PathBuf;

use common::{fixture_files, read_fixture, render};

/// `exports[`snapshots > NAME @W 1`] = `…`;` entries of a vitest snapshot file, unescaped.
fn read_vitest_snapshots(path: &str) -> BTreeMap<String, String> {
    let text = std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(path))
        .expect("snapshot file");
    let mut out = BTreeMap::new();
    let mut rest = text.as_str();
    while let Some(start) = rest.find("exports[`") {
        rest = &rest[start + "exports[`".len()..];
        let key_end = rest.find("`] = `").expect("snapshot key");
        let key = rest[..key_end].to_string();
        rest = &rest[key_end + "`] = `".len()..];
        // The value runs to the first backtick not escaped by a backslash.
        let mut value = String::new();
        let mut chars = rest.char_indices();
        let mut end = rest.len();
        while let Some((i, c)) = chars.next() {
            match c {
                '\\' => {
                    if let Some((_, escaped)) = chars.next() {
                        value.push(escaped);
                    }
                }
                '`' => {
                    end = i;
                    break;
                }
                _ => value.push(c),
            }
        }
        rest = &rest[end..];
        out.insert(key, value);
    }
    out
}

/// A string snapshot is stored as `\n"VALUE"\n`.
fn snapshot_string(stored: &str) -> &str {
    stored
        .strip_prefix("\n\"")
        .and_then(|s| s.strip_suffix("\"\n"))
        .expect("a string snapshot")
}

fn accepted_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/snapshots/accepted")
}

#[test]
fn plain_renders_match_the_typescript_snapshots() {
    let snapshots = read_vitest_snapshots("ts/test/__snapshots__/snapshots.test.ts.snap");
    let mut failures = Vec::new();
    let mut checked = 0;
    for name in fixture_files() {
        for width in [40, 80, 120] {
            let key = format!("snapshots > {name} @{width} 1");
            let stored = snapshots
                .get(&key)
                .unwrap_or_else(|| panic!("no TS snapshot {key}"));
            let lines = render(&read_fixture(&name), width);
            let actual: String = lines
                .iter()
                .map(|l| l.render(false))
                .collect::<Vec<_>>()
                .join("\n");
            let accepted = accepted_dir().join(format!("{name}@{width}.txt"));
            let expected = match std::fs::read_to_string(&accepted) {
                Ok(text) => text,
                Err(_) => snapshot_string(stored).to_string(),
            };
            checked += 1;
            if actual != expected {
                failures.push(key);
            }
        }
    }
    assert!(checked > 0, "no fixtures found");
    assert!(
        failures.is_empty(),
        "renders differ from the snapshots: {failures:#?}"
    );
}

/// Remove SGR sequences.
fn plain(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find("\x1b[") {
        out.push_str(&rest[..i]);
        let after = &rest[i + 2..];
        let end = after.find('m').map(|m| m + 1).unwrap_or(after.len());
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

#[test]
fn the_colour_render_matches_the_typescript_snapshot_outside_mermaid() {
    use scribe_md::document::parse_markdown;
    use scribe_md::highlight::Highlighter;
    use scribe_md::layout::{Highlighted, LayoutOptions, layout};
    use std::sync::Arc;

    let snapshots = read_vitest_snapshots("ts/test/__snapshots__/snapshots.test.ts.snap");
    let expected =
        snapshot_string(&snapshots["snapshots > architecture.md @80 with colour 1"]).to_string();
    let highlighter = Highlighter::new();
    let highlight = |code: &str, lang: &str| -> Option<Highlighted> {
        highlighter.highlight(code, lang)?.ok().map(Arc::new)
    };
    let options = LayoutOptions {
        highlight: Some(&highlight),
        ..LayoutOptions::new(80)
    };
    let lines = layout(&parse_markdown(&read_fixture("architecture.md")), &options);
    let actual: Vec<String> = lines.iter().map(|l| l.render(true)).collect();
    let expected: Vec<&str> = expected.split('\n').collect();
    assert_eq!(actual.len(), expected.len());
    // two-face has no mermaid grammar, so mermaid fences are plain (DIVERGENCES.md): compared as text.
    let mut in_mermaid = false;
    for (a, e) in actual.iter().zip(&expected) {
        if plain(e).contains("╭─ mermaid") {
            in_mermaid = true;
        }
        if in_mermaid {
            assert_eq!(plain(a), plain(e));
        } else {
            assert_eq!(a, e);
        }
        if in_mermaid && plain(e).contains('╰') {
            in_mermaid = false;
        }
    }
}
