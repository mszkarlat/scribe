// Structured text listings for diagrams: always correct, never tangled box art. Shown with
// `--no-images`, on terminals without images, and when a render fails.
use std::collections::HashMap;

use crate::style::text::{Segment, Style, seg};
use crate::style::theme;

use super::c4::{C4Boundary, C4Element, C4Model, C4Shape, parse_c4};
use super::detect::{DiagramType, detect_diagram};
use super::service::MAX_SOURCE_CHARS;

pub struct Listing {
    pub title: String,
    pub lines: Vec<Vec<Segment>>,
}

fn head(s: impl Into<String>) -> Segment {
    seg(
        s,
        &Style {
            bold: true,
            ..Style::PLAIN
        },
    )
}

fn dim(s: impl Into<String>) -> Segment {
    seg(s, &theme::URL)
}

fn arrow(text: &str) -> Segment {
    seg(text, &theme::CODE_CONTINUATION)
}

fn plain(s: impl Into<String>) -> Segment {
    seg(s, &Style::PLAIN)
}

/// `s` padded with spaces to `width` characters.
/// `source`, or None when it is longer than a diagram is rendered.
fn within_cap(source: &str) -> Option<&str> {
    if source.chars().count() > MAX_SOURCE_CHARS {
        return None;
    }
    Some(source)
}

fn pad_end(s: &str, width: usize) -> String {
    format!("{s}{}", " ".repeat(width.saturating_sub(s.chars().count())))
}

/// A listing for the diagram, or None when its type has none (the source is shown instead), it
/// does not parse, or it is a flowchart or state diagram longer than a diagram is rendered:
/// listing those costs time quadratic in their size (mermaid-rs-renderer's parse included), on
/// the main thread at every layout. C4 and sequence listings are linear, so have no cap.
pub fn diagram_listing(source: &str) -> Option<Listing> {
    let detected = detect_diagram(source);
    match detected.kind {
        DiagramType::State => Some(Listing {
            title: "state diagram".into(),
            lines: state_listing(within_cap(source)?)?,
        }),
        DiagramType::Flowchart => Some(Listing {
            title: "flowchart".into(),
            lines: flowchart_listing(within_cap(source)?)?,
        }),
        DiagramType::C4 => {
            let kind = detected.c4_kind.unwrap_or_else(|| "C4".into());
            Some(Listing {
                title: format!("{kind} diagram"),
                lines: c4_listing(&parse_c4(source)),
            })
        }
        DiagramType::Sequence => Some(Listing {
            title: "sequence diagram".into(),
            lines: sequence_listing(source),
        }),
        _ => None,
    }
}

/// The graph mermaid-rs-renderer parses, nodes in the order the source names them.
fn parsed(source: &str) -> Option<(mermaid_rs_renderer::ir::Graph, Vec<String>)> {
    let graph = mermaid_rs_renderer::parse_mermaid(source).ok()?.graph;
    let mut order: Vec<(&String, &usize)> = graph.node_order.iter().collect();
    order.sort_by_key(|(_, i)| **i);
    let ids = order.into_iter().map(|(id, _)| id.clone()).collect();
    Some((graph, ids))
}

/// A start or end pseudo-state (`[*]`).
fn is_terminal_state(id: &str) -> bool {
    id.starts_with("__start") || id.starts_with("__end")
}

fn state_name(id: &str) -> String {
    if is_terminal_state(id) {
        "[*]".to_string()
    } else {
        id.to_string()
    }
}

