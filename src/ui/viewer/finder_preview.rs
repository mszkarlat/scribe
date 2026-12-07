// The find box's preview, as the viewer keeps it: which file was last asked for, the newest load
// that answered, and its rows at the pane's width (a project's folder rows are drawn as they are,
// with nothing to lay out). Loading is the run loop's (on the preview
// thread); a load that lands after a newer request was made is dropped, so a slow file never
// replaces the one selected since. Laying out is the viewer's, done once per file and width.
use std::path::{Path, PathBuf};

use crate::document::Doc;
use crate::explorer::preview::{Content, Request, Shows};
use crate::explorer::tree::TreeRow;
use crate::layout::Line;

#[derive(Debug, Default)]
pub struct FinderPreview {
    /// Bumped for each request; only a load carrying the latest is kept.
    generation: u64,
    /// The file the latest request is for; None once forgotten, so it is asked for again.
    asked: Option<PathBuf>,
    /// The newest load kept, shown until the next one lands.
    shown: Option<(PathBuf, Content)>,
    /// The shown document laid out, and the width it was laid out at; None until (laid out again).
    rows: Option<(usize, Vec<Line>)>,
    /// The first of the rows shown: 0 for a file newly shown, kept when the same file is loaded
    /// again after a change.
    top: usize,
}

impl FinderPreview {
    /// A request for `path`, unless it is the path asked for last.
    pub fn want(&mut self, path: &Path, shows: Shows) -> Option<Request> {
        if self.asked.as_deref() == Some(path) {
            return None;
        }
        self.generation += 1;
        self.asked = Some(path.to_path_buf());
        Some(Request {
            generation: self.generation,
            path: path.to_path_buf(),
            shows,
        })
    }

    /// The file asked for, if it is `path`'s: the next `want` asks for it again (it changed on
    /// disk). What is shown stays until the new load lands.
    pub fn forget(&mut self, path: impl Fn(&Path) -> bool) {
        if self.asked.as_deref().is_some_and(path) {
            self.asked = None;
        }
    }

    /// The box closed, or has no preview pane: nothing asked for or kept. The generation stays, so
    /// a load still running is dropped when it lands.
    pub fn clear(&mut self) {
        self.asked = None;
        self.shown = None;
        self.rows = None;
        self.top = 0;
    }

    /// A load landed: kept when it answers the latest request (true), else dropped.
    pub fn take(&mut self, request: Request, content: Content) -> bool {
        if request.generation != self.generation || self.asked.is_none() {
            return false;
        }
        if self.shown() != Some(request.path.as_path()) {
            self.top = 0;
        }
        self.shown = Some((request.path, content));
        self.rows = None;
        true
    }

    /// The file shown, if a load has landed.
    pub fn shown(&self) -> Option<&Path> {
        self.shown.as_ref().map(|(path, _)| path.as_path())
    }

    /// The shown document, when it has no rows at `width` yet: it is to be laid out.
    pub fn to_lay_out(&self, width: usize) -> Option<&Doc> {
        let Some((_, Content::Doc(loaded))) = &self.shown else {
            return None;
        };
        let current = self.rows.as_ref().is_some_and(|(w, _)| *w == width);
        (!current).then_some(&loaded.doc)
    }

    /// The shown folder's rows, when a project's folder is shown.
    pub fn tree(&self) -> Option<&[TreeRow]> {
        match &self.shown {
            Some((_, Content::Tree(rows))) => Some(rows),
            _ => None,
        }
    }

    /// How many rows the shown preview has: the folder's, else the document's as laid out.
    pub fn len(&self) -> usize {
        self.tree().map_or(self.rows().len(), <[TreeRow]>::len)
    }

    /// The shown file's rows, laid out at `width`.
    pub fn keep_rows(&mut self, width: usize, lines: Vec<Line>) {
        self.rows = Some((width, lines));
    }

    /// The rows kept, if any (their width may be stale: see `to_lay_out`).
    pub fn rows(&self) -> &[Line] {
        self.rows
            .as_ref()
            .map_or(&[], |(_, lines)| lines.as_slice())
    }

    /// Scroll by `delta` rows, kept between the first row and `max`.
    pub fn scroll(&mut self, delta: isize, max: usize) {
        let top = self.top as isize + delta;
        self.top = top.clamp(0, max as isize) as usize;
    }

