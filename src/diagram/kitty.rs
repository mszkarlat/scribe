// The Kitty graphics protocol: transmit PNGs and address them with Unicode placeholders, so an
// image is ordinary text cells to the viewer and scrolls with the document.
use base64::Engine;

use super::diacritics::DIACRITICS;
use crate::style::text::Segment;

pub const PLACEHOLDER: char = '\u{10EEEE}';
const CHUNK: usize = 4096;
/// The largest PNG handed to the terminal: every image a layout shows is transmitted as base64.
pub const MAX_PNG_BYTES: usize = 8_000_000;
/// The most cells the diacritic table can address in either direction.
pub const MAX_CELLS: usize = DIACRITICS.len();

/// Transmit a PNG as a virtual (U=1) image of `cols`×`rows` cells. Quiet: no terminal replies.
pub fn transmit_sequence(id: u32, png: &[u8], cols: usize, rows: usize) -> String {
    let b64 = base64::engine::general_purpose::STANDARD.encode(png);
    let mut out = String::new();
    let mut i = 0;
    while i < b64.len() {
        let end = (i + CHUNK).min(b64.len());
        let more = u8::from(end < b64.len());
        if i == 0 {
            out.push_str(&format!(
                "\x1b_Ga=T,U=1,q=2,f=100,i={id},c={cols},r={rows},m={more};"
            ));
        } else {
            out.push_str(&format!("\x1b_Gm={more};"));
        }
        out.push_str(&b64[i..end]);
        out.push_str("\x1b\\");
        i = end;
    }
    out
}

pub fn delete_sequence(id: u32) -> String {
    format!("\x1b_Ga=d,d=I,i={id},q=2\x1b\\")
}

pub const DELETE_ALL: &str = "\x1b_Ga=d,d=A,q=2\x1b\\";

/// SGR foreground parameters carrying the image id, always as a 24-bit colour: a multiplexer
/// that rewrites palette colours would change a small id sent as `38;5;N`, and the cells would
/// no longer point at their image.
pub fn id_sgr(id: u32) -> String {
    format!(
        "38;2;{};{};{}",
        (id >> 16) & 0xff,
        (id >> 8) & 0xff,
        id & 0xff
    )
}

/// The image a segment's placeholder cells show: the id `id_sgr` put in its colour.
pub fn placeholder_image(segment: &Segment) -> Option<u32> {
    if !segment.text.starts_with(PLACEHOLDER) {
        return None;
    }
    let sgr = segment.style.fg_sgr.as_deref()?;
    let rgb = sgr.strip_prefix("38;2;")?;
    let mut parts = rgb.split(';').map(str::parse::<u32>);
    let (Some(Ok(r)), Some(Ok(g)), Some(Ok(b)), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    Some((r << 16) | (g << 8) | b)
}

/// One row of placeholder cells: each is the placeholder, then the row and column diacritics.
pub fn placeholder_cells(row: usize, cols: usize) -> String {
    let r = char::from_u32(DIACRITICS[row.min(MAX_CELLS - 1)]).unwrap_or(' ');
    let mut s = String::new();
    for column in DIACRITICS.iter().take(cols) {
        s.push(PLACEHOLDER);
        s.push(r);
        s.push(char::from_u32(*column).unwrap_or(' '));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::text::Style;

    #[test]
    fn transmissions_are_chunked_and_quiet() {
        let png = vec![7u8; 5000];
        let seq = transmit_sequence(3, &png, 10, 4);
        assert!(seq.starts_with("\x1b_Ga=T,U=1,q=2,f=100,i=3,c=10,r=4,m=1;"));
        assert!(seq.contains("\x1b_Gm=0;"));
        assert_eq!(id_sgr(300), "38;2;0;1;44");
        assert_eq!(id_sgr(3), "38;2;0;0;3");
        let row = Segment {
            text: placeholder_cells(0, 2),
            style: Style {
                fg_sgr: Some(id_sgr(70_000).into()),
                ..Style::PLAIN
            },
        };
        assert_eq!(placeholder_image(&row), Some(70_000));
        assert_eq!(
            placeholder_cells(0, 2)
                .chars()
                .filter(|&c| c == PLACEHOLDER)
                .count(),
            2
        );
    }
}
