// Parse a file into a document tree: markdown (through comrak), or source code shown whole as one
// code block. The tree holds only what the layout needs.
pub mod padding;
pub mod read;

use std::path::Path;

use comrak::nodes::{AstNode, NodeValue, TableAlignment};
use comrak::{Arena, Options, parse_document};

use crate::style::text::sanitise;

/// Source lines a node came from, 1-based and inclusive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lines {
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    None,
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrontMatterKind {
    Yaml,
    Toml,
}

impl FrontMatterKind {
    pub fn name(self) -> &'static str {
        match self {
            FrontMatterKind::Yaml => "yaml",
            FrontMatterKind::Toml => "toml",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ListItem {
    /// A task list item's box: `Some(true)` ticked, `Some(false)` open, `None` for a plain item.
    pub checked: Option<bool>,
    /// A blank line between two of the item's own blocks.
    pub spread: bool,
    pub children: Vec<Block>,
    pub lines: Lines,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Paragraph {
        inlines: Vec<Inline>,
        lines: Lines,
    },
    Heading {
        level: u8,
        inlines: Vec<Inline>,
        lines: Lines,
    },
    ThematicBreak {
        lines: Lines,
    },
    BlockQuote {
        children: Vec<Block>,
        lines: Lines,
    },
    /// `tight`: no blank line between two items. A blank line inside an item spreads only that
    /// item, where CommonMark loosens the whole list.
    List {
        ordered: bool,
        start: usize,
        tight: bool,
        items: Vec<ListItem>,
        lines: Lines,
    },
    /// A fence or indented code; `bare` is a whole file shown as code, without the frame.
    Code {
        lang: Option<String>,
        value: String,
        bare: bool,
        lines: Lines,
    },
    Html {
        value: String,
        lines: Lines,
    },
    /// Rows of cells; the first row is the header.
    Table {
        align: Vec<Align>,
        rows: Vec<Vec<Vec<Inline>>>,
        lines: Lines,
    },
    FrontMatter {
        kind: FrontMatterKind,
        value: String,
        lines: Lines,
    },
    FootnoteDefinition {
        name: String,
        children: Vec<Block>,
        lines: Lines,
    },
    /// Nesting deeper than layout renders, kept as its text (see `MAX_CONVERT_DEPTH`).
    Deep {
        text: String,
        lines: Lines,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Inline {
    /// Text; a soft line break inside a paragraph is a `\n` in it.
    Text(String),
    Emphasis(Vec<Inline>),
    Strong(Vec<Inline>),
    Delete(Vec<Inline>),
    Code(String),
    Break,
    Html(String),
    Link {
        url: String,
        children: Vec<Inline>,
    },
    Image {
        url: String,
        alt: String,
    },
    FootnoteRef(String),
    /// Nesting deeper than layout renders, kept as its text.
    Deep(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Doc {
    pub blocks: Vec<Block>,
}

/// Deeper than layout's own flattening (100 levels) can reach, shallow enough for the stack:
/// past it a subtree becomes its text, gathered without recursion.
const MAX_CONVERT_DEPTH: usize = 300;

/// `tables` off: a table is read as the text it is written in.
fn options(tables: bool) -> Options<'static> {
    let mut options = Options::default();
    options.extension.strikethrough = true;
    options.extension.table = tables;
    options.extension.autolink = true;
    options.extension.tasklist = true;
    options.extension.footnotes = true;
    // Layout collects the definitions itself; comrak would drop the ones nothing references (TS lists them last).
    options.parse.leave_footnote_definitions = true;
    options
}

/// Line endings as `\n` only.
fn normalise_newlines(source: &str) -> String {
    source.replace("\r\n", "\n").replace('\r', "\n")
}

/// Parse markdown. A document is untrusted: characters that could reach the terminal as an escape
/// sequence, reverse displayed text or place an image are removed from the source first (line
/// breaks and tabs stay, so line numbers do not move), and again from every string the parser
/// produced, because a character reference such as `&#x202e;` is decoded only during parsing.
/// Tables that would be filled out with more empty cells than `padding::MAX_TABLE_PADDING` are
/// read as text, every table in the document with them.
pub fn parse_markdown(source: &str) -> Doc {
    let clean = sanitise(&normalise_newlines(source));
    let (front_matter, body) = split_front_matter(&clean);
    let tables = padding::padding_bound(&body) <= padding::MAX_TABLE_PADDING;
    let arena = Arena::new();
    let root = parse_document(&arena, &body, &options(tables));
    let mut blocks = Vec::new();
    if let Some(block) = front_matter {
        blocks.push(block);
    }
    for child in root.children() {
        convert_block(child, 0, &mut blocks);
    }
    Doc { blocks }
}

/// YAML (`---`) or TOML (`+++`) front matter at the very start:
/// an opening fence line, a closing one, the lines between as its value. The body keeps the
/// front matter's lines as blank ones, so every later line keeps its number.
fn split_front_matter(source: &str) -> (Option<Block>, String) {
    let lines: Vec<&str> = source.split('\n').collect();
    let kind = match lines.first().map(|l| l.trim_end()) {
        Some("---") => FrontMatterKind::Yaml,
        Some("+++") => FrontMatterKind::Toml,
        _ => return (None, source.to_string()),
    };
    let fence = lines[0].trim_end();
    let Some(close) = lines
        .iter()
        .skip(1)
        .position(|l| l.trim_end() == fence)
        .map(|i| i + 1)
    else {
        return (None, source.to_string());
    };
    let value = lines[1..close].join("\n");
    let block = Block::FrontMatter {
        kind,
        value,
        lines: Lines {
            start: 1,
            end: close + 1,
        },
    };
    let mut body = "\n".repeat(close + 1);
    body.push_str(&lines[close + 1..].join("\n"));
    (Some(block), body)
}

fn lines_of<'a>(node: &'a AstNode<'a>) -> Lines {
    let pos = node.data.borrow().sourcepos;
    Lines {
        start: pos.start.line,
        end: pos.end.line.max(pos.start.line),
    }
}

fn convert_children<'a>(node: &'a AstNode<'a>, depth: usize) -> Vec<Block> {
    let mut out = Vec::new();
    for child in node.children() {
        convert_block(child, depth + 1, &mut out);
    }
    out
}

fn convert_block<'a>(node: &'a AstNode<'a>, depth: usize, out: &mut Vec<Block>) {
    let lines = lines_of(node);
    if depth >= MAX_CONVERT_DEPTH {
        out.push(Block::Deep {
            text: deep_text(node),
            lines,
        });
        return;
    }
    let value = node.data.borrow().value.clone();
    match value {
        NodeValue::Paragraph => out.push(Block::Paragraph {
            inlines: convert_inlines(node, depth),
            lines,
        }),
        NodeValue::Heading(h) => out.push(Block::Heading {
            level: h.level,
            inlines: convert_inlines(node, depth),
            lines,
        }),
        NodeValue::ThematicBreak => out.push(Block::ThematicBreak { lines }),
        NodeValue::BlockQuote => out.push(Block::BlockQuote {
            children: convert_children(node, depth),
            lines,
        }),
        NodeValue::List(list) => {
            let items: Vec<ListItem> = node
                .children()
                .map(|item| convert_item(item, depth + 1))
                .collect();
            let tight = !items
                .windows(2)
                .any(|pair| pair[1].lines.start > pair[0].lines.end + 1);
            out.push(Block::List {
                ordered: list.list_type == comrak::nodes::ListType::Ordered,
                start: list.start,
                tight,
                items,
                lines,
            });
        }
        NodeValue::CodeBlock(code) => {
            let info = sanitise(&code.info);
            let lang = info.split_whitespace().next().map(str::to_string);
            let literal = sanitise(&code.literal);
            let value = literal.strip_suffix('\n').unwrap_or(&literal).to_string();
            out.push(Block::Code {
                lang,
                value,
                bare: false,
                lines,
            });
        }
        NodeValue::HtmlBlock(html) => {
            let value = sanitise(html.literal.trim_end_matches('\n'));
            out.push(Block::Html { value, lines });
        }
        NodeValue::Table(table) => {
            let align = table
                .alignments
                .iter()
                .map(|a| match a {
                    TableAlignment::None => Align::None,
                    TableAlignment::Left => Align::Left,
                    TableAlignment::Center => Align::Center,
                    TableAlignment::Right => Align::Right,
                })
                .collect();
            let rows = node
                .children()
                .map(|row| {
                    row.children()
                        .map(|cell| convert_inlines(cell, depth + 2))
                        .collect()
                })
                .collect();
            out.push(Block::Table { align, rows, lines });
        }
        NodeValue::FootnoteDefinition(def) => {
            out.push(Block::FootnoteDefinition {
                name: def.name.clone(),
                children: convert_children(node, depth),
                lines,
            });
        }
        // Anything else that holds blocks is shown as its blocks; leaves with no blocks are dropped.
        _ => {
            for child in node.children() {
                convert_block(child, depth + 1, out);
            }
        }
    }
}

fn convert_item<'a>(item: &'a AstNode<'a>, depth: usize) -> ListItem {
    let checked = match &item.data.borrow().value {
        NodeValue::TaskItem(task) => Some(task.symbol.is_some_and(|c| c != ' ')),
        _ => None,
    };
    let spread = item
        .children()
        .zip(item.children().skip(1))
        .any(|(a, b)| lines_of(b).start > lines_of(a).end + 1);
    ListItem {
        checked,
        spread,
        children: convert_children(item, depth),
        lines: lines_of(item),
    }
}

/// Phrasing content. Adjacent text and soft breaks become one `Text`.
fn convert_inlines<'a>(node: &'a AstNode<'a>, depth: usize) -> Vec<Inline> {
    let mut out: Vec<Inline> = Vec::new();
    for child in node.children() {
        let value = child.data.borrow().value.clone();
        match value {
            NodeValue::Text(text) => push_text(&mut out, &sanitise(&text)),
            NodeValue::SoftBreak => push_text(&mut out, "\n"),
            NodeValue::LineBreak => out.push(Inline::Break),
            NodeValue::Code(code) => out.push(Inline::Code(sanitise(&code.literal))),
            NodeValue::HtmlInline(html) => out.push(Inline::Html(sanitise(&html))),
            NodeValue::Emph => out.push(Inline::Emphasis(nested_inlines(child, depth))),
            NodeValue::Strong => out.push(Inline::Strong(nested_inlines(child, depth))),
            NodeValue::Strikethrough => out.push(Inline::Delete(nested_inlines(child, depth))),
            NodeValue::Link(link) => {
                out.push(Inline::Link {
                    url: sanitise(&link.url),
                    children: nested_inlines(child, depth),
                });
            }
            NodeValue::Image(link) => out.push(Inline::Image {
                url: sanitise(&link.url),
                alt: sanitise(&deep_text(child)),
            }),
            NodeValue::FootnoteReference(reference) => {
                out.push(Inline::FootnoteRef(reference.name.clone()))
            }
            // Unknown phrasing: keep its text so nothing is silently dropped.
            _ => out.extend(nested_inlines(child, depth)),
        }
    }
    out
}

