// Syntax highlighting through syntect (TextMate grammars, from two-face), mapped onto the
// terminal's 16-colour palette.
//
// The trick, as the TypeScript version played it on shiki: a theme whose "colours" are sentinels
// #01FFCC, where FF is a flag byte (bit 0 = dim) and CC a palette index (0xFF = default colour).
// syntect does the scope matching; we decode the sentinel into a Style.
pub mod worker;

use std::str::FromStr;

use syntect::easy::HighlightLines;
use syntect::highlighting::{
    Color, FontStyle, ScopeSelectors, StyleModifier, Theme, ThemeItem, ThemeSettings,
};
use syntect::parsing::{SyntaxReference, SyntaxSet};

use crate::style::text::{Segment, Style, seg};
use crate::style::theme::code;

/// Lines longer than this are shown plain: TextMate grammars are super-linear on crafted input
/// (one 100 KB java line took 85 s in shiki), so the line cap bounds the work per line.
pub const MAX_LINE_CHARS: usize = 2000;

fn sentinel(style: &Style) -> Color {
    let flags = u8::from(style.dim);
    Color {
        r: 0x01,
        g: flags,
        b: style.fg.unwrap_or(0xff),
        a: 0xff,
    }
}

fn decode(color: Color, font: FontStyle) -> Style {
    let mut s = Style::PLAIN;
    if color.r == 0x01 {
        s.dim = color.g & 1 != 0;
        if color.b != 0xff {
            s.fg = Some(color.b);
        }
    }
    s.bold = font.contains(FontStyle::BOLD);
    s.italic = font.contains(FontStyle::ITALIC);
    s.underline = font.contains(FontStyle::UNDERLINE);
    s
}

/// The scope rules, in the order the TypeScript theme listed them.
fn rules() -> Vec<(&'static str, Style, FontStyle)> {
    let none = FontStyle::empty();
    vec![
        (
            "comment, punctuation.definition.comment",
            code::COMMENT,
            none,
        ),
        (
            "keyword, storage, storage.type, storage.modifier, variable.language, keyword.control",
            code::KEYWORD,
            none,
        ),
        (
            "keyword.operator, keyword.operator.assignment, keyword.operator.arithmetic, keyword.operator.comparison, keyword.operator.logical",
            code::VARIABLE,
            none,
        ),
        (
            "string, punctuation.definition.string, markup.inline.raw, markup.raw",
            code::STRING,
            none,
        ),
        ("string.regexp", code::CONSTANT, none),
        ("constant.numeric", code::NUMBER, none),
        (
            "constant.language, constant.character, constant.character.escape, constant.other, support.constant",
            code::CONSTANT,
            none,
        ),
        (
            "entity.name.function, support.function, meta.function-call entity.name, entity.name.function.member",
            code::FUNCTION,
            none,
        ),
        (
            "entity.name.type, entity.name.class, entity.name.namespace, entity.other.inherited-class, support.type, support.class, entity.name.type.class",
            code::TYPE,
            none,
        ),
        (
            "entity.name.tag, punctuation.definition.tag",
            code::TAG,
            none,
        ),
        ("entity.other.attribute-name", code::ATTRIBUTE, none),
        ("invalid, invalid.illegal", code::INVALID, none),
        (
            "markup.heading, entity.name.section",
            code::MARKUP_HEADING,
            FontStyle::BOLD,
        ),
        ("markup.bold", code::MARKUP_BOLD, FontStyle::BOLD),
        ("markup.italic", code::MARKUP_ITALIC, FontStyle::ITALIC),
        (
            "markup.underline.link, string.other.link",
            code::FUNCTION,
            FontStyle::UNDERLINE,
        ),
        ("markup.inserted", code::STRING, none),
        ("markup.deleted", code::INVALID, none),
        (
            "variable.parameter, variable.other, variable",
            code::VARIABLE,
            none,
        ),
        (
            "support.type.property-name, meta.object-literal.key, entity.name.tag.yaml",
            code::FUNCTION,
            none,
        ),
    ]
}

fn sentinel_theme() -> Theme {
    let scopes = rules()
        .into_iter()
        .map(|(selectors, style, font)| ThemeItem {
            scope: ScopeSelectors::from_str(selectors).expect("the built-in scope selectors parse"),
            style: StyleModifier {
                foreground: Some(sentinel(&style)),
                background: None,
                font_style: if font.is_empty() { None } else { Some(font) },
            },
        })
        .collect();
    Theme {
        name: Some("scribe-terminal".into()),
        author: None,
        settings: ThemeSettings {
            foreground: Some(sentinel(&Style::PLAIN)),
            ..ThemeSettings::default()
        },
        scopes,
    }
}

