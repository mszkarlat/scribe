// The find-a-file box (`o` / `p` in browse mode) and the cd box (`l` in the explorer): a query,
// the files (or folders) whose name contains it, and the selected one. Drawing and keys are the
// viewer's; this holds only the state.
use std::collections::HashSet;

use unicode_normalization::UnicodeNormalization;

use super::files::FileList;

/// A name as compared: composed (macOS may store `é` as `e` plus an accent, a typed one is one
/// character) and lower-cased.
pub fn fold_name(name: &str) -> String {
    name.nfc().collect::<String>().to_lowercase()
}

/// Every folder that holds a listed file, as relative `/`-separated paths, each once, in the order
/// first met. A folder with no listed file in it is not offered.
pub fn folder_list(list: &FileList) -> FileList {
    let mut seen: HashSet<String> = HashSet::new();
    let mut paths: Vec<String> = Vec::new();
    for path in &list.paths {
        for (at, _) in path.match_indices('/') {
            let folder = &path[..at];
            if seen.insert(folder.to_string()) {
                paths.push(folder.to_string());
            }
        }
    }
    FileList {
        paths,
        from: list.from,
        partial: list.partial,
    }
}

/// What the box lists: files to open, or folders to browse (`cd`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FinderKind {
    File,
    Folder,
}

#[derive(Clone, Debug)]
pub struct Finder {
    pub kind: FinderKind,
    pub query: String,
    /// Index into `matches` of the selected entry.
    pub sel: usize,
    /// The first match drawn.
    pub scroll: usize,
    /// None while the files are being listed.
    pub list: Option<FileList>,
    /// Why the files could not be listed.
    pub error: Option<String>,
    /// Indices into `list.paths` whose name contains the query, in list order.
    pub matches: Vec<usize>,
    /// Each path's file name, folded once (see `fold_name`).
    names: Vec<String>,
}

impl Finder {
    pub fn new(kind: FinderKind) -> Finder {
        Finder {
            kind,
            query: String::new(),
            sel: 0,
            scroll: 0,
            list: None,
            error: None,
            matches: Vec::new(),
            names: Vec::new(),
        }
    }

    pub fn set_list(&mut self, list: FileList) {
        self.names = list
            .paths
            .iter()
            .map(|p| fold_name(p.rsplit('/').next().unwrap_or(p)))
            .collect();
        self.list = Some(list);
        self.filter();
    }

    pub fn set_query(&mut self, query: &str) {
        self.query = query.to_string();
        self.filter();
    }

    /// Move the selection by `delta`, within the matches.
    pub fn move_by(&mut self, delta: isize) {
        let last = self.matches.len().saturating_sub(1) as isize;
        self.sel = (self.sel as isize + delta).clamp(0, last) as usize;
    }

    /// The selected entry's path, relative to the browsed folder.
    pub fn selected(&self) -> Option<&str> {
        let i = *self.matches.get(self.sel)?;
        Some(self.list.as_ref()?.paths.get(i)?.as_str())
    }

    /// Keep the selection within `visible` rows from `scroll`.
    pub fn keep_visible(&mut self, visible: usize) {
        if self.sel < self.scroll {
            self.scroll = self.sel;
        }
        if self.sel >= self.scroll + visible {
            self.scroll = self.sel + 1 - visible;
        }
        self.scroll = self.scroll.min(self.matches.len().saturating_sub(visible));
    }

    fn filter(&mut self) {
        let needle = fold_name(&self.query);
        self.matches = self
            .names
            .iter()
            .enumerate()
            .filter(|(_, n)| n.contains(&needle))
            .map(|(i, _)| i)
            .collect();
        self.sel = 0;
        self.scroll = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::explorer::files::ListedFrom;

    fn list(paths: &[&str]) -> FileList {
        FileList {
            paths: paths.iter().map(|p| p.to_string()).collect(),
            from: ListedFrom::Walk,
            partial: false,
        }
    }

    #[test]
    fn narrows_by_file_name_ignoring_case_not_by_folder() {
        let mut f = Finder::new(FinderKind::File);
        f.set_list(list(&["docs/guide.md", "guides/a.md", "GUIDE-2.md"]));
        f.set_query("guide");
        let found: Vec<&str> = f
            .matches
            .iter()
            .map(|&i| f.list.as_ref().unwrap().paths[i].as_str())
            .collect();
        assert_eq!(found, ["docs/guide.md", "GUIDE-2.md"]);
        f.move_by(5);
        assert_eq!(f.selected(), Some("GUIDE-2.md"));
    }

    #[test]
    fn offers_every_folder_holding_a_file_once_in_order() {
        let folders = folder_list(&list(&[
            "README.md",
            "docs/guide.md",
            "docs/deep/x.sh",
            "src/a.ts",
            "docs/b.md",
        ]));
        assert_eq!(folders.paths, ["docs", "docs/deep", "src"]);
        assert_eq!(fold_name("Cafe\u{301}"), "café");
    }
}
