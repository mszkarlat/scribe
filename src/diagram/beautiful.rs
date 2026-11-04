// Flowcharts and sequence diagrams through beautiful-mermaid (ELK layout), run in QuickJS inside
// the diagram worker process. Its SVG colours everything with CSS variables, which resvg cannot
// read, so each one is replaced with a blend of the terminal's own colours.
use rquickjs::{CatchResultExt, CaughtError, Context, Ctx, Function, Object, Runtime};

use super::detect::{DiagramType, header_index};
use super::render::{LINE_SHARE, NODE_BORDER_SHARE, NODE_FILL_SHARE, blend};

/// The bundle and how to rebuild it: assets/js/build.sh.
const BUNDLE: &str = include_str!("../../assets/js/beautiful-mermaid.js");

/// What the bundle expects from a browser or Node. ELK finds its globals through `global`, and
/// queues zero-delay callbacks while it starts; with no event loop, those run after each render.
/// `console` writes nowhere: the worker's stderr is /dev/null anyway, and failures reach the
/// viewer as thrown errors, not log lines.
const PRELUDE: &str = r#"
globalThis.global = globalThis;
globalThis.console = { log() {}, info() {}, warn() {}, error() {}, debug() {} };
const queued = [];
globalThis.setTimeout = (callback, delay) => {
  if (delay !== 0 && delay !== undefined) {
    throw new Error('setTimeout with a ' + delay + ' ms delay is not available');
  }
  queued.push(callback);
  return 0;
};
globalThis.runQueuedTimers = () => {
  while (queued.length > 0) {
    queued.shift()();
  }
};
"#;

/// Bounds on the engine: memory for one render, and native stack for ELK's deep recursion
/// (below the worker's 8 MB main-thread stack, so QuickJS stops before the process would).
const MEMORY_LIMIT: usize = 512 * 1024 * 1024;
const MAX_STACK: usize = 4 * 1024 * 1024;

/// Each variable the SVG uses, as a share of the way from the background to the foreground.
/// Lines, box borders and box fills are the Rust renderer's (render.rs).
const COLOURS: [(&str, f64); 14] = [
    ("--bg", 0.0),
    ("--fg", 1.0),
    ("--_text", 1.0),
    ("--_text-sec", 0.60),
    ("--_text-muted", 0.40),
    ("--_text-faint", 0.25),
    ("--_line", LINE_SHARE),
    ("--_arrow", 0.85),
    ("--_node-fill", NODE_FILL_SHARE),
    ("--_node-stroke", NODE_BORDER_SHARE),
    ("--_group-fill", 0.0),
    ("--_group-hdr", 0.05),
    ("--_inner-stroke", 0.12),
    ("--_key-badge", 0.10),
];

/// One engine per worker process, started on its first diagram (the bundle takes ~170 ms).
fn start() -> Result<Context, String> {
    let quickjs = |e: rquickjs::Error| format!("cannot start QuickJS: {e}");
    let runtime = Runtime::new().map_err(quickjs)?;
    runtime.set_memory_limit(MEMORY_LIMIT);
    runtime.set_max_stack_size(MAX_STACK);
    let context = Context::full(&runtime).map_err(quickjs)?;
    context.with(|ctx| {
        ctx.eval::<(), _>(PRELUDE)
            .catch(&ctx)
            .map_err(|e| failure("cannot start QuickJS", &e))?;
        ctx.eval::<(), _>(BUNDLE)
            .catch(&ctx)
            .map_err(|e| failure("cannot load beautiful-mermaid", &e))
    })?;
    Ok(context)
}

thread_local! {
    static ENGINE: Result<Context, String> = start();
}

/// A JS error as one line: its message, without the minified stack.
fn failure(what: &str, error: &CaughtError) -> String {
    let message = match error {
        CaughtError::Exception(exception) => exception.message().unwrap_or_default(),
        other => other.to_string(),
    };
    let first = message.lines().next().unwrap_or("").trim();
    format!("{what}: {first}")
}

fn call(ctx: &Ctx, source: &str, family: &str) -> Result<String, String> {
    let js = |e: rquickjs::Error| format!("beautiful-mermaid: {e}");
    let drawing = |e: CaughtError| failure("cannot draw the diagram", &e);
    let render: Function = ctx.globals().get("renderMermaidSVG").map_err(js)?;
    let options = Object::new(ctx.clone()).map_err(js)?;
    options.set("font", family).map_err(js)?;
    let svg = render
        .call::<_, String>((source, options))
        .catch(ctx)
        .map_err(drawing)?;
    let run_queued: Function = ctx.globals().get("runQueuedTimers").map_err(js)?;
    run_queued.call::<_, ()>(()).catch(ctx).map_err(drawing)?;
    Ok(svg)
}

