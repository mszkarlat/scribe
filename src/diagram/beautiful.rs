// Flowcharts and sequence diagrams through beautiful-mermaid (ELK layout), run in QuickJS inside
// the diagram worker process. Its SVG colours everything with CSS variables, which resvg cannot
// read, so each one is replaced with a blend of the terminal's own colours.
use rquickjs::{CatchResultExt, CaughtError, Context, Ctx, Function, Object, Runtime};

use super::render::blend;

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
/// Lines, box borders and box fills match the Rust renderer's theme (render.rs).
const COLOURS: [(&str, f64); 14] = [
    ("--bg", 0.0),
    ("--fg", 1.0),
    ("--_text", 1.0),
    ("--_text-sec", 0.60),
    ("--_text-muted", 0.40),
    ("--_text-faint", 0.25),
    ("--_line", 0.70),
    ("--_arrow", 0.85),
    ("--_node-fill", 0.10),
    ("--_node-stroke", 0.45),
    ("--_group-fill", 0.0),
    ("--_group-hdr", 0.05),
    ("--_inner-stroke", 0.12),
    ("--_key-badge", 0.10),
];

/// One engine per worker process, started on its first diagram (the bundle takes ~170 ms).
fn start() -> Result<Context, String> {
    let runtime = Runtime::new().map_err(|e| format!("cannot start QuickJS: {e}"))?;
    runtime.set_memory_limit(MEMORY_LIMIT);
    runtime.set_max_stack_size(MAX_STACK);
    let context = Context::full(&runtime).map_err(|e| format!("cannot start QuickJS: {e}"))?;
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
    let render: Function = ctx.globals().get("renderMermaidSVG").map_err(js)?;
    let options = Object::new(ctx.clone()).map_err(js)?;
    options.set("font", family).map_err(js)?;
    let svg = render
        .call::<_, String>((source, options))
        .catch(ctx)
        .map_err(|e| failure("cannot draw the diagram", &e))?;
    let run_queued: Function = ctx.globals().get("runQueuedTimers").map_err(js)?;
    run_queued
        .call::<_, ()>(())
        .catch(ctx)
        .map_err(|e| failure("cannot draw the diagram", &e))?;
    Ok(svg)
}

/// The diagram as SVG in the terminal's colours (`#rrggbb` background and foreground).
pub fn render_svg(source: &str, bg: &str, fg: &str, family: &str) -> Result<String, String> {
    let svg = ENGINE.with(|engine| {
        let context = engine.as_ref().map_err(String::clone)?;
        context.with(|ctx| call(&ctx, source, family))
    })?;
    flatten_colours(&svg, bg, fg)
}

/// `svg` with each `var(--name)` replaced by its colour, and the web font `@import` removed
/// (resvg would not fetch it). Declarations with a fallback, `var(--name, …)`, sit only in the
/// stylesheet's custom properties, which resvg ignores, so they are left as they are.
fn flatten_colours(svg: &str, bg: &str, fg: &str) -> Result<String, String> {
    let mut out = String::with_capacity(svg.len());
    let mut rest = svg;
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

    let without_import = out;
    let mut out = String::with_capacity(without_import.len());
    let mut rest = without_import.as_str();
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
    fn flowcharts_and_sequence_diagrams_draw_with_no_variables_left() {
        for source in [
            "flowchart TD\n  A --> B\n  B --> A",
            "sequenceDiagram\n  A->>B: hi",
        ] {
            let svg = render_svg(source, "#1e1e2e", "#cdd6f4", "Helvetica").unwrap();
            assert!(svg.starts_with("<svg"));
            assert!(!svg.contains("var(--_"));
        }
    }
}
