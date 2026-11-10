// The find-a-file box (`o` / `p` in browse mode), the cd box (`l` in the explorer) and the commit
// box (`B`): a query, which files it searches (the usual ones or all, Tab switches), the files (or
// folders) whose name contains the query (whose path does, when the query holds a `/`), or the
// commits whose line does, and the selected one.
// Drawing and keys are the viewer's; this holds only the state.
use std::collections::HashSet;

use unicode_normalization::UnicodeNormalization;

use super::commits::{COMMIT_LIMIT, Commit};
use super::files::{FileList, FileScope, ListedFrom};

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

/// What the box lists: files to open, folders to browse (`cd`), or commits for `d` to compare
/// against.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FinderKind {
    File,
    Folder,
    Commit,
}

#[derive(Clone, Debug)]
pub struct Finder {
    pub kind: FinderKind,
    /// Which files it searches; None for the commit box, which lists no files.
    pub scope: Option<FileScope>,
    pub query: String,
    /// Index into `matches` of the selected entry.
    pub sel: usize,
    /// The first match drawn.
    pub scroll: usize,
    /// None while the files are being listed.
    pub list: Option<FileList>,
    /// Why the files could not be listed.
    pub error: Option<String>,
    /// Indices into `list.paths` whose name (or path, see `filter`) contains the query, in list
    /// order.
    pub matches: Vec<usize>,
    /// Each path's file name (a commit's whole line), folded once (see `fold_name`).
    names: Vec<String>,
    /// Each whole path (a commit's whole line), folded once; a folder's with a `/` after it, so
    /// `docs/` finds `docs` itself.
    paths: Vec<String>,
    /// The commit box's commits, newest first: `list` holds their lines, in the same order.
    commits: Vec<Commit>,
}

impl Finder {
    pub fn new(kind: FinderKind) -> Finder {
        let scope = match kind {
            FinderKind::File | FinderKind::Folder => Some(FileScope::Usual),
            FinderKind::Commit => None,
        };
        Finder {
            kind,
            scope,
            query: String::new(),
            sel: 0,
            scroll: 0,
            list: None,
            error: None,
            matches: Vec::new(),
            names: Vec::new(),
            paths: Vec::new(),
            commits: Vec::new(),
        }
    }

    /// The commit box's list: each commit as one line (short hash, when, subject), matched whole.
    pub fn set_commits(&mut self, commits: Vec<Commit>) {
        let paths: Vec<String> = commits.iter().map(commit_line).collect();
        self.names = paths.iter().map(|line| fold_name(line)).collect();
        self.paths = self.names.clone();
        self.list = Some(FileList {
            paths,
            from: ListedFrom::Git,
            partial: commits.len() >= COMMIT_LIMIT,
        });
        self.commits = commits;
        self.filter();
    }

    /// The selected commit and its place in the listing (0: the newest, HEAD's).
    pub fn selected_commit(&self) -> Option<(usize, &Commit)> {
        let i = *self.matches.get(self.sel)?;
        Some((i, self.commits.get(i)?))
    }

    /// The commit at `i` in the listing (an index `matches` holds).
    pub fn commit(&self, i: usize) -> Option<&Commit> {
        self.commits.get(i)
    }

    /// The list to search; a new list for the one shown (the folder changed) keeps the selected
    /// path selected while it is still listed and matches.
    pub fn set_list(&mut self, list: FileList) {
        let kept = self.selected().map(str::to_string);
        self.commits.clear();
        self.names = list
            .paths
            .iter()
            .map(|p| fold_name(p.rsplit('/').next().unwrap_or(p)))
            .collect();
        let tail = match self.kind {
            FinderKind::Folder => "/",
            FinderKind::File | FinderKind::Commit => "",
        };
        self.paths = list
            .paths
            .iter()
            .map(|p| format!("{}{tail}", fold_name(p)))
            .collect();
        self.list = Some(list);
        self.filter();
        let Some(kept) = kept else {
            return;
        };
        let at = self.matches.iter().position(|&i| {
            self.list
                .as_ref()
                .and_then(|l| l.paths.get(i))
                .is_some_and(|p| *p == kept)
        });
        if let Some(at) = at {
            self.sel = at;
        }
    }

