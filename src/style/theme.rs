// The theme, built from the terminal's own 16-colour palette so it matches any terminal theme.
use super::text::Style;

// Palette indices: 0 black 1 red 2 green 3 yellow 4 blue 5 magenta 6 cyan 7 white, +8 = bright.
pub const BRIGHT_BLACK: u8 = 8;
pub const BRIGHT_RED: u8 = 9;
pub const BRIGHT_GREEN: u8 = 10;
pub const BRIGHT_YELLOW: u8 = 11;
pub const BRIGHT_BLUE: u8 = 12;
pub const BRIGHT_MAGENTA: u8 = 13;
pub const BRIGHT_CYAN: u8 = 14;
pub const YELLOW: u8 = 3;

const fn fg(color: u8) -> Style {
    Style {
        fg: Some(color),
        ..Style::PLAIN
    }
}

const fn fg_bold(color: u8) -> Style {
    Style {
        fg: Some(color),
        bold: true,
        ..Style::PLAIN
    }
}

const DIM: Style = Style {
    dim: true,
    ..Style::PLAIN
};
const BOLD: Style = Style {
    bold: true,
    ..Style::PLAIN
};

/// Headings, index 0 = h1 … 5 = h6.
pub const HEADING: [Style; 6] = [
    fg_bold(BRIGHT_MAGENTA),
    fg_bold(BRIGHT_BLUE),
    fg_bold(BRIGHT_CYAN),
    fg_bold(BRIGHT_GREEN),
    fg_bold(BRIGHT_YELLOW),
    BOLD,
];
pub const HEADING_MARKER: Style = DIM;
pub const H1_RULE: Style = Style {
    fg: Some(BRIGHT_MAGENTA),
    dim: true,
    ..Style::PLAIN
};
pub const EMPHASIS: Style = Style {
    italic: true,
    ..Style::PLAIN
};
pub const STRONG: Style = BOLD;
pub const STRIKE: Style = Style {
    strike: true,
    ..Style::PLAIN
};
pub const INLINE_CODE: Style = fg(YELLOW);
pub const LINK: Style = Style {
    fg: Some(BRIGHT_BLUE),
    underline: true,
    ..Style::PLAIN
};
pub const URL: Style = DIM;
pub const IMAGE: Style = fg(BRIGHT_MAGENTA);
pub const HTML: Style = DIM;
pub const QUOTE_BAR: Style = fg(BRIGHT_BLACK);
pub const BULLET: Style = fg(BRIGHT_BLACK);
pub const TASK_DONE: Style = fg(BRIGHT_GREEN);
pub const TASK_OPEN: Style = fg(BRIGHT_BLACK);
pub const RULE: Style = fg(BRIGHT_BLACK);
pub const CODE_FRAME: Style = fg(BRIGHT_BLACK);
pub const CODE_LABEL: Style = Style {
    fg: Some(BRIGHT_BLACK),
    italic: true,
    ..Style::PLAIN
};
pub const CODE_CONTINUATION: Style = fg(BRIGHT_BLACK);
pub const TABLE_BORDER: Style = fg(BRIGHT_BLACK);
pub const TABLE_HEADER: Style = BOLD;
pub const FRONT_MATTER: Style = DIM;
pub const FRONT_MATTER_LABEL: Style = Style {
    dim: true,
    italic: true,
    ..Style::PLAIN
};
pub const FOOTNOTE_REF: Style = fg(BRIGHT_CYAN);
pub const FOOTNOTE_LABEL: Style = fg_bold(BRIGHT_CYAN);

/// A GitHub alert's label style (`> [!NOTE]`), by its upper-case kind.
pub fn alert(kind: &str) -> Option<Style> {
    match kind {
        "NOTE" => Some(fg_bold(BRIGHT_BLUE)),
        "TIP" => Some(fg_bold(BRIGHT_GREEN)),
        "IMPORTANT" => Some(fg_bold(BRIGHT_MAGENTA)),
        "WARNING" => Some(fg_bold(BRIGHT_YELLOW)),
        "CAUTION" => Some(fg_bold(BRIGHT_RED)),
        _ => None,
    }
}

