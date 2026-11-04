// Mermaid source → PNG sized for a terminal pane. Runs in the diagram worker process.
use std::sync::{Arc, OnceLock};

use mermaid_rs_renderer::{LayoutConfig, RenderOptions, Theme};
use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg::{self, fontdb};
use serde::{Deserialize, Serialize};

use super::beautiful::{Failure, render_svg};
use super::detect::{DiagramType, detect_diagram};
use super::kitty::{MAX_CELLS, MAX_PNG_BYTES};

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RenderRequest {
    pub source: String,
    /// The terminal's background and foreground, `#rrggbb`.
    pub bg: String,
    pub fg: String,
    /// The pane's content width in cells, and the terminal's cell size in px.
    pub max_cols: usize,
    pub cell_w: usize,
    pub cell_h: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rendered {
    #[serde(skip)]
    pub png: Vec<u8>,
    pub cols: usize,
    pub rows: usize,
    pub width: u32,
    pub height: u32,
}

/// The most pixels one raster may have (RGBA, so 16 M px is 64 MB).
const MAX_PIXELS: f64 = 16_000_000.0;

/// The fallback font, used only when the system has no sans-serif face (a minimal container):
/// a DejaVu Sans subset (Latin, arrows, box drawing), under its own licence (assets/fonts).
const FALLBACK_FONT: &[u8] = include_bytes!("../../assets/fonts/DejaVuSans-subset.ttf");

/// The fonts diagrams are drawn with.
struct Fonts {
    db: Arc<fontdb::Database>,
    /// The family to ask for.
    family: String,
    /// No sans-serif face was found: the bundled subset is used.
    bundled: bool,
}

/// System fonts, plus the fallback when no sans-serif face is found.
fn fonts() -> &'static Fonts {
    static FONTS: OnceLock<Fonts> = OnceLock::new();
    FONTS.get_or_init(|| {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        let preferred = [
            "Helvetica",
            "SF Pro",
            "Helvetica Neue",
            "DejaVu Sans",
            "Noto Sans",
            "Liberation Sans",
            "Arial",
        ];
        let found = preferred.iter().find(|name| {
            db.faces()
                .any(|f| f.families.iter().any(|(family, _)| family == *name))
        });
        let (family, bundled) = match found {
            Some(name) => ((*name).to_string(), false),
            None => {
                db.load_font_data(FALLBACK_FONT.to_vec());
                ("DejaVu Sans".to_string(), true)
            }
        };
        db.set_sans_serif_family(family.clone());
        Fonts {
            db: Arc::new(db),
            family,
            bundled,
        }
    })
}

/// The family diagrams are drawn in, and whether it is the bundled subset (`--health`).
pub fn diagram_font() -> (String, bool) {
    let f = fonts();
    (f.family.clone(), f.bundled)
}

/// `#rrggbb` as components.
fn rgb(c: &str) -> Option<(u8, u8, u8)> {
    let h = c.strip_prefix('#')?;
    if h.len() != 6 {
        return None;
    }
    let part = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    Some((part(0)?, part(2)?, part(4)?))
}

/// `a` blended towards `b` by `p` (0..1); `a` itself when either is not `#rrggbb`.
pub fn blend(a: &str, b: &str, p: f64) -> String {
    let (Some(x), Some(y)) = (rgb(a), rgb(b)) else {
        return a.to_string();
    };
    let mix = |u: u8, v: u8| (f64::from(u) + (f64::from(v) - f64::from(u)) * p).round() as u8;
    format!(
        "#{:02x}{:02x}{:02x}",
        mix(x.0, y.0),
        mix(x.1, y.1),
        mix(x.2, y.2)
    )
}

/// Shares of the way from the background to the foreground for the colours both renderers draw
/// (beautiful.rs uses them too), so a diagram looks the same whichever drew it.
pub const NODE_FILL_SHARE: f64 = 0.10;
pub const NODE_BORDER_SHARE: f64 = 0.45;
pub const LINE_SHARE: f64 = 0.70;

