// Phrasing content → styled segments.
use std::collections::HashMap;
use std::sync::Arc;

use crate::document::Inline;
use crate::style::text::{Segment, Style, sanitise, seg};
use crate::style::theme;

/// Deeper than any real document, shallower than the call stack: past it the rest is plain text.
pub const MAX_DEPTH: usize = 100;

/// Footnote numbers, assigned on first reference, in the order they were assigned.
#[derive(Default)]
pub struct Footnotes {
    numbers: HashMap<String, usize>,
    pub order: Vec<String>,
}

impl Footnotes {
    pub fn number(&mut self, name: &str) -> usize {
        if let Some(&n) = self.numbers.get(name) {
            return n;
        }
        let n = self.order.len() + 1;
        self.numbers.insert(name.to_string(), n);
        self.order.push(name.to_string());
        n
    }
}

/// What inline rendering shares with block layout: footnote numbers and the nesting depth.
pub struct InlineContext {
    pub footnotes: Footnotes,
    /// Current nesting of blocks and phrasing; past `MAX_DEPTH` the rest is rendered as text.
    pub depth: usize,
}

/// Every text value under phrasing content, in order, found without recursion.
pub fn deep_text(nodes: &[Inline]) -> String {
    let mut out = String::new();
    let mut stack: Vec<&Inline> = nodes.iter().rev().collect();
    while let Some(n) = stack.pop() {
        match n {
            Inline::Text(t) | Inline::Code(t) | Inline::Html(t) | Inline::Deep(t) => {
                out.push_str(t)
            }
            Inline::Image { alt, .. } => out.push_str(alt),
            Inline::Emphasis(c)
            | Inline::Strong(c)
            | Inline::Delete(c)
            | Inline::Link { children: c, .. } => {
                stack.extend(c.iter().rev());
            }
            Inline::Break | Inline::FootnoteRef(_) => {}
        }
    }
    out
}

fn is_blank(c: char) -> bool {
    c == ' ' || c == '\t'
}

/// Soft line breaks become one space, with the blanks around them dropped; tabs become spaces.
/// Done by hand: a regex such as `[ \t]*\n[ \t]*` is quadratic in a run of blanks with no
/// newline after it.
fn normalise_text(s: &str) -> String {
    let s = sanitise(s);
    let joined = if s.contains('\n') {
        let parts: Vec<&str> = s.split('\n').collect();
        let last = parts.len() - 1;
        let trimmed: Vec<&str> = parts
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let mut p = *p;
                if i > 0 {
                    p = p.trim_start_matches(is_blank);
                }
                if i < last {
                    p = p.trim_end_matches(is_blank);
                }
                p
            })
            .collect();
        trimmed.join(" ")
    } else {
        s
    };
    joined.replace('\t', " ")
}

pub fn render_inline(nodes: &[Inline], style: &Style, ctx: &mut InlineContext) -> Vec<Segment> {
    let mut out = Vec::new();
    for n in nodes {
        render_node(n, style, ctx, &mut out);
    }
    out
}

fn render_node(node: &Inline, style: &Style, ctx: &mut InlineContext, out: &mut Vec<Segment>) {
    match node {
        Inline::Text(text) | Inline::Deep(text) => out.push(seg(normalise_text(text), style)),
        Inline::Emphasis(children) => {
            render_children(children, &style.merge(&theme::EMPHASIS), ctx, out)
        }
        Inline::Strong(children) => {
            render_children(children, &style.merge(&theme::STRONG), ctx, out)
        }
        Inline::Delete(children) => {
            render_children(children, &style.merge(&theme::STRIKE), ctx, out)
        }
        // A code span may cross a line ending in the source; it is one space in the span.
        Inline::Code(code) => {
            out.push(seg(
                sanitise(code).replace(['\t', '\n'], " "),
                &style.merge(&theme::INLINE_CODE),
            ));
        }
        Inline::Break => out.push(seg("\n", &Style::PLAIN)),
        Inline::Html(html) => out.push(seg(normalise_text(html), &style.merge(&theme::HTML))),
        Inline::Link { url, children } => render_link(children, url, style, ctx, out),
        Inline::Image { url, alt } => render_image(alt, url, style, out),
        Inline::FootnoteRef(name) => {
            let n = ctx.footnotes.number(name);
            out.push(seg(format!("[{n}]"), &style.merge(&theme::FOOTNOTE_REF)));
        }
    }
}

fn render_children(
    children: &[Inline],
    style: &Style,
    ctx: &mut InlineContext,
    out: &mut Vec<Segment>,
) {
    if ctx.depth >= MAX_DEPTH {
        for c in children {
            out.push(seg(
                normalise_text(&deep_text(std::slice::from_ref(c))),
                style,
            ));
        }
        return;
    }
    ctx.depth += 1;
    for c in children {
        render_node(c, style, ctx, out);
    }
    ctx.depth -= 1;
}

fn with_href(base: &Style, url: &str) -> Style {
    if url.is_empty() {
        return base.clone();
    }
    Style {
        href: Some(Arc::from(url)),
        ..base.clone()
    }
}

fn render_link(
    children: &[Inline],
    url: &str,
    style: &Style,
    ctx: &mut InlineContext,
    out: &mut Vec<Segment>,
) {
    let start = out.len();
    render_children(
        children,
        &style.merge(&with_href(&theme::LINK, url)),
        ctx,
        out,
    );
    let label: String = out[start..].iter().map(|s| s.text.as_str()).collect();
    let label = label.trim();
    // An autolink's text is its url, less the `mailto:` or (for `www.` links) the `http://` GFM adds.
    let without_mailto = url.strip_prefix("mailto:").unwrap_or(url);
    let shown = match without_mailto.strip_prefix("http://") {
        Some(rest) if rest.starts_with("www.") => rest,
        _ => without_mailto,
    };
    if label == shown || label == url || url.is_empty() {
        return;
    }
    out.push(seg(
        format!(" ({url})"),
        &style.merge(&with_href(&theme::URL, url)),
    ));
}

fn render_image(alt: &str, url: &str, style: &Style, out: &mut Vec<Segment>) {
    // Inside a link (a badge), the link is what opens, not the image file.
    let target = if style.href.is_some() { "" } else { url };
    let alt = normalise_text(alt);
    let shown = if alt.is_empty() {
        "image".to_string()
    } else {
        alt
    };
    out.push(seg(
        format!("▣ {shown}"),
        &style.merge(&with_href(&theme::IMAGE, target)),
    ));
    if !url.is_empty() {
        out.push(seg(
            format!(" ({url})"),
            &style.merge(&with_href(&theme::URL, target)),
        ));
    }
}

/// The readable text of phrasing content: link text without its URL, image alt, code spans.
pub fn plain_text(nodes: &[Inline]) -> String {
    fn collect(nodes: &[Inline], out: &mut String) {
        for n in nodes {
            match n {
                Inline::Break => out.push(' '),
                Inline::Image { alt, .. } => out.push_str(alt),
                Inline::FootnoteRef(_) | Inline::Html(_) => {}
                Inline::Emphasis(c)
                | Inline::Strong(c)
                | Inline::Delete(c)
                | Inline::Link { children: c, .. } => {
                    collect(c, out);
                }
                Inline::Text(t) | Inline::Code(t) | Inline::Deep(t) => out.push_str(t),
            }
        }
    }
    let mut out = String::new();
    collect(nodes, &mut out);
    crate::style::text::collapse_whitespace(&sanitise(&out))
}