fn nested_inlines<'a>(node: &'a AstNode<'a>, depth: usize) -> Vec<Inline> {
    if depth + 1 >= MAX_CONVERT_DEPTH {
        return vec![Inline::Deep(sanitise(&deep_text(node)))];
    }
    convert_inlines(node, depth + 1)
}

fn push_text(out: &mut Vec<Inline>, text: &str) {
    if let Some(Inline::Text(last)) = out.last_mut() {
        last.push_str(text);
        return;
    }
    out.push(Inline::Text(text.to_string()));
}

/// Every text value under `node` in order (code, HTML and image descriptions included), found
/// without recursion: for nesting too deep to convert.
fn deep_text<'a>(node: &'a AstNode<'a>) -> String {
    let mut parts = String::new();
    let mut stack = vec![node];
    while let Some(n) = stack.pop() {
        match &n.data.borrow().value {
            NodeValue::Text(text) => parts.push_str(text),
            NodeValue::SoftBreak => parts.push('\n'),
            NodeValue::Code(code) => parts.push_str(&code.literal),
            NodeValue::HtmlInline(html) => parts.push_str(html),
            NodeValue::HtmlBlock(html) => parts.push_str(&html.literal),
            NodeValue::CodeBlock(code) => parts.push_str(&code.literal),
            _ => {}
        }
        let children: Vec<_> = n.children().collect();
        stack.extend(children.into_iter().rev());
    }
    parts
}

