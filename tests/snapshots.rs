// Recorded renders: every markdown fixture at three widths, one colour render, a code file and
// two diagram listings must come out byte for byte as stored in tests/snapshots/.
// After an intended change, record them again with `SCRIBE_UPDATE_SNAPSHOTS=1 cargo test --test snapshots`
// and review the diff.
mod common;

use std::path::PathBuf;

use common::{fixture_files, read_fixture, render};

fn snapshot_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/snapshots")
}

fn updating() -> bool {
    std::env::var_os("SCRIBE_UPDATE_SNAPSHOTS").is_some()
}

/// Compare `actual` with the stored snapshot `name`, or store it when updating.
/// Returns a description of the mismatch, if any.
fn check(name: &str, actual: &str) -> Option<String> {
    let path = snapshot_dir().join(format!("{name}.txt"));
    if updating() {
        std::fs::create_dir_all(snapshot_dir()).expect("snapshot dir");
        std::fs::write(&path, actual).expect("write snapshot");
        return None;
    }
    let expected = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "no snapshot {} ({e}); record it with SCRIBE_UPDATE_SNAPSHOTS=1",
            path.display()
        )
    });
    if actual == expected {
        return None;
    }
    Some(name.to_string())
}

#[test]
fn plain_renders_match_the_snapshots() {
    let mut failures = Vec::new();
    let mut checked = 0;
    for name in fixture_files() {
        for width in [40, 80, 120] {
            let actual = render(&read_fixture(&name), width)
                .iter()
                .map(|l| l.render(false))
                .collect::<Vec<_>>()
                .join("\n");
            checked += 1;
            failures.extend(check(&format!("{name}@{width}"), &actual));
        }
    }
    assert!(checked > 0, "no fixtures found");
    assert!(
        failures.is_empty(),
        "renders differ from the snapshots: {failures:#?}"
    );
}

#[test]
fn a_shell_script_is_shown_whole_as_code() {
    use scribe::document::parse_file;
    use scribe::layout::{LayoutOptions, layout};

    let source = read_fixture("code/script.sh");
    let doc = parse_file(std::path::Path::new("script.sh"), &source, |ext| {
        ext == "sh"
    });
    let rows: Vec<String> = layout(&doc, &LayoutOptions::new(80))
        .iter()
        .map(|l| l.render(false))
        .collect();
    assert_eq!(check("script.sh@80", &rows.join("\n")), None);
    assert!(!rows.iter().any(|r| r.contains('━')), "no heading rules");
    assert!(
        !rows.iter().any(|r| r.contains(['╭', '╰', '│'])),
        "no frame"
    );
    assert_eq!(rows.iter().filter(|r| r.contains("    git")).count(), 1);
}

#[test]
fn the_colour_render_matches_the_snapshot() {
    use scribe::document::parse_markdown;
    use scribe::highlight::Highlighter;
    use scribe::layout::{Highlighted, LayoutOptions, layout};
    use std::sync::Arc;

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
    assert_eq!(check("architecture.md@80.colour", &actual.join("\n")), None);
}

/// The architecture fixture's mermaid fences, in order: C4 context, C4 container, state.
fn architecture_fences() -> Vec<String> {
    let text = read_fixture("architecture.md");
    let mut out = Vec::new();
    let mut rest = text.as_str();
    while let Some(i) = rest.find("```mermaid\n") {
        let body = &rest[i + "```mermaid\n".len()..];
        let end = body.find("```").expect("closed fence");
        out.push(body[..end].to_string());
        rest = &body[end..];
    }
    out
}

fn listing_text(source: &str) -> String {
    let listing = scribe::diagram::fallback::diagram_listing(source).expect("a listing");
    listing
        .lines
        .iter()
        .map(|l| l.iter().map(|s| s.text.as_str()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn diagram_listings_match_the_snapshots() {
    let fences = architecture_fences();
    assert_eq!(fences.len(), 3, "the fixture has three diagrams");
    let state = listing_text(&fences[2]);
    assert_eq!(check("listing-state", &state), None);
    let c4 = listing_text(&fences[1]);
    assert_eq!(check("listing-c4-container", &c4), None);
    assert!(
        c4.contains("Lay_R(api, sched)"),
        "unknown macros listed: {c4}"
    );
    let flow = listing_text(
        "graph LR\n  a[Start] --> b{Choice}\n  b -->|yes| c\n  subgraph g[Group]\n    c\n  end",
    );
    assert!(flow.contains("a → b"), "{flow}");
    let seq = listing_text(
        "sequenceDiagram\n  participant A as Alice\n  A->>B: hello\n  B-->>A: hi back",
    );
    for want in ["A  (Alice)", "A → B  hello", "B ⇢ A  hi back"] {
        assert!(seq.contains(want), "{seq}");
    }
}
