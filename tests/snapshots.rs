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
            let lines = render(&read_fixture(&name), width, false);
            let actual: String = lines
                .iter()
                .map(|l| l.text.as_str())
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