/// Extensions read as markdown. Any other file is shown as code.
const MARKDOWN_EXTENSIONS: [&str; 5] = ["md", "markdown", "mdown", "mkd", "mkdn"];

/// Files known by their whole name, which have no telling extension: shell startup files
/// (seldom with a `#!` line), build files, and Firebase security rules (`.rules` is claimed by no
/// bundled grammar, and by other formats elsewhere, so only these names map). The rules language
/// has no grammar of its own; TypeScript's colours it closely and reads `match /path/` as division,
/// where JavaScript's takes it for a regex.
fn language_by_name(name: &str) -> Option<&'static str> {
    let lang = match name {
        ".bashrc" | ".bash_profile" | ".bash_login" | ".bash_logout" | ".bash_aliases"
        | ".envrc" => "bash",
        ".zshrc" | ".zshenv" | ".zprofile" | ".zlogin" | ".zlogout" => "zsh",
        ".profile" => "sh",
        "Dockerfile" | "Containerfile" => "docker",
        "Makefile" | "makefile" | "GNUmakefile" => "make",
        "CMakeLists.txt" => "cmake",
        "firestore.rules" | "storage.rules" => "ts",
        _ => return None,
    };
    Some(lang)
}

/// The fence language of plain text: no highlighting.
pub const PLAIN_TEXT: &str = "text";