// The viewer's chrome.
pub const STATUS_BAR: Style = Style {
    inverse: true,
    ..Style::PLAIN
};
pub const STATUS_KEY: Style = Style {
    inverse: true,
    bold: true,
    ..Style::PLAIN
};
pub const HELP_BOX: Style = fg(BRIGHT_BLACK);
pub const HELP_HEADING: Style = BOLD;

/// Colours for highlighted token classes (see highlight/).
pub mod code {
    use super::{BRIGHT_BLUE, BRIGHT_MAGENTA, BRIGHT_RED, Style, YELLOW, fg};

    const MAGENTA: u8 = 5;
    const GREEN: u8 = 2;
    const CYAN: u8 = 6;
    const RED: u8 = 1;

    pub const COMMENT: Style = Style {
        dim: true,
        ..Style::PLAIN
    };
    pub const KEYWORD: Style = fg(MAGENTA);
    pub const STRING: Style = fg(GREEN);
    pub const NUMBER: Style = fg(YELLOW);
    pub const CONSTANT: Style = fg(YELLOW);
    pub const FUNCTION: Style = fg(BRIGHT_BLUE);
    pub const TYPE: Style = fg(CYAN);
    pub const TAG: Style = fg(RED);
    pub const ATTRIBUTE: Style = fg(YELLOW);
    pub const INVALID: Style = fg(BRIGHT_RED);
    pub const MARKUP_HEADING: Style = Style {
        fg: Some(BRIGHT_MAGENTA),
        bold: true,
        ..Style::PLAIN
    };
    pub const MARKUP_BOLD: Style = Style {
        bold: true,
        ..Style::PLAIN
    };
    pub const MARKUP_ITALIC: Style = Style {
        italic: true,
        ..Style::PLAIN
    };
    pub const VARIABLE: Style = Style::PLAIN;
}

// Change markers, in the first margin cell: normal (not bright) green and red, which keep their
// contrast on light backgrounds as well as dark ones.
pub const CHANGE_MARK: Style = fg(2);
pub const DELETE_MARK: Style = fg(1);
/// `d`: a line HEAD has and the file lost, put back above where it was.
pub const REMOVED_LINE: Style = fg(1);
/// The brief highlight of the rows a change touched.
pub const CHANGE_FLASH: Style = Style {
    fg: Some(0),
    bg: Some(2),
    ..Style::PLAIN
};
/// The change `{` / `}` last went to, when the terminal does not report its background: grey,
/// the text keeping its colours.
pub const CHANGE_CURRENT: Style = Style {
    bg: Some(BRIGHT_BLACK),
    ..Style::PLAIN
};

// Navigation.
pub const SELECTION: Style = Style {
    inverse: true,
    ..Style::PLAIN
};
pub const SEARCH_MATCH: Style = Style {
    fg: Some(0),
    bg: Some(YELLOW),
    ..Style::PLAIN
};
pub const SEARCH_CURRENT: Style = Style {
    fg: Some(0),
    bg: Some(BRIGHT_GREEN),
    bold: true,
    ..Style::PLAIN
};
pub const HINT: Style = Style {
    fg: Some(0),
    bg: Some(BRIGHT_CYAN),
    bold: true,
    ..Style::PLAIN
};
/// Search-result numbers: a hue unused by the match (yellow) and the current match (bright green).
pub const MATCH_LABEL: Style = Style {
    fg: Some(0),
    bg: Some(BRIGHT_MAGENTA),
    bold: true,
    ..Style::PLAIN
};
/// A number inside a selection keeps the selection's inversion; bold and underline keep it legible.
pub const MATCH_LABEL_SELECTED: Style = Style {
    inverse: true,
    bold: true,
    underline: true,
    ..Style::PLAIN
};
pub const SCROLL_MARK: Style = fg_bold(BRIGHT_YELLOW);
pub const OUTLINE_SELECTED: Style = Style {
    inverse: true,
    bold: true,
    ..Style::PLAIN
};

