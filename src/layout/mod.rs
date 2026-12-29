// Document → Line[]: the pre-rendered document the viewer scrolls through.
pub mod code;
pub mod inline;
pub mod table;
pub mod wrap;

use std::collections::HashMap;
use std::sync::Arc;

use crate::document::{Block, Doc, FrontMatterKind, Inline, Lines, ListItem};
use crate::style::text::{
    Segment, Style, expand_tabs, render_segments, sanitise, seg, segments_width, split_by_width,
    text_width, truncate_segments,
};
use crate::style::theme;

use crate::diagram::fallback::diagram_listing;
use crate::diagram::kitty::{id_sgr, placeholder_cells};
pub use crate::diagram::service::DiagramStatus;
use code::{CodeRange, CodeRow, frame_lines, render_code};
use inline::{Footnotes, InlineContext, MAX_DEPTH, deep_text, plain_text, render_inline};
use table::render_table;
use wrap::wrap_segments;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Text,
    Heading,
    Code,
    Diagram,
    Table,
    Rule,
    Blank,
    Html,
    FrontMatter,
    Footnote,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeadingInfo {
    pub level: u8,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkRange {
    pub url: Arc<str>,
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    /// The styled text, the left margin included as a first plain segment; empty for a blank
    /// line. Never wider than the layout width (except no-wrap rows, see `scroll_from`).
    pub segs: Vec<Segment>,
    /// Display width in cells.
    pub width: usize,
    /// Source lines this line came from, if known.
    pub source: Option<Lines>,
    /// Shared by every line of one leaf block.
    pub block: Option<u32>,
    pub kind: LineKind,
    /// On the first line of a heading: its level and readable text.
    pub heading: Option<HeadingInfo>,
    /// Links on this line: target and cell range, margin included.
    pub links: Vec<LinkRange>,
    /// On rows of framed blocks that hold code: the code's own cell range.
    pub code: Option<CodeRange>,
    /// No-wrap mode only, on code and table rows: the first cell that scrolls sideways.
    pub scroll_from: Option<usize>,
}

impl Line {
    /// The line as one string: ANSI-styled with `color`, plain text without.
    pub fn render(&self, color: bool) -> String {
        render_segments(&self.segs, color)
    }
}

/// Highlighted lines for a block (code, fence language), as far as they are done: rows past the
/// end are shown plain. None: not highlighted (yet, or ever).
pub type Highlighted = std::sync::Arc<Vec<Vec<Segment>>>;
pub type HighlightFn<'a> = dyn Fn(&str, &str) -> Option<Highlighted> + 'a;
/// A mermaid fence's image, for its source at a width in cells.
pub type DiagramFn<'a> = dyn Fn(&str, usize) -> DiagramStatus + 'a;

/// What a mermaid fence shows when it has no image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagramText {
    /// Its (highlighted) source: piped output, and while the image renders.
    Source,
    /// A structured text listing: `--no-images`, or a terminal without images.
    Listing,
}

pub struct LayoutOptions<'h> {
    pub width: usize,
    /// Left and right margin in cells.
    pub margin: usize,
    /// Soft-wrap code blocks and fit tables to the width. Off: both keep their natural width.
    pub wrap: bool,
    pub highlight: Option<&'h HighlightFn<'h>>,
    pub diagram: Option<&'h DiagramFn<'h>>,
    pub diagram_text: DiagramText,
}

impl LayoutOptions<'_> {
    pub fn new(width: usize) -> LayoutOptions<'static> {
        LayoutOptions {
            width,
            margin: 2,
            wrap: true,
            highlight: None,
            diagram: None,
            diagram_text: DiagramText::Source,
        }
    }
}

/// A line before the margin and ANSI rendering are applied.
#[derive(Clone)]
struct SLine {
    segs: Vec<Segment>,
    kind: LineKind,
    block: Option<u32>,
    source: Option<Lines>,
    /// Width of the block's own segments, before list and quote prefixes are added in front.
    own: Option<usize>,
    /// Code range relative to the block's own segments.
    code: Option<CodeRange>,
    heading: Option<HeadingInfo>,
}