/// The shell a `#!` line names, directly or through `env` (`#!/bin/sh`, `#!/usr/bin/env -S bash -e`);
/// a byte-order mark may come first.
fn shebang_shell(source: &str) -> Option<&'static str> {
    let first = source
        .strip_prefix('\u{feff}')
        .unwrap_or(source)
        .lines()
        .next()?;
    let rest = first.strip_prefix("#!")?;
    let mut words = rest.split([' ', '\t']).filter(|w| !w.is_empty());
    let mut program = words.next()?;
    program = program.rsplit('/').next().unwrap_or(program);
    if program == "env" {
        program = words.find(|w| !w.starts_with('-'))?;
    }
    match program {
        "bash" => Some("bash"),
        "zsh" => Some("zsh"),
        "sh" | "dash" | "ksh" => Some("sh"),
        _ => None,
    }
}

/// The language a file is shown as code in, or `None` for markdown. The name decides, in order:
/// a known whole name (`.bashrc`, `Makefile`), then markdown extensions, then any extension the
/// highlighter knows (`known_extension`). Any other file is shell when its first line is a shell
/// `#!` line, and plain text otherwise.
pub fn code_language(
    path: &Path,
    source: &str,
    known_extension: impl Fn(&str) -> bool,
) -> Option<String> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if let Some(lang) = language_by_name(&name) {
        return Some(lang.to_string());
    }
    let ext = match name.rfind('.') {
        Some(dot) if dot > 0 => name[dot + 1..].to_lowercase(),
        _ => String::new(),
    };
    if MARKDOWN_EXTENSIONS.contains(&ext.as_str()) {
        return None;
    }
    if !ext.is_empty() && known_extension(&ext) {
        return Some(ext);
    }
    Some(shebang_shell(source).unwrap_or(PLAIN_TEXT).to_string())
}

/// A whole file as one code block, so it gets the highlighting, search, selection and no-wrap of a
/// fence, without its frame. It spans lines 1..N with one row per line.
pub fn parse_code(source: &str, lang: &str) -> Doc {
    let clean = sanitise(&normalise_newlines(source));
    // A final newline ends the last line, as the line diff counts it.
    let value = clean.strip_suffix('\n').unwrap_or(&clean).to_string();
    let count = if value.is_empty() {
        1
    } else {
        value.split('\n').count()
    };
    let lines = Lines {
        start: 1,
        end: count,
    };
    Doc {
        blocks: vec![Block::Code {
            lang: Some(lang.to_string()),
            value,
            bare: true,
            lines,
        }],
    }
}

/// Parse a file by its kind: markdown, or source code and plain text (see `code_language`).
pub fn parse_file(path: &Path, source: &str, known_extension: impl Fn(&str) -> bool) -> Doc {
    match code_language(path, source, known_extension) {
        Some(lang) => parse_code(source, &lang),
        None => parse_markdown(source),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn front_matter_keeps_line_numbers() {
        let doc = parse_markdown("---\ntitle: x\n---\n# Head\n");
        assert_eq!(
            doc.blocks[0],
            Block::FrontMatter {
                kind: FrontMatterKind::Yaml,
                value: "title: x".into(),
                lines: Lines { start: 1, end: 3 }
            }
        );
        let Block::Heading { lines, .. } = &doc.blocks[1] else {
            panic!("expected a heading")
        };
        assert_eq!(lines.start, 4);
    }

    #[test]
    fn soft_breaks_join_text() {
        let doc = parse_markdown("one\ntwo *three*\n");
        let Block::Paragraph { inlines, .. } = &doc.blocks[0] else {
            panic!("expected a paragraph")
        };
        assert_eq!(inlines[0], Inline::Text("one\ntwo ".into()));
    }

    #[test]
    fn decoded_references_are_sanitised() {
        let doc = parse_markdown("a&#x202e;b\n");
        let Block::Paragraph { inlines, .. } = &doc.blocks[0] else {
            panic!("expected a paragraph")
        };
        assert_eq!(inlines[0], Inline::Text("ab".into()));
    }

    #[test]
    fn languages_by_name_extension_and_shebang() {
        let none = |_: &str| false;
        assert_eq!(
            code_language(Path::new("x/Makefile"), "", none),
            Some("make".into())
        );
        assert_eq!(
            code_language(Path::new("x/firestore.rules"), "", none),
            Some("ts".into())
        );
        assert_eq!(code_language(Path::new("a.md"), "", none), None);
        assert_eq!(
            code_language(Path::new("run"), "#!/usr/bin/env -S bash -e\n", none),
            Some("bash".into())
        );
        assert_eq!(
            code_language(Path::new("notes"), "hello", none),
            Some(PLAIN_TEXT.into())
        );
        assert_eq!(
            code_language(Path::new("a.rs"), "", |e| e == "rs"),
            Some("rs".into())
        );
    }
}
