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
pub const BLUE: u8 = 4;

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
/// The status bar's `DIFF` / `CHANGED` tag: its one solid colour.
pub const STATUS_TAG: Style = Style {
    fg: Some(15),
    bg: Some(4),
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
/// `d`: a line HEAD has and the file lost, put back above where it was, on a terminal that does
/// not report its background (no tint to set it apart; see `diff_tints`).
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
pub const LINE_NUMBER: Style = fg(BRIGHT_BLACK);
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
/// The line under the header ("Changed, whole file (c)", a search's count).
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
/// The mode bar under the tree: the views that are off, and the one that is on.
pub const EXPLORER_MODE: Style = DIM;
pub const EXPLORER_MODE_ON: Style = fg_bold(BRIGHT_BLUE);
/// The first letter of a view that is off: its key.
pub const EXPLORER_MODE_KEY: Style = BOLD;
pub const EXPLORER_BORDER: Style = fg(BRIGHT_BLACK);
/// The tree lines before each row (`│ ├╴ └╴`), grey like Neovim's.
pub const EXPLORER_GUIDE: Style = fg(BRIGHT_BLACK);
/// The finder's matches: the folder dim, the file name in the text's own colour.
pub const FINDER_PATH: Style = fg(BRIGHT_BLACK);
pub const FINDER_NAME: Style = Style::PLAIN;
/// The finder modal's frame and the divider between its list and preview.
pub const FINDER_BORDER: Style = fg(BLUE);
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

/// How far the status bar's surface moves from the terminal's background.
const STATUS_SHARE: f64 = 0.15;
/// How far the change `{` / `}` last went to moves from it: fainter than the status bar, so the
/// text on it, comments' grey included, stays easy to read.
const CURRENT_SHARE: f64 = 0.08;

fn is_light((r, g, b): (u8, u8, u8)) -> bool {
    0.2126 * f64::from(r) + 0.7152 * f64::from(g) + 0.0722 * f64::from(b) > 127.5
}

/// The terminal's background (`#rrggbb`, as the probe reports it) moved `share` of the way toward
/// white on a dark terminal, black on a light one. None when the terminal did not say. Err for a
/// colour that is not `#rrggbb`.
fn surface(bg: Option<&str>, share: f64) -> Result<Option<Style>, String> {
    let Some(bg) = bg else { return Ok(None) };
    let bg = rgb(bg).ok_or_else(|| format!("not a #rrggbb colour: {bg}"))?;
    let toward = if is_light(bg) {
        (0, 0, 0)
    } else {
        (255, 255, 255)
    };
    let (r, g, b) = mix(bg, toward, share);
    Ok(Some(Style {
        bg_sgr: Some(format!("48;2;{r};{g};{b}").into()),
        ..Style::PLAIN
    }))
}

/// The status bar's background (see `surface`); when None the bar is inverted.
pub fn status_surface(bg: Option<&str>) -> Result<Option<Style>, String> {
    surface(bg, STATUS_SHARE)
}

/// The background of the change `{` / `}` last went to (see `surface`); when None it is
/// `CHANGE_CURRENT`.
pub fn current_change(bg: Option<&str>) -> Result<Option<Style>, String> {
    surface(bg, CURRENT_SHARE)
}

/// `d`'s colours for one side of the diff: the row's tint and its gutter cell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffSide {
    /// Laid under the whole row, out to the pane's edge: the accent at `DIFF_TINT_SHARE`.
    pub row: Style,
    /// The `+` / `-` cell: the terminal's background on the full accent, the row's edge.
    pub gutter: Style,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffTints {
    pub added: DiffSide,
    pub removed: DiffSide,
}

/// GitHub's diff accents; the terminal's palette red and green are not known as colours.
const DIFF_ADDED: (u8, u8, u8) = (46, 160, 67);
const DIFF_REMOVED: (u8, u8, u8) = (248, 81, 73);
/// How much of the accent a row's tint takes over the background.
const DIFF_TINT_SHARE: f64 = 0.2;

fn mix(from: (u8, u8, u8), to: (u8, u8, u8), share: f64) -> (u8, u8, u8) {
    let one = |a: u8, b: u8| (f64::from(a) + (f64::from(b) - f64::from(a)) * share).round() as u8;
    (one(from.0, to.0), one(from.1, to.1), one(from.2, to.2))
}

fn diff_side(bg: (u8, u8, u8), accent: (u8, u8, u8)) -> DiffSide {
    let (r, g, b) = mix(bg, accent, DIFF_TINT_SHARE);
    let (ar, ag, ab) = accent;
    let (br, bg_, bb) = bg;
    DiffSide {
        row: Style {
            bg_sgr: Some(format!("48;2;{r};{g};{b}").into()),
            ..Style::PLAIN
        },
        gutter: Style {
            fg_sgr: Some(format!("38;2;{br};{bg_};{bb}").into()),
            bg_sgr: Some(format!("48;2;{ar};{ag};{ab}").into()),
            bold: true,
            ..Style::PLAIN
        },
    }
}

/// `d`'s row tints over the terminal's background (`#rrggbb`, as the probe reports it). None
/// when the terminal did not say: the rows are then told apart by red text. Err for a colour
/// that is not `#rrggbb`.
pub fn diff_tints(bg: Option<&str>) -> Result<Option<DiffTints>, String> {
    let Some(bg) = bg else { return Ok(None) };
    let bg = rgb(bg).ok_or_else(|| format!("not a #rrggbb colour: {bg}"))?;
    Ok(Some(DiffTints {
        added: diff_side(bg, DIFF_ADDED),
        removed: diff_side(bg, DIFF_REMOVED),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_rows_are_a_fifth_of_the_accent_over_the_background() {
        let tints = diff_tints(Some("#000000")).unwrap().unwrap();
        assert_eq!(tints.added.row.bg_sgr.as_deref(), Some("48;2;9;32;13"));
        assert_eq!(tints.removed.row.bg_sgr.as_deref(), Some("48;2;50;16;15"));
        assert_eq!(
            tints.removed.gutter.bg_sgr.as_deref(),
            Some("48;2;248;81;73")
        );
        assert_eq!(tints.removed.gutter.fg_sgr.as_deref(), Some("38;2;0;0;0"));
        let light = diff_tints(Some("#ffffff")).unwrap().unwrap();
        assert_eq!(light.added.row.bg_sgr.as_deref(), Some("48;2;213;236;217"));
        assert_eq!(diff_tints(None), Ok(None));
        assert!(diff_tints(Some("navy")).is_err());
    }

    #[test]
    fn the_status_surface_moves_away_from_the_background() {
        let dark = status_surface(Some("#000000")).unwrap().unwrap();
        assert_eq!(dark.bg_sgr.as_deref(), Some("48;2;38;38;38"));
        let light = status_surface(Some("#ffffff")).unwrap().unwrap();
        assert_eq!(light.bg_sgr.as_deref(), Some("48;2;217;217;217"));
        assert_eq!(status_surface(None), Ok(None));
        assert!(status_surface(Some("navy")).is_err());
    }

    #[test]
    fn the_current_change_is_fainter_than_the_status_bar() {
        let dark = current_change(Some("#000000")).unwrap().unwrap();
        assert_eq!(dark.bg_sgr.as_deref(), Some("48;2;20;20;20"));
        let light = current_change(Some("#ffffff")).unwrap().unwrap();
        assert_eq!(light.bg_sgr.as_deref(), Some("48;2;235;235;235"));
        assert_eq!(current_change(None), Ok(None));
        assert!(current_change(Some("navy")).is_err());
    }

    #[test]
    fn the_sidebar_is_the_terminal_background_darkened() {
        let bg = sidebar_background(Some("#1a1b26")).unwrap().unwrap();
        assert_eq!(bg.bg_sgr.as_deref(), Some("48;2;21;22;30"));
        assert_eq!(sidebar_background(Some("#000000")), Ok(None));
        assert_eq!(sidebar_background(None), Ok(None));
        assert!(sidebar_background(Some("navy")).is_err());
    }
}