fn state_listing(source: &str) -> Option<Vec<Vec<Segment>>> {
    let (g, ids) = parsed(source)?;
    let mut out: Vec<Vec<Segment>> = Vec::new();
    let has_edges = |id: &str| g.edges.iter().any(|e| e.from == id);
    let mut order: Vec<String> = ids.iter().filter(|id| has_edges(id)).cloned().collect();
    for e in &g.edges {
        if !order.contains(&e.from) {
            order.push(e.from.clone());
        }
    }
    let target_w = g
        .edges
        .iter()
        .map(|e| state_name(&e.to).chars().count())
        .max()
        .unwrap_or(0);
    for (i, id) in order.iter().enumerate() {
        if i > 0 {
            out.push(Vec::new());
        }
        let mut title = vec![head(state_name(id))];
        if let Some(node) = g.nodes.get(id)
            && node.label != *id
            && !is_terminal_state(id)
            && !node.label.is_empty()
        {
            title.push(dim(format!("  {}", node.label)));
        }
        out.push(title);
        for e in g.edges.iter().filter(|e| e.from == *id) {
            let mut row = vec![
                plain("  "),
                arrow(" → "),
                plain(pad_end(&state_name(&e.to), target_w)),
            ];
            if let Some(label) = e.label.as_deref().filter(|l| !l.is_empty()) {
                row.push(dim(format!("  {label}")));
            }
            out.push(row);
        }
    }
    let isolated: Vec<&String> = ids
        .iter()
        .filter(|id| {
            !is_terminal_state(id) && !g.edges.iter().any(|e| e.from == **id || e.to == **id)
        })
        .collect();
    if !isolated.is_empty() {
        out.push(Vec::new());
        out.push(vec![head("States without transitions")]);
        for id in isolated {
            let label = g
                .nodes
                .get(id)
                .map(|n| n.label.clone())
                .unwrap_or_else(|| id.clone());
            out.push(vec![plain(format!("  {label}"))]);
        }
    }
    Some(out)
}

fn flowchart_listing(source: &str) -> Option<Vec<Vec<Segment>>> {
    let (g, ids) = parsed(source)?;
    let mut out: Vec<Vec<Segment>> = Vec::new();
    let mut in_subgraph: Vec<String> = Vec::new();
    let node_row = |indent: &str, id: &str| {
        let mut row = vec![plain(format!("{indent}{id}"))];
        if let Some(n) = g.nodes.get(id).filter(|n| n.label != id) {
            row.push(dim(format!("  {}", n.label)));
        }
        row
    };
    for sg in &g.subgraphs {
        let title = if sg.label.is_empty() {
            sg.id.clone().unwrap_or_default()
        } else {
            sg.label.clone()
        };
        out.push(vec![plain(""), head(title)]);
        for id in &sg.nodes {
            in_subgraph.push(id.clone());
            out.push(node_row("  ", id));
        }
        out.push(Vec::new());
    }
    let rest: Vec<&String> = ids.iter().filter(|id| !in_subgraph.contains(id)).collect();
    if !rest.is_empty() {
        out.push(vec![head("Nodes")]);
        for id in rest {
            out.push(node_row("  ", id));
        }
        out.push(Vec::new());
    }
    out.push(vec![head("Edges")]);
    let w = g
        .edges
        .iter()
        .map(|e| e.from.chars().count())
        .max()
        .unwrap_or(0);
    for e in &g.edges {
        let mut row = vec![
            plain(format!("  {}", pad_end(&e.from, w))),
            arrow(" → "),
            plain(e.to.clone()),
        ];
        if let Some(label) = e.label.as_deref().filter(|l| !l.is_empty()) {
            row.push(dim(format!("  {label}")));
        }
        out.push(row);
    }
    Some(out)
}

fn kind_label(el: &C4Element) -> String {
    let mut parts = vec![el.kind.name()];
    match el.shape {
        C4Shape::Db => parts.push("db"),
        C4Shape::Queue => parts.push("queue"),
        C4Shape::Box => {}
    }
    if el.external {
        parts.push("external");
    }
    parts.join(", ")
}