// Browse mode's explorer: folders in blue, the file in the viewer in bold cyan, the cursor (while
// the explorer has the keys) inverted, as the outline's selection is.
pub const EXPLORER_HEADER: Style = BOLD;
pub const EXPLORER_DIR: Style = fg(BRIGHT_BLUE);
pub const EXPLORER_HIDDEN: Style = DIM;
/// What .gitignore ignores: greyed, keeping a folder's colour.
pub const EXPLORER_IGNORED: Style = DIM;
pub const EXPLORER_ERROR: Style = Style {
    dim: true,
    italic: true,
    ..Style::PLAIN
};
/// The line under the header ("Changed, whole file (D)", a search's count).
pub const EXPLORER_NOTE: Style = Style {
    italic: true,
    ..Style::PLAIN
};
pub const EXPLORER_SHOWN: Style = fg_bold(BRIGHT_CYAN);
pub const EXPLORER_CURSOR: Style = Style {
    inverse: true,
    bold: true,
    ..Style::PLAIN
};
pub const EXPLORER_BORDER: Style = fg(BRIGHT_BLACK);
/// The finder's matches: the folder dim, the file name in the text's own colour.
pub const FINDER_PATH: Style = fg(BRIGHT_BLACK);
pub const FINDER_NAME: Style = Style::PLAIN;
/// The divider while the viewer has the keys, so Tab's effect is visible.
pub const EXPLORER_BORDER_VIEWER: Style = fg(6);

/// A changed file's letter: normal colours, as the change markers use, for light backgrounds too.
pub fn explorer_status(kind: crate::explorer::status::ChangeKind) -> Style {
    use crate::explorer::status::ChangeKind;
    match kind {
        ChangeKind::M => fg(YELLOW),
        ChangeKind::A => fg(2),
        ChangeKind::D => fg(1),
        ChangeKind::R => fg(4),
    }
}

/// `#rrggbb` as its three channels.
fn rgb(hex: &str) -> Option<(u8, u8, u8)> {
    let digits = hex
        .strip_prefix('#')
        .filter(|d| d.len() == 6 && d.bytes().all(|b| b.is_ascii_hexdigit()))?;
    let channel = |i: usize| u8::from_str_radix(&digits[i..i + 2], 16).ok();
    Some((channel(0)?, channel(2)?, channel(4)?))
}

/// How much of the terminal's background the explorer keeps: about tokyonight's bg_dark and
/// catppuccin's mantle.
const SIDEBAR_SHADE: f64 = 0.8;

/// The explorer's background: the terminal's background (`#rrggbb`, as the probe reports it)
/// darkened, as a style to lay under the explorer's rows. None when the terminal did not say, or
/// its background is black already. Err for a colour that is not `#rrggbb`.
pub fn sidebar_background(bg: Option<&str>) -> Result<Option<Style>, String> {
    let Some(bg) = bg else { return Ok(None) };
    let (r, g, b) = rgb(bg).ok_or_else(|| format!("not a #rrggbb colour: {bg}"))?;
    let shade = |c: u8| (f64::from(c) * SIDEBAR_SHADE).round() as u8;
    let (r, g, b) = (shade(r), shade(g), shade(b));
    if (r, g, b) == (0, 0, 0) {
        return Ok(None);
    }
    Ok(Some(Style {
        bg_sgr: Some(format!("48;2;{r};{g};{b}").into()),
        ..Style::PLAIN
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sidebar_is_the_terminal_background_darkened() {
        let bg = sidebar_background(Some("#1a1b26")).unwrap().unwrap();
        assert_eq!(bg.bg_sgr.as_deref(), Some("48;2;21;22;30"));
        assert_eq!(sidebar_background(Some("#000000")), Ok(None));
        assert_eq!(sidebar_background(None), Ok(None));
        assert!(sidebar_background(Some("navy")).is_err());
    }
}