/// Why beautiful-mermaid gave no drawing.
#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    /// It would draw this diagram wrong, with no error, so the caller draws it another way: a
    /// flowchart arrow it misreads (`misreads_an_arrow`), or a layout with no size (`NaN` on the
    /// root `<svg>`, hit by an unlabelled self-loop beside another part of the graph).
    Unsupported,
    /// Anything else, as the message to show.
    Failed(String),
}

/// The diagram (a flowchart or sequence diagram, as `kind` says) as SVG in the terminal's
/// colours (`#rrggbb` background and foreground).
pub fn render_svg(
    source: &str,
    kind: DiagramType,
    bg: &str,
    fg: &str,
    family: &str,
) -> Result<String, Failure> {
    let flowchart = kind == DiagramType::Flowchart;
    let source = normalized_source(source, flowchart);
    if flowchart && misreads_an_arrow(&source) {
        return Err(Failure::Unsupported);
    }
    let svg = ENGINE
        .with(|engine| {
            let context = engine.as_ref().map_err(String::clone)?;
            context.with(|ctx| call(&ctx, &source, family))
        })
        .map_err(Failure::Failed)?;
    if !has_size(&svg) {
        return Err(Failure::Unsupported);
    }
    flatten_colours(&svg, bg, fg).map_err(Failure::Failed)
}

/// The source as beautiful-mermaid reads it. It takes only a bare header (`graph TD`), so what
/// comes before the header (front matter, comments) is dropped, a `%%` comment on the header line
/// is cut, and a header with no direction gets mermaid's default, `TD`. In a flowchart, `;` ends a
/// statement, which beautiful-mermaid reads only at a line's end: each statement goes on a line of
/// its own (`graph TD; A-->B; B-->C`).
fn normalized_source(source: &str, flowchart: bool) -> String {
    let lines: Vec<&str> = source.split('\n').collect();
    let Some(index) = header_index(&lines) else {
        return source.to_string();
    };
    let header_line = lines[index].split("%%").next().unwrap_or("");
    let mut header_parts = statements(header_line).into_iter();
    let mut header = header_parts.next().unwrap_or_default();
    let bare = header == "graph" || header == "flowchart";
    if bare {
        header.push_str(" TD");
    }
    let mut out = vec![header];
    out.extend(header_parts);
    for line in &lines[index + 1..] {
        if flowchart {
            out.extend(statements(line));
        } else {
            out.push((*line).to_string());
        }
    }
    out.join("\n")
}

/// Each character of a flowchart line, and whether it is outside quotes, brackets and edge
/// labels (`|…|`): where `;` ends a statement and arrows are read. Brackets and bars themselves
/// count as inside.
fn outside_labels(line: &str) -> Vec<(char, bool)> {
    let mut out = Vec::with_capacity(line.len());
    let mut depth = 0usize;
    let mut quoted = false;
    let mut in_pipe = false;
    for c in line.chars() {
        let outside = match c {
            '"' => {
                quoted = !quoted;
                false
            }
            '|' if !quoted => {
                in_pipe = !in_pipe;
                false
            }
            '[' | '(' | '{' if !quoted && !in_pipe => {
                depth += 1;
                false
            }
            ']' | ')' | '}' if !quoted && !in_pipe => {
                depth = depth.saturating_sub(1);
                false
            }
            _ => !quoted && !in_pipe && depth == 0,
        };
        out.push((c, outside));
    }
    out
}

/// A flowchart line split at each `;` that ends a statement, so a label such as `["f(x);"]`
/// stays whole. Each part is trimmed; empty parts are dropped, but a blank line stays one.
fn statements(line: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut keep = |part: &str| {
        let part = part.trim();
        if !part.is_empty() {
            parts.push(part.to_string());
        }
    };
    for (c, outside) in outside_labels(line) {
        if c == ';' && outside {
            keep(&current);
            current.clear();
            continue;
        }
        current.push(c);
    }
    keep(&current);
    if parts.is_empty() {
        parts.push(String::new());
    }
    parts
}