impl SLine {
    fn new(segs: Vec<Segment>, kind: LineKind, block: Option<u32>, source: Option<Lines>) -> SLine {
        SLine {
            segs,
            kind,
            block,
            source,
            own: None,
            code: None,
            heading: None,
        }
    }
}

fn blank() -> SLine {
    SLine::new(Vec::new(), LineKind::Blank, None, None)
}

struct Ctx<'d> {
    inline: InlineContext,
    wrap: bool,
    highlight: Option<&'d HighlightFn<'d>>,
    diagram: Option<&'d DiagramFn<'d>>,
    diagram_text: DiagramText,
    next_block: u32,
    list_depth: usize,
    footnote_defs: HashMap<&'d str, &'d [Block]>,
    /// Definitions in document order, first one of a name wins.
    footnote_order: Vec<(&'d str, Lines)>,
}

impl Ctx<'_> {
    fn new_block(&mut self) -> u32 {
        let id = self.next_block;
        self.next_block += 1;
        id
    }
}

pub fn layout<'d>(doc: &'d Doc, opts: &LayoutOptions<'d>) -> Vec<Line> {
    let margin = opts.margin;
    let width = opts.width.saturating_sub(2 * margin).max(10);
    let mut ctx = Ctx {
        inline: InlineContext {
            footnotes: Footnotes::default(),
            depth: 0,
        },
        wrap: opts.wrap,
        highlight: opts.highlight,
        diagram: opts.diagram,
        diagram_text: opts.diagram_text,
        next_block: 0,
        list_depth: 0,
        footnote_defs: HashMap::new(),
        footnote_order: Vec::new(),
    };
    collect_footnotes(&doc.blocks, &mut ctx);

    let mut lines = blocks(&doc.blocks, width, &mut ctx, false);
    let footnotes = render_footnotes(width, &mut ctx);
    if !footnotes.is_empty() {
        lines.push(blank());
        lines.push(SLine::new(
            vec![seg("─".repeat(width.min(20)), &theme::RULE)],
            LineKind::Rule,
            None,
            None,
        ));
        lines.extend(footnotes);
    }

    let pad = " ".repeat(margin);
    // One blank line of top margin, like glow.
    let mut out = vec![Line {
        segs: Vec::new(),
        width: 0,
        source: None,
        block: None,
        kind: LineKind::Blank,
        heading: None,
        links: Vec::new(),
        code: None,
        scroll_from: None,
    }];
    for l in lines {
        let total = segments_width(&l.segs);
        // In no-wrap mode code and table rows keep their natural width; the viewer clips them.
        let scrolls =
            !ctx.wrap && l.own.is_some() && matches!(l.kind, LineKind::Code | LineKind::Table);
        // Absurd nesting can push a line past the width; never let that reach the terminal.
        let segs = if !scrolls && total > width {
            truncate_segments(&l.segs, width)
        } else {
            l.segs
        };
        let has_content = !segs.is_empty();
        let line_width = if has_content {
            margin + segments_width(&segs)
        } else {
            0
        };
        let prefix = margin + total - l.own.unwrap_or(total);
        let code = l.code.map(|c| CodeRange {
            start: prefix + c.start,
            end: line_width.min(prefix + c.end),
            cont: c.cont,
        });
        let links = link_ranges(&segs, margin);
        let mut line_segs = Vec::with_capacity(segs.len() + 1);
        if has_content {
            line_segs.push(seg(pad.clone(), &Style::PLAIN));
            line_segs.extend(segs);
        }
        out.push(Line {
            segs: line_segs,
            width: line_width,
            source: l.source,
            block: l.block,
            kind: l.kind,
            heading: l.heading,
            links,
            code,
            scroll_from: scrolls.then_some(prefix),
        });
    }
    out
}

/// Cell ranges of segments carrying a link target; adjacent segments with one target merge.
fn link_ranges(segs: &[Segment], margin: usize) -> Vec<LinkRange> {
    let mut out: Vec<LinkRange> = Vec::new();
    let mut col = margin;
    for s in segs {
        let w = text_width(&s.text);
        if let Some(url) = s.style.href.as_ref().filter(|_| w > 0) {
            match out.last_mut() {
                Some(last) if last.url == *url && last.end == col => last.end = col + w,
                _ => out.push(LinkRange {
                    url: url.clone(),
                    start: col,
                    end: col + w,
                }),
            }
        }
        col += w;
    }
    out
}

