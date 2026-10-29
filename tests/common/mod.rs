// Shared by the integration tests: fixtures and rendering. The fixtures stay in ts/test/fixtures
// while the TypeScript reference exists (PLAN.md §6), so both implementations read the same files.
#![allow(dead_code)]

use std::path::PathBuf;

use scribe_md::document::parse_markdown;
use scribe_md::layout::{LayoutOptions, Line, layout};

pub fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("ts/test/fixtures")
}

/// The markdown fixtures, sorted by name.
pub fn fixture_files() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(fixtures_dir())
        .expect("fixtures dir")
        .map(|e| {
            e.expect("dir entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .filter(|n| n.ends_with(".md"))
        .collect();
    names.sort();
    names
}

pub fn read_fixture(name: &str) -> String {
    std::fs::read_to_string(fixtures_dir().join(name)).expect("fixture")
}

pub fn render(source: &str, width: usize, color: bool) -> Vec<Line> {
    layout(&parse_markdown(source), &LayoutOptions::new(width, color))
}

/// Remove CSI sequences (`ESC [ … letter`), for comparing rendered text.
pub fn strip_ansi(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' || chars.peek() != Some(&'[') {
            out.push(c);
            continue;
        }
        chars.next();
        for d in chars.by_ref() {
            if d.is_ascii_alphabetic() {
                break;
            }
        }
    }
    out
}