/// A flowchart holding an arrow beautiful-mermaid 1.1.3 reads wrong, dropping the edge with no
/// error: one written against a node name (`A-->B`, `A-.->B`, `A---B`, `A-- text --> B`), which it
/// reads as a node `A--`; and, however spaced, invisible links (`~~~`), circle and cross ends
/// (`--o`, `--x`) and long thick arrows (`===>`). Labels are not read, and a false match costs
/// only the other renderer's layout.
fn misreads_an_arrow(source: &str) -> bool {
    source.split('\n').skip(1).any(|line| {
        let code: Vec<char> = outside_labels(line)
            .into_iter()
            .map(|(c, outside)| if outside { c } else { ' ' })
            .collect();
        let text: String = code.iter().collect();
        let against_a_name = code.windows(3).any(|w| {
            (w[0].is_alphanumeric() || w[0] == '_') && w[1] == '-' && (w[2] == '-' || w[2] == '.')
        });
        against_a_name
            || text.contains("~~~")
            || text.contains("--o")
            || text.contains("--x")
            || text.contains("===")
    })
}

/// The root `<svg>` tag gives a real size (no `NaN` or `Infinity` in its width, height or
/// viewBox).
fn has_size(svg: &str) -> bool {
    let Some(start) = svg.find("<svg") else {
        return false;
    };
    let Some(end) = svg[start..].find('>') else {
        return false;
    };
    let root = &svg[start..start + end];
    !root.contains("NaN") && !root.contains("Infinity")
}