/// Footnote definitions anywhere in the tree, first one of a name wins. Walked without recursion.
fn collect_footnotes<'d>(blocks: &'d [Block], ctx: &mut Ctx<'d>) {
    let mut stack: Vec<&'d Block> = blocks.iter().rev().collect();
    while let Some(b) = stack.pop() {
        match b {
            Block::FootnoteDefinition {
                name,
                children,
                lines,
            } => {
                if !ctx.footnote_defs.contains_key(name.as_str()) {
                    ctx.footnote_defs.insert(name, children);
                    ctx.footnote_order.push((name, *lines));
                }
                stack.extend(children.iter().rev());
            }
            Block::BlockQuote { children, .. } => stack.extend(children.iter().rev()),
            Block::List { items, .. } => {
                for item in items.iter().rev() {
                    stack.extend(item.children.iter().rev());
                }
            }
            _ => {}
        }
    }
}

/// Render sibling blocks, separated by one blank line unless `tight`.
fn blocks(nodes: &[Block], width: usize, ctx: &mut Ctx<'_>, tight: bool) -> Vec<SLine> {
    let mut out: Vec<SLine> = Vec::new();
    ctx.inline.depth += 1;
    for n in nodes {
        let lines = block(n, width, ctx);
        if lines.is_empty() {
            continue;
        }
        if !out.is_empty() && !tight {
            out.push(blank());
        }
        out.extend(lines);
    }
    ctx.inline.depth -= 1;
    out
}

fn leaf(
    seg_lines: Vec<Vec<Segment>>,
    kind: LineKind,
    lines: Lines,
    ctx: &mut Ctx<'_>,
) -> Vec<SLine> {
    let block = ctx.new_block();
    seg_lines
        .into_iter()
        .map(|segs| SLine::new(segs, kind, Some(block), Some(lines)))
        .collect()
}

/// A framed block: rows keep their code range and own width, so prefixes added later can be measured.
fn framed_leaf(rows: Vec<CodeRow>, kind: LineKind, lines: Lines, ctx: &mut Ctx<'_>) -> Vec<SLine> {
    let block = ctx.new_block();
    rows.into_iter()
        .map(|r| {
            let own = segments_width(&r.segs);
            SLine {
                own: Some(own),
                code: r.code,
                ..SLine::new(r.segs, kind, Some(block), Some(lines))
            }
        })
        .collect()
}

/// Text split into lines, each broken to the width, in one style.
fn text_lines(value: &str, style: &Style, width: usize) -> Vec<Vec<Segment>> {
    sanitise(value)
        .split('\n')
        .flat_map(|l| split_by_width(&[seg(expand_tabs(l, 4), style)], width, width))
        .collect()
}

fn block_lines(b: &Block) -> Lines {
    match b {
        Block::Paragraph { lines, .. }
        | Block::Heading { lines, .. }
        | Block::ThematicBreak { lines }
        | Block::BlockQuote { lines, .. }
        | Block::List { lines, .. }
        | Block::Code { lines, .. }
        | Block::Html { lines, .. }
        | Block::Table { lines, .. }
        | Block::FrontMatter { lines, .. }
        | Block::FootnoteDefinition { lines, .. }
        | Block::Deep { lines, .. } => *lines,
    }
}

/// Every text value under a block, in order, found without recursion.
fn block_deep_text(b: &Block) -> String {
    let mut out = String::new();
    let mut stack = vec![b];
    while let Some(n) = stack.pop() {
        match n {
            Block::Paragraph { inlines, .. } | Block::Heading { inlines, .. } => {
                out.push_str(&deep_text(inlines))
            }
            Block::Code { value, .. }
            | Block::Html { value, .. }
            | Block::FrontMatter { value, .. } => out.push_str(value),
            Block::Deep { text, .. } => out.push_str(text),
            Block::Table { rows, .. } => {
                for cell in rows.iter().flatten() {
                    out.push_str(&deep_text(cell));
                }
            }
            Block::BlockQuote { children, .. } | Block::FootnoteDefinition { children, .. } => {
                stack.extend(children.iter().rev())
            }
            Block::List { items, .. } => {
                for item in items.iter().rev() {
                    stack.extend(item.children.iter().rev());
                }
            }
            Block::ThematicBreak { .. } => {}
        }
    }
    out
}