    /// Search the other scope: the list is gone until the caller hands over that scope's. The
    /// query stays. The commit box has none to switch: false.
    pub fn switch_scope(&mut self) -> bool {
        let Some(scope) = self.scope else {
            return false;
        };
        self.scope = match scope {
            FileScope::Usual => Some(FileScope::All),
            FileScope::All => Some(FileScope::Usual),
        };
        self.list = None;
        self.error = None;
        self.names.clear();
        self.paths.clear();
        self.matches.clear();
        self.sel = 0;
        self.scroll = 0;
        true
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

    /// A query without a `/` narrows by file name, so `src` does not list every file under
    /// `src/`; one with a `/` narrows by the whole path relative to the browsed folder, a leading
    /// `/` dropped (the paths have none). A commit's line is not a path: matched whole, as typed.
    fn filter(&mut self) {
        let query = match self.kind {
            FinderKind::Commit => self.query.as_str(),
            FinderKind::File | FinderKind::Folder => self.query.trim_start_matches('/'),
        };
        let needle = fold_name(query);
        let haystack = if self.query.contains('/') {
            &self.paths
        } else {
            &self.names
        };
        self.matches = haystack
            .iter()
            .enumerate()
            .filter(|(_, n)| n.contains(&needle))
            .map(|(i, _)| i)
            .collect();
        self.sel = 0;
        self.scroll = 0;
    }
}

/// A commit as the box shows and matches it.
fn commit_line(commit: &Commit) -> String {
    format!("{} {} {}", commit.short(), commit.when, commit.subject)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::explorer::files::ListedFrom;
    use crate::explorer::test_repo::test_commit;

    fn list(paths: &[&str]) -> FileList {
        FileList {
            paths: paths.iter().map(|p| p.to_string()).collect(),
            from: ListedFrom::Walk,
            partial: false,
        }
    }

    #[test]
    fn a_new_list_keeps_the_selected_path_while_it_matches() {
        let mut f = Finder::new(FinderKind::File);
        f.set_list(list(&["a.md", "b.md", "c.md"]));
        f.move_by(2);
        // The folder changed: a file appears before the selected one.
        f.set_list(list(&["a.md", "aa.md", "b.md", "c.md"]));
        assert_eq!(f.selected(), Some("c.md"));
        // The selected file is gone: the selection goes back to the top.
        f.set_list(list(&["a.md", "b.md"]));
        assert_eq!(f.selected(), Some("a.md"));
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
    fn a_query_with_a_slash_narrows_by_the_whole_path_leading_slash_dropped() {
        let mut f = Finder::new(FinderKind::File);
        f.set_list(list(&["docs/guide.md", "guides/a.md", "GUIDE-2.md"]));
        let found = |f: &Finder| -> Vec<String> {
            f.matches
                .iter()
                .map(|&i| f.list.as_ref().unwrap().paths[i].clone())
                .collect()
        };
        f.set_query("docs/gui");
        assert_eq!(found(&f), ["docs/guide.md"]);
        f.set_query("/Docs/Guide.md");
        assert_eq!(found(&f), ["docs/guide.md"]);
        f.set_query("guides/");
        assert_eq!(found(&f), ["guides/a.md"]);
        f.set_query("/");
        assert_eq!(found(&f).len(), 3);
        f.set_query("docs");
        assert_eq!(found(&f), Vec::<String>::new());
    }

    #[test]
    fn the_cd_box_takes_a_folder_path_too() {
        let mut f = Finder::new(FinderKind::Folder);
        f.set_list(folder_list(&list(&["docs/deep/x.sh", "src/deep/y.sh"])));
        f.set_query("deep");
        assert_eq!(f.matches.len(), 2);
        f.set_query("docs/deep");
        assert_eq!(f.selected(), Some("docs/deep"));
        f.set_query("docs/");
        let found: Vec<&str> = f
            .matches
            .iter()
            .map(|&i| f.list.as_ref().unwrap().paths[i].as_str())
            .collect();
        assert_eq!(found, ["docs", "docs/deep"]);
    }

    #[test]
    fn switching_scope_keeps_the_query_and_waits_for_the_other_list() {
        let mut f = Finder::new(FinderKind::File);
        f.set_list(list(&["guide.md"]));
        f.set_query("guide");
        assert!(f.switch_scope());
        assert_eq!(f.scope, Some(FileScope::All));
        assert_eq!((f.query.as_str(), f.list.is_none()), ("guide", true));
        assert_eq!(f.selected(), None);
        f.set_list(list(&["guide.md", "target/guide.md"]));
        assert_eq!(f.matches.len(), 2);
    }

    #[test]
    fn matches_a_commit_by_its_whole_line_slashes_included() {
        let mut f = Finder::new(FinderKind::Commit);
        f.set_commits(vec![
            test_commit('a', "Fix src/main.rs"),
            test_commit('b', "Docs"),
        ]);
        f.set_query("src/main");
        assert_eq!(
            f.selected_commit().map(|(i, c)| (i, c.short())),
            Some((0, "aaaaaaa"))
        );
        f.set_query("bbbb");
        assert_eq!(f.selected_commit().map(|(i, _)| i), Some(1));
        f.set_query("/");
        assert_eq!(f.matches, [0]);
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