fn c4_listing(model: &C4Model) -> Vec<Vec<Segment>> {
    let mut out: Vec<Vec<Segment>> = Vec::new();
    if let Some(title) = &model.title {
        out.push(vec![head(title.clone())]);
        out.push(Vec::new());
    }
    // Each boundary's elements and boundaries, gathered once (the last slot is the diagram's
    // top level), so the listing costs one pass however many there are. A boundary links to its
    // parent by position, never by alias (a source may repeat one), and a parent always comes
    // before its child: the boundaries are a tree, each listed once, where it is written.
    let top = model.boundaries.len();
    let mut elements_in: Vec<Vec<&C4Element>> = vec![Vec::new(); top + 1];
    for el in &model.elements {
        elements_in[el.boundary.unwrap_or(top)].push(el);
    }
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); top + 1];
    for (i, b) in model.boundaries.iter().enumerate() {
        children[b.parent.unwrap_or(top)].push(i);
    }
    // Boundaries nest without limit in an untrusted document: walked with a work stack, not
    // recursion. A boundary's heading comes first, then its elements, then its own boundaries.
    enum Work<'m> {
        Elements(usize, String),
        Heading(&'m C4Boundary, String),
    }
    let mut work = vec![Work::Elements(top, String::new())];
    while let Some(item) = work.pop() {
        match item {
            Work::Heading(b, indent) => {
                let kind = b
                    .kind
                    .as_ref()
                    .map(|t| format!("  [{t}]"))
                    .unwrap_or_else(|| "  [boundary]".into());
                out.push(vec![plain(indent), head(b.label.clone()), dim(kind)]);
            }
            Work::Elements(slot, indent) => {
                for el in &elements_in[slot] {
                    let tech = el
                        .tech
                        .as_ref()
                        .map(|t| format!(", {t}"))
                        .unwrap_or_default();
                    out.push(vec![
                        plain(indent.clone()),
                        head(el.label.clone()),
                        dim(format!("  ({}{tech})", kind_label(el))),
                    ]);
                    if let Some(desc) = &el.desc {
                        out.push(vec![plain(format!("{indent}  {desc}"))]);
                    }
                }
                for &child in children[slot].iter().rev() {
                    work.push(Work::Elements(child, format!("{indent}  ")));
                    work.push(Work::Heading(&model.boundaries[child], indent.clone()));
                }
            }
        }
    }
    if !model.rels.is_empty() {
        out.push(Vec::new());
        out.push(vec![head("Relationships")]);
        // An alias names the first element written with it.
        let mut labels: HashMap<&str, &str> = HashMap::new();
        for el in &model.elements {
            labels.entry(el.alias.as_str()).or_insert(el.label.as_str());
        }
        let name = |alias: &str| labels.get(alias).copied().unwrap_or(alias).to_string();
        let w = model
            .rels
            .iter()
            .map(|r| name(&r.from).chars().count())
            .max()
            .unwrap_or(0);
        for r in &model.rels {
            let text: Vec<String> = [r.label.clone(), r.tech.as_ref().map(|t| format!("[{t}]"))]
                .into_iter()
                .flatten()
                .filter(|t| !t.is_empty())
                .collect();
            let mut row = vec![
                plain(format!("  {}", pad_end(&name(&r.from), w))),
                arrow(if r.bidirectional { " ↔ " } else { " → " }),
                plain(name(&r.to)),
            ];
            if !text.is_empty() {
                row.push(dim(format!("  {}", text.join(" "))));
            }
            out.push(row);
        }
    }
    if !model.unknown.is_empty() {
        out.push(Vec::new());
        out.push(vec![head("Not understood")]);
        for u in &model.unknown {
            out.push(vec![dim(format!("  {u}"))]);
        }
    }
    out
}

/// An actor: words of letters, digits, `_`, `"` and `'`, separated by single spaces. The actor
/// and the rest of the line. Done by hand: a regex with two places to take the spaces
/// backtracked quadratically on a long line with no arrow.
fn take_actor(s: &str) -> Option<(&str, &str)> {
    let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '"' || c == '\'';
    let mut end = 0;
    loop {
        let word: usize = s[end..]
            .chars()
            .take_while(|&c| is_word(c))
            .map(char::len_utf8)
            .sum();
        if word == 0 {
            break;
        }
        end += word;
        // One space and another word continue the actor.
        let rest = &s[end..];
        if rest.starts_with(' ') && rest[1..].starts_with(is_word) {
            end += 1;
            continue;
        }
        break;
    }
    (end > 0).then(|| (&s[..end], &s[end..]))
}