fn block(node: &Block, width: usize, ctx: &mut Ctx<'_>) -> Vec<SLine> {
    // Nesting deeper than any real document would overflow the stack: flatten it to text.
    if ctx.inline.depth >= MAX_DEPTH {
        let text = collapse_spaces(&sanitise(&block_deep_text(node)));
        return leaf(
            wrap_segments(&[seg(text, &Style::PLAIN)], width),
            LineKind::Text,
            block_lines(node),
            ctx,
        );
    }
    match node {
        Block::Paragraph { inlines, lines } => {
            let segs = render_inline(inlines, &Style::PLAIN, &mut ctx.inline);
            leaf(wrap_segments(&segs, width), LineKind::Text, *lines, ctx)
        }
        Block::Heading {
            level,
            inlines,
            lines,
        } => heading(*level, inlines, *lines, width, ctx),
        Block::ThematicBreak { lines } => leaf(
            vec![vec![seg("─".repeat(width.max(1)), &theme::RULE)]],
            LineKind::Rule,
            *lines,
            ctx,
        ),
        Block::BlockQuote { children, .. } => blockquote(children, width, ctx),
        Block::List {
            ordered,
            start,
            tight,
            items,
            lines: _,
        } => list(*ordered, *start, *tight, items, width, ctx),
        Block::Code {
            lang,
            value,
            bare,
            lines,
        } => {
            if lang.as_deref().is_some_and(is_mermaid) {
                let rows = diagram(value, width, ctx);
                return framed_leaf(rows, LineKind::Diagram, *lines, ctx);
            }
            let rows = render_code(
                value,
                lang.as_deref(),
                width,
                ctx.highlight,
                ctx.wrap,
                *bare,
            );
            framed_leaf(rows, LineKind::Code, *lines, ctx)
        }
        Block::Table { align, rows, lines } => {
            let wrap = ctx.wrap;
            let table = render_table(rows, align, width, &mut ctx.inline, wrap);
            let mut out = leaf(table, LineKind::Table, *lines, ctx);
            for l in &mut out {
                l.own = Some(segments_width(&l.segs));
            }
            out
        }
        Block::Html { value, lines } => leaf(
            text_lines(value, &theme::HTML, width),
            LineKind::Html,
            *lines,
            ctx,
        ),
        Block::FrontMatter { kind, value, lines } => front_matter(*kind, value, *lines, width, ctx),
        // Rendered at the end of the document.
        Block::FootnoteDefinition { .. } => Vec::new(),
        Block::Deep { text, lines } => leaf(
            text_lines(text, &Style::PLAIN, width),
            LineKind::Text,
            *lines,
            ctx,
        ),
    }
}

/// A renderer's error message as one line of plain text.
fn one_line(s: &str) -> String {
    crate::style::text::collapse_whitespace(&sanitise(s))
}