/// A theme from the terminal's own colours, so a diagram sits on the reader's background.
fn terminal_theme(bg: &str, fg: &str, family: &str) -> Theme {
    let mut t = Theme::dark();
    t.font_family = family.to_string();
    t.background = bg.to_string();
    t.primary_color = blend(bg, fg, NODE_FILL_SHARE);
    t.primary_text_color = fg.to_string();
    t.primary_border_color = blend(bg, fg, NODE_BORDER_SHARE);
    t.text_color = fg.to_string();
    t.line_color = blend(bg, fg, LINE_SHARE);
    t.secondary_color = blend(bg, fg, 0.16);
    t.tertiary_color = blend(bg, fg, 0.06);
    t.edge_label_background = blend(bg, fg, 0.10);
    t.cluster_background = blend(bg, fg, 0.04);
    t.cluster_border = blend(bg, fg, 0.30);
    t
}

/// Layout settings that keep state diagram labels apart: a wide target aspect, labels up
/// to 40 characters before wrapping, and room between nodes.
fn layout() -> LayoutConfig {
    LayoutConfig {
        node_spacing: 80.0,
        rank_spacing: 70.0,
        max_label_width_chars: 40,
        preferred_aspect_ratio: Some(1.4),
        ..LayoutConfig::default()
    }
}

/// resvg would read `<image href="/abs/path">` (and `<feImage>`) from disk: a diagram never
/// needs one, so none is left in the markup.
fn strip_images(svg: &str) -> String {
    let mut out = String::with_capacity(svg.len());
    let mut rest = svg;
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        let tag = &rest[i..];
        let name_start = tag.trim_start_matches('<').trim_start_matches('/');
        let name: String = name_start
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == ':' || *c == '-')
            .collect();
        let local = name.rsplit(':').next().unwrap_or("");
        let end = tag.find('>').map(|e| e + 1).unwrap_or(tag.len());
        if !(local.eq_ignore_ascii_case("image") || local.eq_ignore_ascii_case("feImage")) {
            out.push_str(&tag[..end]);
        }
        rest = &tag[end..];
    }
    out.push_str(rest);
    out
}

/// The width to rasterise a drawing of natural size `nw` × `nh` at, for a box `box_w` px wide:
/// twice the box for sharpness, within the pixel budget however tall and thin the drawing is.
pub fn raster_width(box_w: f64, nw: f64, nh: f64) -> f64 {
    (box_w * 2.0).min((MAX_PIXELS * nw / nh).sqrt()).max(1.0)
}

/// Flowcharts and sequence diagrams go through beautiful-mermaid, whose ELK layout routes edges
/// more directly; every other kind through mermaid-rs-renderer, as does a diagram
/// beautiful-mermaid would draw wrong (`Failure::Unsupported`). Any other beautiful-mermaid
/// failure is shown as it is.
fn draw_svg(req: &RenderRequest, family: &str) -> Result<String, String> {
    let kind = detect_diagram(&req.source).kind;
    if !matches!(kind, DiagramType::Flowchart | DiagramType::Sequence) {
        return rust_svg(req, family);
    }
    match render_svg(&req.source, kind, &req.bg, &req.fg, family) {
        Ok(svg) => Ok(svg),
        Err(Failure::Unsupported) => rust_svg(req, family),
        Err(Failure::Failed(message)) => Err(message),
    }
}

/// The diagram through mermaid-rs-renderer.
fn rust_svg(req: &RenderRequest, family: &str) -> Result<String, String> {
    let options = RenderOptions {
        theme: terminal_theme(&req.bg, &req.fg, family),
        layout: layout(),
    };
    mermaid_rs_renderer::render_with_options(&req.source, options).map_err(|e| e.to_string())
}