/// A message line: `A ->> B: text`, `A --x B: text`, with an optional `+` / `-` activation.
fn message(line: &str) -> Option<(String, bool, String, String)> {
    let (from, rest) = take_actor(line.trim_start())?;
    let rest = rest.trim_start();
    let dashes = rest.chars().take_while(|&c| c == '-').count();
    if !(1..=2).contains(&dashes) {
        return None;
    }
    let after_dashes = &rest[dashes..];
    let head_len = if after_dashes.starts_with(">>") {
        2
    } else if after_dashes.starts_with(['>', 'x', ')']) {
        1
    } else {
        return None;
    };
    let mut rest = after_dashes[head_len..].trim_start();
    rest = rest.strip_prefix(['+', '-']).unwrap_or(rest).trim_start();
    let (to, rest) = take_actor(rest)?;
    let text = rest.trim_start().strip_prefix(':')?;
    Some((
        from.trim().to_string(),
        dashes == 2,
        to.trim().to_string(),
        text.trim().to_string(),
    ))
}

fn sequence_listing(source: &str) -> Vec<Vec<Segment>> {
    let mut out: Vec<Vec<Segment>> = Vec::new();
    let mut participants: Vec<String> = Vec::new();
    let mut messages: Vec<Vec<Segment>> = Vec::new();
    for raw in source.split('\n') {
        let line = raw.split("%%").next().unwrap_or("").trim();
        let declared = line
            .strip_prefix("participant ")
            .or_else(|| line.strip_prefix("actor "));
        if let Some(rest) = declared {
            let (name, alias) = match rest.split_once(" as ") {
                Some((name, alias)) => (name.trim(), Some(alias.trim())),
                None => (rest.trim(), None),
            };
            if !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_') {
                participants.push(match alias {
                    Some(a) => format!("{name}  ({a})"),
                    None => name.to_string(),
                });
                continue;
            }
        }
        if let Some((from, dotted, to, text)) = message(line) {
            messages.push(vec![
                plain(format!("  {from}")),
                arrow(if dotted { " ⇢ " } else { " → " }),
                plain(to),
                dim(format!("  {text}")),
            ]);
            continue;
        }
        let block = [
            "loop", "alt", "else", "opt", "par", "and", "critical", "break", "rect", "end",
        ]
        .iter()
        .any(|k| line.starts_with(k))
            || line.starts_with("note")
            || line.starts_with("Note");
        if block && !line.is_empty() {
            messages.push(vec![dim(format!("  {line}"))]);
        }
    }
    if !participants.is_empty() {
        out.push(vec![head("Participants")]);
        for p in participants {
            out.push(vec![plain(format!("  {p}"))]);
        }
        out.push(Vec::new());
    }
    out.push(vec![head("Messages")]);
    out.extend(messages);
    out
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    use super::*;

    /// The listing's rows as text, made on a thread: a listing that never ends fails the test
    /// instead of hanging the suite.
    fn listing_within_seconds(source: &'static str) -> Vec<String> {
        let (send, receive) = mpsc::channel();
        thread::spawn(move || {
            let rows = diagram_listing(source).map(|listing| {
                listing
                    .lines
                    .iter()
                    .map(|row| row.iter().map(|s| s.text.as_str()).collect::<String>())
                    .collect::<Vec<String>>()
            });
            // Past the timeout nobody receives: the test has already failed.
            let _ = send.send(rows);
        });
        receive
            .recv_timeout(Duration::from_secs(2))
            .expect("the listing did not end")
            .expect("a listing")
    }

    #[test]
    fn a_c4_boundary_alias_used_again_inside_itself_is_listed_once_where_it_is_written() {
        let rows = listing_within_seconds(
            "C4Context\nBoundary(a, \"A\") {\n  Boundary(a, \"B\") {\n    System(s, \"S\")\n  }\n}",
        );
        assert_eq!(
            rows,
            ["A  [boundary]", "  B  [boundary]", "    S  (system)"]
        );
    }

    #[test]
    fn c4_boundaries_that_swap_aliases_are_each_listed_once() {
        let rows = listing_within_seconds(
            "C4Context\nBoundary(a, \"A\") {\n  Boundary(b, \"B\") {\n  }\n}\nBoundary(b, \"B2\") {\n  Boundary(a, \"A2\") {\n  }\n}",
        );
        assert_eq!(
            rows,
            [
                "A  [boundary]",
                "  B  [boundary]",
                "B2  [boundary]",
                "  A2  [boundary]",
            ]
        );
    }
}