/// A mermaid fence: image placeholder rows when rendered, otherwise a text listing or the source.
fn diagram(value: &str, width: usize, ctx: &Ctx<'_>) -> Vec<CodeRow> {
    let source = sanitise(value);
    let status = ctx.diagram.map(|d| d(&source, width));
    if let Some(DiagramStatus::Ready {
        image_id,
        cols,
        rows,
    }) = status
    {
        let style = Style {
            fg_sgr: Some(id_sgr(image_id).into()),
            ..Style::PLAIN
        };
        return (0..rows)
            .map(|r| CodeRow {
                segs: vec![seg(placeholder_cells(r, cols), &style)],
                code: None,
            })
            .collect();
    }
    let failure = match &status {
        Some(DiagramStatus::Failed(error)) => Some(format!("image failed: {}", one_line(error))),
        _ => None,
    };
    if ctx.diagram_text == DiagramText::Listing || failure.is_some() {
        if let Some(listing) = diagram_listing(&source) {
            // Labels can hold line breaks and tabs (`<br/>`): never sent to the terminal raw.
            let mut lines: Vec<Vec<Segment>> = listing
                .lines
                .into_iter()
                .map(|row| {
                    row.into_iter()
                        .map(|s| seg(sanitise(&s.text).replace(['\t', '\n', '\r'], " "), &s.style))
                        .collect()
                })
                .collect();
            if let Some(f) = &failure {
                lines.insert(0, Vec::new());
                lines.insert(0, vec![seg(f.clone(), &theme::URL)]);
            }
            let title = format!(
                "{} · text",
                sanitise(&listing.title).replace(['\t', '\n', '\r'], " ")
            );
            return frame_lines(&lines, &title, width, true);
        }
        if let Some(f) = failure {
            // No listing for this type: the (highlighted) source, the error on top so it is not lost.
            let src = expand_tabs(&source, 4);
            let highlighted = ctx.highlight.and_then(|h| h(&src, "mermaid"));
            // Row by row: a line not highlighted (yet, or ever: no grammar) is shown plain.
            let code: Vec<Vec<Segment>> = src
                .split('\n')
                .enumerate()
                .map(|(i, l)| match highlighted.as_ref().and_then(|h| h.get(i)) {
                    Some(row) => row.clone(),
                    None => vec![seg(l, &Style::PLAIN)],
                })
                .collect();
            let mut lines = vec![vec![seg(f, &theme::URL)], Vec::new()];
            lines.extend(code);
            return frame_lines(&lines, "mermaid", width, true);
        }
    }
    render_code(&source, Some("mermaid"), width, ctx.highlight, true, false)
}

