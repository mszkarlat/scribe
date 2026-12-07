// The find box's preview, as the viewer keeps it: which file was last asked for, and the newest
// load that answered. Loading is the run loop's (on the preview thread); a load that lands after
// a newer request was made is dropped, so a slow file never replaces the one selected since.
use std::path::{Path, PathBuf};

use crate::explorer::load::Loaded;
use crate::explorer::preview::Request;

#[derive(Debug, Default)]
pub struct FinderPreview {
    /// Bumped for each request; only a load carrying the latest is kept.
    generation: u64,
    /// The file the latest request is for; None once forgotten, so it is asked for again.
    asked: Option<PathBuf>,
    /// The newest load kept, shown until the next one lands.
    shown: Option<(PathBuf, Loaded)>,
}

impl FinderPreview {
    /// A request for `path`, unless it is the file asked for last.
    pub fn want(&mut self, path: &Path) -> Option<Request> {
        if self.asked.as_deref() == Some(path) {
            return None;
        }
        self.generation += 1;
        self.asked = Some(path.to_path_buf());
        Some(Request {
            generation: self.generation,
            path: path.to_path_buf(),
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
    }

    /// A load landed: kept when it answers the latest request (true), else dropped.
    pub fn take(&mut self, request: Request, loaded: Loaded) -> bool {
        if request.generation != self.generation || self.asked.is_none() {
            return false;
        }
        self.shown = Some((request.path, loaded));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::explorer::load::notice;

    #[test]
    fn a_file_is_asked_for_once_and_a_stale_load_is_dropped() {
        let mut preview = FinderPreview::default();
        let a = preview.want(Path::new("/r/a.md")).expect("asked");
        assert!(
            preview.want(Path::new("/r/a.md")).is_none(),
            "asked already"
        );
        let b = preview.want(Path::new("/r/b.md")).expect("another file");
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
        let first = preview.want(Path::new("/r/a.md")).expect("asked");
        preview.take(first, notice("old"));
        preview.forget(|p| p == Path::new("/r/other.md"));
        assert!(
            preview.want(Path::new("/r/a.md")).is_none(),
            "not this file"
        );
        preview.forget(|p| p == Path::new("/r/a.md"));
        let again = preview.want(Path::new("/r/a.md")).expect("asked again");
        assert!(preview.shown.is_some(), "kept until the new load lands");
        assert!(preview.take(again, notice("new")));
    }

    #[test]
    fn a_load_landing_after_the_box_closed_is_dropped() {
        let mut preview = FinderPreview::default();
        let a = preview.want(Path::new("/r/a.md")).expect("asked");
        preview.clear();
        assert!(!preview.take(a, notice("a")));
        assert!(preview.shown.is_none());
        assert!(
            preview.want(Path::new("/r/a.md")).is_some(),
            "asked again on reopening"
        );
    }
}
