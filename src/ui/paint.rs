// A frame onto the terminal through ratatui: segments become styled cells, and each frame is one
// synchronised update (CSI ?2026h … ?2026l), so the terminal never shows half of one.
use std::io::{self, Stdout, Write};

use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier, Style as CellStyle};

use crate::style::text::{Segment, Style};
use crate::term::screen::{SYNC_OFF, SYNC_ON};

use super::viewer::Frame;

pub type Term = Terminal<CrosstermBackend<Stdout>>;

/// The 16 palette colours by index, as ratatui names them (so they go out as SGR 30-37 / 90-97).
fn palette(index: u8) -> Color {
    match index {
        0 => Color::Black,
        1 => Color::Red,
        2 => Color::Green,
        3 => Color::Yellow,
        4 => Color::Blue,
        5 => Color::Magenta,
        6 => Color::Cyan,
        7 => Color::Gray,
        8 => Color::DarkGray,
        9 => Color::LightRed,
        10 => Color::LightGreen,
        11 => Color::LightYellow,
        12 => Color::LightBlue,
        13 => Color::LightMagenta,
        14 => Color::LightCyan,
        15 => Color::White,
        n => Color::Indexed(n),
    }
}

/// A raw SGR colour (`38;5;N`, `38;2;R;G;B`, or the `48` forms) as a colour.
fn raw_color(sgr: &str) -> Option<Color> {
    let parts: Vec<u8> = sgr
        .split(';')
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    match parts.as_slice() {
        [38 | 48, 5, n] => Some(Color::Indexed(*n)),
        [38 | 48, 2, r, g, b] => Some(Color::Rgb(*r, *g, *b)),
        _ => None,
    }
}

fn cell_style(s: &Style) -> CellStyle {
    let mut out = CellStyle::default();
    if let Some(fg) = s.fg {
        out = out.fg(palette(fg));
    }
    if let Some(bg) = s.bg {
        out = out.bg(palette(bg));
    }
    if let Some(color) = s.fg_sgr.as_deref().and_then(raw_color) {
        out = out.fg(color);
    }
    if let Some(color) = s.bg_sgr.as_deref().and_then(raw_color) {
        out = out.bg(color);
    }
    let flags = [
        (s.bold, Modifier::BOLD),
        (s.dim, Modifier::DIM),
        (s.italic, Modifier::ITALIC),
        (s.underline, Modifier::UNDERLINED),
        (s.inverse, Modifier::REVERSED),
        (s.strike, Modifier::CROSSED_OUT),
    ];
    for (on, modifier) in flags {
        if on {
            out = out.add_modifier(modifier);
        }
    }
    out
}

/// Segments into row `y`, cut at the buffer's width, never inside a character.
fn put_row(buf: &mut Buffer, y: u16, segs: &[Segment]) {
    let width = buf.area.width;
    let mut x = 0;
    for s in segs {
        if x >= width {
            break;
        }
        let (next, _) =
            buf.set_stringn(x, y, &s.text, usize::from(width - x), cell_style(&s.style));
        x = next;
    }
}

/// Paint a frame; `prefix` (image transmissions and deletions) goes out first, before the
/// synchronised update: a multiplexer buffers an update whole, and images (hundreds of KB) inside
/// one can be dropped. An image shows only once the frame paints its placeholders,
/// so sending it early changes nothing on screen.
pub fn draw(terminal: &mut Term, frame: &Frame, prefix: &str) -> io::Result<()> {
    let backend = terminal.backend_mut();
    backend.write_all(prefix.as_bytes())?;
    backend.write_all(SYNC_ON.as_bytes())?;
    terminal.draw(|f| {
        let area = f.area();
        let buf = f.buffer_mut();
        let body_rows = area.height.saturating_sub(1);
        for (y, row) in frame.body.iter().take(usize::from(body_rows)).enumerate() {
            put_row(buf, y as u16, row);
        }
        if area.height > 0 {
            put_row(buf, area.height - 1, &frame.status);
        }
    })?;
    let backend = terminal.backend_mut();
    backend.write_all(SYNC_OFF.as_bytes())?;
    backend.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::text::seg;
    use ratatui::layout::Rect;

    #[test]
    fn rows_are_cut_at_the_width_and_keep_wide_characters_whole() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 5, 1));
        put_row(
            &mut buf,
            0,
            &[seg("ab", &Style::PLAIN), seg("日本語", &Style::PLAIN)],
        );
        // 日 takes cells 2-3; 本 would need 4-5 and is cut, leaving cell 4 blank.
        let cells: Vec<&str> = (0..5).map(|x| buf[(x, 0)].symbol()).collect();
        assert_eq!(cells[..3], ["a", "b", "日"]);
        assert_eq!(cells[4], " ");
    }

    #[test]
    fn styles_map_to_palette_colours_and_raw_sgr() {
        let style = Style {
            fg: Some(12),
            bold: true,
            bg_sgr: Some("48;2;1;2;3".into()),
            ..Style::PLAIN
        };
        let cell = cell_style(&style);
        assert_eq!(cell.fg, Some(Color::LightBlue));
        assert_eq!(cell.bg, Some(Color::Rgb(1, 2, 3)));
        assert!(cell.add_modifier.contains(Modifier::BOLD));
    }
}