/// A fence language naming mermaid: `mermaid`, any case, as a whole word (`/^mermaid\b/i`).
fn is_mermaid(lang: &str) -> bool {
    let Some(head) = lang.get(..7) else {
        return false;
    };
    if !head.eq_ignore_ascii_case("mermaid") {
        return false;
    }
    !lang[7..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
}

/// Every run of whitespace as one space, kept at the ends (JavaScript's `replace(/\s+/g, ' ')`).
fn collapse_spaces(s: &str) -> String {
    let mut out = String::new();
    let mut in_space = false;
    for c in s.chars() {
        if c.is_whitespace() {
            if !in_space {
                out.push(' ');
            }
            in_space = true;
        } else {
            out.push(c);
            in_space = false;
        }
    }
    out
}

fn heading(
    level: u8,
    inlines: &[Inline],
    lines: Lines,
    width: usize,
    ctx: &mut Ctx<'_>,
) -> Vec<SLine> {
    let depth = level.clamp(1, 6);
    let style = &theme::HEADING[usize::from(depth - 1)];
    let marker = format!("{} ", "#".repeat(usize::from(depth)));
    let body = render_inline(inlines, style, &mut ctx.inline);
    let wrapped = wrap_segments(&body, width.saturating_sub(marker.len()).max(1));
    let mut seg_lines: Vec<Vec<Segment>> = wrapped
        .into_iter()
        .enumerate()
        .map(|(i, l)| {
            let lead = if i == 0 {
                seg(marker.clone(), &theme::HEADING_MARKER)
            } else {
                seg(" ".repeat(marker.len()), &Style::PLAIN)
            };
            let mut line = vec![lead];
            line.extend(l);
            line
        })
        .collect();
    if depth == 1 {
        seg_lines.push(vec![seg("━".repeat(width.max(1)), &theme::H1_RULE)]);
    }
    let mut out = leaf(seg_lines, LineKind::Heading, lines, ctx);
    out[0].heading = Some(HeadingInfo {
        level: depth,
        text: plain_text(inlines),
    });
    out
}

/// Prefix lines with a marker (first line) and an indent (the rest). Blank lines stay blank.
fn prefix_lines(lines: Vec<SLine>, first: &[Segment], rest: &[Segment]) -> Vec<SLine> {
    lines
        .into_iter()
        .enumerate()
        .map(|(i, mut l)| {
            if i > 0 && l.segs.is_empty() {
                return l;
            }
            let mut segs = if i == 0 {
                first.to_vec()
            } else {
                rest.to_vec()
            };
            segs.append(&mut l.segs);
            l.segs = segs;
            l
        })
        .collect()
}

/// `[!NOTE]` (or TIP, IMPORTANT, WARNING, CAUTION, any case) at the start, and the blanks after it.
fn alert_marker(text: &str) -> Option<(String, usize)> {
    let rest = text.strip_prefix("[!")?;
    let close = rest.find(']')?;
    let kind = rest[..close].to_uppercase();
    theme::alert(&kind)?;
    let after = &rest[close + 1..];
    let blanks = after.len() - after.trim_start().len();
    Some((kind, 2 + close + 1 + blanks))
}

/// The narrowest nested text gets: deeper quotes draw no more bars, and deeper list items no
/// longer indent (their marker gets a row of its own).
const MIN_NESTED_TEXT: usize = 10;

fn blockquote(children: &[Block], width: usize, ctx: &mut Ctx<'_>) -> Vec<SLine> {
    let mut bar_style = theme::QUOTE_BAR;
    let mut out: Vec<SLine> = Vec::new();
    let mut rewritten: Option<Vec<Block>> = None;
    if let Some(Block::Paragraph {
        inlines,
        lines: para_lines,
    }) = children.first()
        && let Some(Inline::Text(first_text)) = inlines.first()
        && let Some((kind, len)) = alert_marker(first_text)
    {
        let label = theme::alert(&kind).unwrap_or(theme::QUOTE_BAR);
        bar_style = Style {
            fg: Some(label.fg.unwrap_or(7)),
            ..Style::PLAIN
        };
        let rest = first_text[len..].to_string();
        let mut rest_children: Vec<Block> = Vec::new();
        if !(rest.is_empty() && inlines.len() == 1) {
            let mut para = vec![Inline::Text(rest)];
            para.extend(inlines[1..].iter().cloned());
            rest_children.push(Block::Paragraph {
                inlines: para,
                lines: *para_lines,
            });
        }
        rest_children.extend(children[1..].iter().cloned());
        rewritten = Some(rest_children);
        let block = ctx.new_block();
        out.push(SLine::new(
            vec![seg(kind, &label)],
            LineKind::Text,
            Some(block),
            Some(*para_lines),
        ));
    }
    let body = rewritten.as_deref().unwrap_or(children);
    // Absurdly deep quotes would leave no room for their text: past that, no more bars.
    if width < MIN_NESTED_TEXT + 2 {
        out.extend(blocks(body, width, ctx, false));
        return out;
    }
    out.extend(blocks(body, width - 2, ctx, false));
    let bar = seg("▌ ", &bar_style);
    let bare_bar = seg("▌", &bar_style);
    out.into_iter()
        .map(|mut l| {
            let lead = if l.segs.is_empty() {
                bare_bar.clone()
            } else {
                bar.clone()
            };
            l.segs.insert(0, lead);
            l
        })
        .collect()
}

fn list(
    ordered: bool,
    start: usize,
    tight: bool,
    items: &[ListItem],
    width: usize,
    ctx: &mut Ctx<'_>,
) -> Vec<SLine> {
    const BULLETS: [&str; 3] = ["•", "◦", "▪"];
    let bullet = BULLETS[ctx.list_depth % BULLETS.len()];
    let marker_width = if ordered {
        (start + items.len().saturating_sub(1)).to_string().len() + 2
    } else {
        2
    };
    let mut out: Vec<SLine> = Vec::new();
    ctx.list_depth += 1;
    for (i, item) in items.iter().enumerate() {
        let mut marker = if ordered {
            vec![seg(
                format!("{:>w$}. ", start + i, w = marker_width - 2),
                &theme::BULLET,
            )]
        } else {
            vec![seg(format!("{bullet} "), &theme::BULLET)]
        };
        match item.checked {
            Some(true) => marker.push(seg("[✓] ", &theme::TASK_DONE)),
            Some(false) => marker.push(seg("[ ] ", &theme::TASK_OPEN)),
            None => {}
        }
        let mw = segments_width(&marker);
        let item_tight = tight && !item.spread;
        if width < mw + MIN_NESTED_TEXT {
            // Too deep to indent: the marker on its own row, the item's text at the full width.
            if !out.is_empty() && !tight {
                out.push(blank());
            }
            let block = ctx.new_block();
            out.push(SLine::new(
                marker,
                LineKind::Text,
                Some(block),
                Some(item.lines),
            ));
            out.extend(blocks(&item.children, width, ctx, item_tight));
            continue;
        }
        let indent = [seg(" ".repeat(mw), &Style::PLAIN)];
        let mut inner = blocks(&item.children, width - mw, ctx, item_tight);
        if inner.is_empty() {
            let block = ctx.new_block();
            inner = vec![SLine::new(
                Vec::new(),
                LineKind::Text,
                Some(block),
                Some(item.lines),
            )];
        }
        if !out.is_empty() && !tight {
            out.push(blank());
        }
        out.extend(prefix_lines(inner, &marker, &indent));
    }
    ctx.list_depth -= 1;
    out
}

fn front_matter(
    kind: FrontMatterKind,
    value: &str,
    lines: Lines,
    width: usize,
    ctx: &mut Ctx<'_>,
) -> Vec<SLine> {
    let label = format!(" {} front matter ", kind.name());
    let mut seg_lines = vec![vec![
        seg("┄".repeat(2), &theme::FRONT_MATTER),
        seg(label.clone(), &theme::FRONT_MATTER_LABEL),
        seg(
            "┄".repeat(width.saturating_sub(text_width(&label) + 2)),
            &theme::FRONT_MATTER,
        ),
    ]];
    seg_lines.extend(text_lines(value, &theme::FRONT_MATTER, width));
    seg_lines.push(vec![seg("┄".repeat(width.max(1)), &theme::FRONT_MATTER)]);
    leaf(seg_lines, LineKind::FrontMatter, lines, ctx)
}

/// Referenced footnotes first in reference order, then unreferenced definitions. A definition can
/// reference a footnote of its own, which gets its number as it is met: the queue grows as it runs.
fn render_footnotes(width: usize, ctx: &mut Ctx<'_>) -> Vec<SLine> {
    if ctx.footnote_defs.is_empty() {
        return Vec::new();
    }
    let def_lines: HashMap<&str, Lines> = ctx.footnote_order.iter().copied().collect();
    // Referenced footnotes first, in the order they are met (a definition can reference one of
    // its own, which is met while it renders), then the definitions nothing references.
    let mut ids: Vec<String> = Vec::new();
    let mut queued: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut refs_seen = 0;
    let mut unreferenced_queued = false;
    let mut out = Vec::new();
    let mut i = 0;
    loop {
        while refs_seen < ctx.inline.footnotes.order.len() {
            let name = ctx.inline.footnotes.order[refs_seen].clone();
            refs_seen += 1;
            if ctx.footnote_defs.contains_key(name.as_str()) && queued.insert(name.clone()) {
                ids.push(name);
            }
        }
        if i == ids.len() {
            if unreferenced_queued {
                break;
            }
            unreferenced_queued = true;
            for (name, _) in &ctx.footnote_order {
                if queued.insert(name.to_string()) {
                    ids.push(name.to_string());
                }
            }
            continue;
        }
        let name = ids[i].clone();
        i += 1;
        let children = ctx.footnote_defs[name.as_str()];
        let def_lines = def_lines.get(name.as_str()).copied();
        let n = ctx.inline.footnotes.number(&name);
        let label = format!("[{n}] ");
        let inner = blocks(
            children,
            width.saturating_sub(label.len()).max(1),
            ctx,
            true,
        );
        let inner = if inner.is_empty() {
            let block = ctx.new_block();
            vec![SLine::new(
                Vec::new(),
                LineKind::Footnote,
                Some(block),
                def_lines,
            )]
        } else {
            inner
        };
        let prefixed = prefix_lines(
            inner,
            &[seg(label.clone(), &theme::FOOTNOTE_LABEL)],
            &[seg(" ".repeat(label.len()), &Style::PLAIN)],
        );
        // Framed kinds keep their kind inside a footnote: selection and no-wrap rely on them.
        out.extend(prefixed.into_iter().map(|mut l| {
            if !matches!(l.kind, LineKind::Code | LineKind::Table | LineKind::Diagram) {
                l.kind = LineKind::Footnote;
            }
            l
        }));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::parse_markdown;

    fn texts(md: &str) -> String {
        layout(&parse_markdown(md), &LayoutOptions::new(60))
            .iter()
            .map(|l| l.render(false))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn a_failed_diagram_without_a_listing_keeps_its_source() {
        let doc = parse_markdown("```mermaid\ngitGraph\n  commit id: \"kept\"\n```\n");
        // The highlighter has no mermaid grammar: it answers with no rows.
        let highlight = |_: &str, _: &str| Some(std::sync::Arc::new(Vec::new()));
        let failed = |_: &str, _: usize| DiagramStatus::Failed("boom".into());
        let opts = LayoutOptions {
            highlight: Some(&highlight),
            diagram: Some(&failed),
            ..LayoutOptions::new(60)
        };
        let text: String = layout(&doc, &opts)
            .iter()
            .map(|l| l.render(false))
            .collect();
        assert!(
            text.contains("boom") && text.contains("commit id: \"kept\""),
            "{text}"
        );
    }

    #[test]
    fn a_stacked_table_shows_no_line_for_a_short_rows_missing_cells() {
        let md =
            "| Name | Role | Team | Notes |\n|---|---|---|---|\n| Ada | lead |\n| Bob | | ops |\n";
        let lines = layout(&parse_markdown(md), &LayoutOptions::new(12));
        let text: Vec<String> = lines.iter().map(|l| l.render(false)).collect();
        let shown: Vec<&str> = text.iter().map(|t| t.trim()).collect();
        assert_eq!(
            shown,
            ["", "Name: Ada", "Role: lead", "", "Name: Bob", "Team: ops"],
            "{text:?}"
        );
    }

    #[test]
    fn footnotes_nothing_references_are_still_listed() {
        assert!(texts("text\n\n[^b]: lonely note\n").contains("[1] lonely note"));
    }

    #[test]
    fn many_footnotes_lay_out_in_linear_time() {
        let mut md = String::new();
        for i in 0..10_000 {
            md.push_str(&format!("a[^n{i}] "));
        }
        md.push_str("\n\n");
        for i in 0..10_000 {
            md.push_str(&format!("[^n{i}]: note {i}\n"));
        }
        let start = std::time::Instant::now();
        assert!(texts(&md).contains("[10000] note 9999"));
        assert!(start.elapsed() < std::time::Duration::from_secs(3));
    }

    #[test]
    fn a_list_too_deep_to_indent_still_shows_its_text_within_the_width() {
        let mut md = String::new();
        for level in 0..20 {
            md.push_str(&format!("{}- level{level} word\n", "  ".repeat(level)));
        }
        md.push_str(&format!("{}abc def\n\n", "> - ".repeat(40)));
        let lines = layout(&parse_markdown(&md), &LayoutOptions::new(40));
        let text: String = lines
            .iter()
            .map(|l| l.render(false))
            .collect::<Vec<_>>()
            .join("\n");
        for word in ["level19", "abc", "def"] {
            assert!(text.contains(word), "{word}: {text}");
        }
        assert!(lines.iter().all(|l| l.width <= 40));
    }

    #[test]
    fn a_quote_too_deep_for_its_bars_still_shows_its_text_within_the_width() {
        let md = format!("{} deep text kept", "> ".repeat(30));
        let lines = layout(&parse_markdown(&md), &LayoutOptions::new(40));
        let text: String = lines
            .iter()
            .map(|l| l.render(false))
            .collect::<Vec<_>>()
            .join("\n");
        for word in ["deep", "text", "kept"] {
            assert!(text.contains(word), "{word}: {text}");
        }
        assert!(lines.iter().all(|l| l.width <= 40));
    }
}