    /// The first of the rows shown.
    pub fn top(&self) -> usize {
        self.top
    }

    /// Highlighting progressed: the rows are laid out again when next drawn.
    pub fn relayout(&mut self) {
        self.rows = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::explorer::load;

    fn notice(message: &str) -> Content {
        Content::Doc(load::notice(message))
    }

    #[test]
    fn a_file_is_asked_for_once_and_a_stale_load_is_dropped() {
        let mut preview = FinderPreview::default();
        let a = preview
            .want(Path::new("/r/a.md"), Shows::File)
            .expect("asked");
        assert!(
            preview.want(Path::new("/r/a.md"), Shows::File).is_none(),
            "asked already"
        );
        let b = preview
            .want(Path::new("/r/b.md"), Shows::File)
            .expect("another file");
        assert!(!preview.take(a, notice("a")), "a newer request was made");
        assert!(preview.shown.is_none());
        assert!(preview.take(b, notice("b")));
        assert_eq!(
            preview.shown.as_ref().map(|(p, _)| p.as_path()),
            Some(Path::new("/r/b.md"))
        );
    }

    #[test]
    fn a_forgotten_file_is_asked_for_again_and_its_old_load_kept_meanwhile() {
        let mut preview = FinderPreview::default();
        let first = preview
            .want(Path::new("/r/a.md"), Shows::File)
            .expect("asked");
        preview.take(first, notice("old"));
        preview.forget(|p| p == Path::new("/r/other.md"));
        assert!(
            preview.want(Path::new("/r/a.md"), Shows::File).is_none(),
            "not this file"
        );
        preview.forget(|p| p == Path::new("/r/a.md"));
        let again = preview
            .want(Path::new("/r/a.md"), Shows::File)
            .expect("asked again");
        assert!(preview.shown.is_some(), "kept until the new load lands");
        assert!(preview.take(again, notice("new")));
    }

    #[test]
    fn rows_are_laid_out_once_per_file_and_width() {
        let mut preview = FinderPreview::default();
        assert!(preview.to_lay_out(40).is_none(), "nothing shown yet");
        let a = preview
            .want(Path::new("/r/a.md"), Shows::File)
            .expect("asked");
        preview.take(a, notice("a"));
        assert!(preview.to_lay_out(40).is_some());
        preview.keep_rows(40, Vec::new());
        assert!(preview.to_lay_out(40).is_none(), "kept at this width");
        assert!(preview.to_lay_out(30).is_some(), "the pane was resized");
        preview.relayout();
        assert!(preview.to_lay_out(40).is_some(), "highlighting progressed");
        preview.keep_rows(40, Vec::new());
        let b = preview
            .want(Path::new("/r/b.md"), Shows::File)
            .expect("asked");
        preview.take(b, notice("b"));
        assert!(preview.to_lay_out(40).is_some(), "another file landed");
    }

    #[test]
    fn scrolling_is_clamped_kept_for_the_same_file_and_reset_for_another() {
        let mut preview = FinderPreview::default();
        let a = preview
            .want(Path::new("/r/a.md"), Shows::File)
            .expect("asked");
        preview.take(a, notice("a"));
        preview.scroll(-1, 10);
        assert_eq!(preview.top(), 0, "not above the first row");
        preview.scroll(25, 10);
        assert_eq!(preview.top(), 10, "not past the last");
        preview.scroll(-3, 10);
        assert_eq!(preview.top(), 7);
        // Loaded again after a change on disk: the same place.
        preview.forget(|_| true);
        let again = preview
            .want(Path::new("/r/a.md"), Shows::File)
            .expect("asked again");
        preview.take(again, notice("a, changed"));
        assert_eq!(preview.top(), 7);
        let b = preview
            .want(Path::new("/r/b.md"), Shows::File)
            .expect("asked");
        preview.take(b, notice("b"));
        assert_eq!(preview.top(), 0, "another file starts at its top");
    }

    #[test]
    fn a_load_landing_after_the_box_closed_is_dropped() {
        let mut preview = FinderPreview::default();
        let a = preview
            .want(Path::new("/r/a.md"), Shows::File)
            .expect("asked");
        preview.clear();
        assert!(!preview.take(a, notice("a")));
        assert!(preview.shown.is_none());
        assert!(
            preview.want(Path::new("/r/a.md"), Shows::File).is_some(),
            "asked again on reopening"
        );
    }
}