pub struct Highlighter {
    syntaxes: SyntaxSet,
    theme: Theme,
}

impl Default for Highlighter {
    fn default() -> Self {
        Highlighter::new()
    }
}

impl Highlighter {
    /// The grammars two-face bundles (about 200); they are compiled lazily, on first use.
    pub fn new() -> Highlighter {
        Highlighter {
            syntaxes: two_face::syntax::extra_newlines(),
            theme: sentinel_theme(),
        }
    }

    /// The grammar for a fence info string (`ts`, `Rust`, `yml {.x}`), or None for plain text.
    pub fn resolve(&self, lang: &str) -> Option<&SyntaxReference> {
        let name = lang
            .trim()
            .split([' ', '\t', '{', ','])
            .next()
            .unwrap_or("")
            .to_lowercase();
        if matches!(name.as_str(), "" | "text" | "txt" | "plain" | "plaintext") {
            return None;
        }
        self.syntaxes.find_syntax_by_token(&name)
    }

    /// Whether a file extension names a language (`rs`, `yml`), so the file is shown as code in it.
    pub fn knows_extension(&self, ext: &str) -> bool {
        self.syntaxes.find_syntax_by_extension(ext).is_some()
            || self.syntaxes.find_syntax_by_token(ext).is_some()
    }

    /// A highlighter for one block, fed its lines in order.
    pub fn block<'a>(&'a self, syntax: &'a SyntaxReference) -> BlockHighlighter<'a> {
        BlockHighlighter {
            lines: HighlightLines::new(syntax, &self.theme),
            syntaxes: &self.syntaxes,
        }
    }

    /// A whole block at once (piped output). None when the language is unknown.
    pub fn highlight(
        &self,
        code: &str,
        lang: &str,
    ) -> Option<Result<Vec<Vec<Segment>>, syntect::Error>> {
        let syntax = self.resolve(lang)?;
        let mut block = self.block(syntax);
        Some(code.split('\n').map(|line| block.line(line)).collect())
    }
}

/// One block's highlighting, line by line: TextMate state carries from each line to the next.
pub struct BlockHighlighter<'a> {
    lines: HighlightLines<'a>,
    syntaxes: &'a SyntaxSet,
}

impl BlockHighlighter<'_> {
    /// One line (without its line break). A line past `MAX_LINE_CHARS` is plain, and the
    /// grammar's state is carried past it unchanged.
    pub fn line(&mut self, line: &str) -> Result<Vec<Segment>, syntect::Error> {
        if line.chars().count() > MAX_LINE_CHARS {
            return Ok(vec![seg(line, &Style::PLAIN)]);
        }
        let with_break = format!("{line}\n");
        let tokens = self.lines.highlight_line(&with_break, self.syntaxes)?;
        let mut out = Vec::with_capacity(tokens.len());
        for (style, text) in tokens {
            let text = text.strip_suffix('\n').unwrap_or(text);
            if text.is_empty() {
                continue;
            }
            out.push(seg(text, &decode(style.foreground, style.font_style)));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts_and_colors(line: &[Segment]) -> Vec<(String, Option<u8>)> {
        line.iter().map(|s| (s.text.clone(), s.style.fg)).collect()
    }

    #[test]
    fn keywords_strings_and_comments_get_palette_colours() {
        let h = Highlighter::new();
        let lines = h
            .highlight("const x = \"hi\"; // note", "ts")
            .unwrap()
            .unwrap();
        let line = texts_and_colors(&lines[0]);
        assert!(line.contains(&("const".into(), code::KEYWORD.fg)));
        assert!(
            line.iter()
                .any(|(t, c)| t.contains("hi") && *c == code::STRING.fg)
        );
        assert!(
            lines[0]
                .iter()
                .any(|s| s.text.contains("note") && s.style.dim)
        );
    }

    #[test]
    fn languages_resolve_by_name_alias_and_extension() {
        let h = Highlighter::new();
        assert!(h.resolve("rust").is_some());
        assert!(h.resolve("yml {.class}").is_some());
        assert!(h.resolve("text").is_none());
        assert!(h.knows_extension("ts"));
        assert!(!h.knows_extension("nosuchlang"));
    }

    #[test]
    fn a_line_past_the_cap_is_plain() {
        let h = Highlighter::new();
        let long = "a ".repeat(MAX_LINE_CHARS);
        let lines = h
            .highlight(&format!("{long}\nint x;"), "java")
            .unwrap()
            .unwrap();
        assert_eq!(lines[0], vec![seg(long, &Style::PLAIN)]);
        assert!(lines[1].iter().any(|s| s.style.fg.is_some()));
    }
}