/// `svg` with each `var(--name)` in its styling replaced by its colour: in the stylesheet, and in
/// `fill`, `stroke` and `style` attributes. Labels (text, and other attributes such as
/// `data-label`) are never touched, so a label reading `var(--x)` or `@import` stays as written:
/// beautiful-mermaid escapes `<`, `>` and `"` in them, so they cannot open a tag or end a value.
fn flatten_colours(svg: &str, bg: &str, fg: &str) -> Result<String, String> {
    let mut out = String::with_capacity(svg.len());
    let mut rest = svg;
    let mut in_style = false;
    while let Some(open) = rest.find('<') {
        let text = &rest[..open];
        if in_style {
            out.push_str(&replace_vars(&strip_imports(text), bg, fg)?);
        } else {
            out.push_str(text);
        }
        let Some(close) = rest[open..].find('>') else {
            return Err("beautiful-mermaid: an unclosed tag in the drawing".into());
        };
        let tag = &rest[open..=open + close];
        out.push_str(&flatten_tag(tag, bg, fg)?);
        in_style = tag.starts_with("<style");
        rest = &rest[open + close + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// A tag with the colours in its `fill`, `stroke` and `style` values replaced.
fn flatten_tag(tag: &str, bg: &str, fg: &str) -> Result<String, String> {
    let mut out = String::with_capacity(tag.len());
    let mut rest = tag;
    while let Some(equals) = rest.find("=\"") {
        let name_start = rest[..equals]
            .rfind(char::is_whitespace)
            .map(|i| i + 1)
            .unwrap_or(0);
        let name = &rest[name_start..equals];
        let value_start = equals + 2;
        let Some(length) = rest[value_start..].find('"') else {
            return Err("beautiful-mermaid: an unclosed attribute in the drawing".into());
        };
        let value = &rest[value_start..value_start + length];
        out.push_str(&rest[..value_start]);
        if matches!(name, "fill" | "stroke" | "style") {
            out.push_str(&replace_vars(value, bg, fg)?);
        } else {
            out.push_str(value);
        }
        out.push('"');
        rest = &rest[value_start + length + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// Stylesheet text without its `@import` rules (resvg would not fetch the web font).
fn strip_imports(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(start) = rest.find("@import") {
        out.push_str(&rest[..start]);
        // The font URL holds `;` itself (`wght@400;500`), so the rule ends at `);`.
        let end = rest[start..]
            .find(");")
            .map(|e| start + e + 2)
            .unwrap_or(rest.len());
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// Styling text with each `var(--name)` replaced by its colour. Declarations with a fallback,
/// `var(--name, …)`, sit only in the stylesheet's custom properties, which resvg ignores, so they
/// are left as they are.
fn replace_vars(styling: &str, bg: &str, fg: &str) -> Result<String, String> {
    let mut out = String::with_capacity(styling.len());
    let mut rest = styling;
    while let Some(start) = rest.find("var(--") {
        out.push_str(&rest[..start]);
        let inner = &rest[start + "var(".len()..];
        let Some(end) = inner.find([')', ',']) else {
            return Err("beautiful-mermaid: an unclosed var() in the drawing".into());
        };
        let name = &inner[..end];
        if inner[end..].starts_with(',') {
            out.push_str("var(");
            rest = inner;
            continue;
        }
        let Some((_, share)) = COLOURS.iter().find(|(known, _)| *known == name) else {
            return Err(format!("beautiful-mermaid: unknown colour {name}"));
        };
        out.push_str(&blend(bg, fg, *share));
        rest = &inner[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagram::detect::detect_diagram;

    #[test]
    fn colour_variables_become_terminal_colours() {
        let svg = "<style>@import url('https://x?family=A:wght@400;500&amp;display=swap');\
                   \nsvg { --_line: var(--line, red); }</style>\
                   <rect fill=\"var(--bg)\" stroke=\"var(--_text)\"/>";
        assert_eq!(
            flatten_colours(svg, "#000000", "#ffffff").unwrap(),
            "<style>\nsvg { --_line: var(--line, red); }</style>\
             <rect fill=\"#000000\" stroke=\"#ffffff\"/>"
        );
    }

    #[test]
    fn an_unknown_colour_variable_fails_the_diagram() {
        let error = flatten_colours("<rect fill=\"var(--new)\"/>", "#000000", "#ffffff");
        assert_eq!(error, Err("beautiful-mermaid: unknown colour --new".into()));
    }

    #[test]
    fn labels_that_look_like_styling_are_left_as_written() {
        let svg = "<svg><text data-label=\"var(--x) @import a\">var(--bg) @import b</text>\
                   <rect fill=\"var(--bg)\"/></svg>";
        assert_eq!(
            flatten_colours(svg, "#000000", "#ffffff").unwrap(),
            "<svg><text data-label=\"var(--x) @import a\">var(--bg) @import b</text>\
             <rect fill=\"#000000\"/></svg>"
        );
    }

    #[test]
    fn sources_are_reduced_to_what_beautiful_mermaid_reads() {
        assert_eq!(
            normalized_source("---\ntitle: x\n---\nflowchart LR %% note\n  A --> B", true),
            "flowchart LR\nA --> B"
        );
        assert_eq!(
            normalized_source("graph TD; A-->B; B-->C;", true),
            "graph TD\nA-->B\nB-->C"
        );
        assert_eq!(
            normalized_source("graph\n  A --> B", true),
            "graph TD\nA --> B"
        );
        assert_eq!(
            normalized_source("graph TD\n  A[\"f(x); g\"] -->|a;b| B; B --> C", true),
            "graph TD\nA[\"f(x); g\"] -->|a;b| B\nB --> C"
        );
        assert_eq!(
            normalized_source("sequenceDiagram\n  A->>B: one; two", false),
            "sequenceDiagram\n  A->>B: one; two"
        );
    }

    #[test]
    fn a_drawing_with_no_size_is_told_apart() {
        assert!(has_size("<svg viewBox=\"0 0 10 20\" width=\"10\">"));
        assert!(!has_size("<svg viewBox=\"0 0 238.02 NaN\" height=\"NaN\">"));
    }

    #[test]
    fn flowcharts_and_sequence_diagrams_draw_with_no_variables_left() {
        for source in [
            "flowchart TD\n  A --> B\n  B --> A",
            "sequenceDiagram\n  A->>B: hi",
            "graph TD;\n    A --> B;\n    A --> C;",
            "---\ntitle: Hello\n---\nflowchart LR\n  A --> B",
            "flowchart TD\n  A[\"@import base\"] --> B[\"var(--primary)\"]",
        ] {
            let kind = detect_diagram(source).kind;
            let svg = render_svg(source, kind, "#1e1e2e", "#cdd6f4", "Helvetica").unwrap();
            assert!(svg.starts_with("<svg"));
            assert!(!svg.contains("var(--_"));
        }
    }

    #[test]
    fn an_unlabelled_self_loop_beside_another_part_has_no_size() {
        let source = "flowchart TD\n  A --> B\n  B --> B\n  C --> D";
        let result = render_svg(
            source,
            DiagramType::Flowchart,
            "#1e1e2e",
            "#cdd6f4",
            "Helvetica",
        );
        assert_eq!(result, Err(Failure::Unsupported));
    }

    #[test]
    fn arrows_beautiful_mermaid_misreads_are_told_apart() {
        for misread in [
            "graph TD\nA-->B",
            "graph TD\nA-.->B",
            "graph TD\nA & B-->C",
            "graph TD\nA ~~~ B",
            "graph TD\nA --o B",
        ] {
            assert!(misreads_an_arrow(misread), "{misread}");
        }
        for read in [
            "graph TD\nA --> B",
            "graph TD\nA[one]-->B[two]",
            "graph TD\nmy-node --> other",
            "graph TD\nA -->|x--y| B",
            "graph TD\nA[\"a-->b\"] --> B",
        ] {
            assert!(!misreads_an_arrow(read), "{read}");
        }
    }
}