pub fn render_diagram(req: &RenderRequest) -> Result<Rendered, String> {
    let fonts = fonts();
    let svg = strip_images(&draw_svg(req, &fonts.family)?);
    let mut parse = usvg::Options {
        fontdb: fonts.db.clone(),
        ..usvg::Options::default()
    };
    parse.resources_dir = None;
    let tree =
        usvg::Tree::from_str(&svg, &parse).map_err(|e| format!("cannot read the drawing: {e}"))?;
    let natural = tree.size();
    let (nw, nh) = (
        f64::from(natural.width()).max(1.0),
        f64::from(natural.height()).max(1.0),
    );
    let (cell_w, cell_h) = (req.cell_w.max(1) as f64, req.cell_h.max(1) as f64);
    // Natural size in px maps to cells at one px per px; shrink to the pane when wider.
    let mut cols = ((nw / cell_w).ceil() as usize).clamp(1, req.max_cols.clamp(1, MAX_CELLS));
    let mut rows = (((nh * (cols as f64 * cell_w / nw)) / cell_h).ceil() as usize).max(1);
    if rows > MAX_CELLS {
        // Taller than the placeholder table allows: keep the aspect by narrowing instead.
        rows = MAX_CELLS;
        cols = ((rows as f64 * cell_h * nw / nh / cell_w).floor() as usize).max(1);
    }
    let (box_w, box_h) = (cols as f64 * cell_w, rows as f64 * cell_h);
    // Twice the cell box for crisp text on dense displays, within the pixel budget. The drawing
    // fills the width; the terminal stretches the image to the box, so the raster takes the box's
    // aspect, the drawing at its top.
    let raster_w = raster_width(box_w, nw, nh);
    let scale = raster_w / nw;
    let raster_h = (box_h * raster_w / box_w).max(nh * scale).ceil();
    let mut pixmap =
        Pixmap::new(raster_w.round() as u32, raster_h as u32).ok_or("the drawing has no size")?;
    resvg::render(
        &tree,
        Transform::from_scale(scale as f32, scale as f32),
        &mut pixmap.as_mut(),
    );
    let png = pixmap
        .encode_png()
        .map_err(|e| format!("cannot encode the image: {e}"))?;
    if png.len() > MAX_PNG_BYTES {
        return Err(format!(
            "image too large to show ({} MB)",
            png.len() / 1_000_000
        ));
    }
    Ok(Rendered {
        width: pixmap.width(),
        height: pixmap.height(),
        png,
        cols,
        rows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(source: &str) -> RenderRequest {
        RenderRequest {
            source: source.into(),
            bg: "#1e1e2e".into(),
            fg: "#cdd6f4".into(),
            max_cols: 80,
            cell_w: 10,
            cell_h: 21,
        }
    }

    #[test]
    fn a_flowchart_renders_to_a_png_sized_in_cells() {
        let r = render_diagram(&request("flowchart LR\n  A --> B")).unwrap();
        assert!(r.png.starts_with(&[0x89, b'P', b'N', b'G']));
        assert!(r.cols >= 1 && r.cols <= 80);
        assert!(r.rows >= 1);
    }

    #[test]
    fn a_flowchart_beautiful_mermaid_cannot_size_is_drawn_by_the_rust_renderer() {
        let r = render_diagram(&request("flowchart TD\n  A --> B\n  B --> B\n  C --> D")).unwrap();
        assert!(r.rows > 4, "drawn as a strip: {} rows", r.rows);
    }

    #[test]
    fn a_flowchart_with_an_arrow_beautiful_mermaid_misreads_draws_every_node() {
        let unspaced = render_diagram(&request("graph TD\n  A-->B\n  B-->C")).unwrap();
        let spaced = render_diagram(&request("graph TD\n  A --> B\n  B --> C")).unwrap();
        assert!(
            unspaced.rows > 8 && spaced.rows > 8,
            "{} and {} rows",
            unspaced.rows,
            spaced.rows
        );
    }

    #[test]
    fn invalid_source_is_an_error_not_a_panic() {
        assert!(
            render_diagram(&request("flowchart LR\n  A -->")).is_err()
                || render_diagram(&request("not a diagram at all")).is_err()
        );
    }

    #[test]
    fn images_are_stripped_and_colours_blend() {
        assert_eq!(
            strip_images("<g><image href=\"/etc/x\"/><text>a</text></g>"),
            "<g><text>a</text></g>"
        );
        assert_eq!(blend("#000000", "#ffffff", 0.5), "#808080");
    }
}
