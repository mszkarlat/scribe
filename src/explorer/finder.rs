// The find-a-file box (`o` in browse mode), the cd box (`l` in the explorer), the project box
// (`p`) and the commit box (`b`): a query, which files it searches (the usual ones or all, Tab
// switches), the files (or folders, or projects) whose name contains the query (whose path does,
// when the query holds a `/`), closest first, or the commits whose line does, newest first under
// the work tree, and the selected one (in the commit box, with the other end of a run of commits,
// once marked).
// Drawing and keys are the viewer's; this holds only the state.
use std::collections::HashSet;
use std::sync::Arc;
use std::thread;

use unicode_normalization::UnicodeNormalization;

use super::commits::{COMMIT_LIMIT, Commit, CommitRow};
use super::files::{FileList, FileScope, ListedFrom};

/// A name as compared: composed (macOS may store `é` as `e` plus an accent, a typed one is one
/// character) and lower-cased. Plain ASCII, nearly every path, has nothing to compose and lowers
/// byte by byte: thirty times quicker on a home folder's 200,000 paths.
pub fn fold_name(name: &str) -> String {
    if name.is_ascii() {
        return name.to_ascii_lowercase();
    }
    name.nfc().collect::<String>().to_lowercase()
}

/// Every folder a walk met, then every folder that holds a listed file, as relative `/`-separated
/// paths, each once. A walk names its folders, so an empty or unreadable one is offered; git names
/// only files, so in its list a folder with no listed file in it is not.
pub fn folder_list(list: &FileList) -> FileList {
    let mut seen: HashSet<&str> = list.folders.iter().map(String::as_str).collect();
    let mut paths: Vec<String> = list.folders.clone();
    for path in &list.paths {
        for (at, _) in path.match_indices('/') {
            let folder = &path[..at];
            if seen.insert(folder) {
                paths.push(folder.to_string());
            }
        }
    }
    FileList {
        folders: Vec::new(),
        paths,
        from: list.from,
        partial: list.partial,
    }
}

/// A list made ready to search. Folding every path is too slow for the UI thread with a home
/// folder's files, so it is done once, where the list is made, and the result is only read after.
#[derive(Debug)]
pub struct SearchList {
    pub list: Arc<FileList>,
    /// Each path's file name (a commit's whole line), folded once (see `fold_name`).
    names: Vec<String>,
    /// Each whole path (a commit's whole line), folded once; a folder's with a `/` after it, so
    /// `docs/` finds `docs` itself.
    paths: Vec<String>,
    /// Each path's depth and length, as they sit in its sort key (see `shape_of`).
    shapes: Vec<u64>,
}

impl SearchList {
    /// `tail` goes after each folded path: `/` for folders.
    fn new(list: Arc<FileList>, tail: &str) -> SearchList {
        let names = list
            .paths
            .iter()
            .map(|p| fold_name(p.rsplit('/').next().unwrap_or(p)))
            .collect();
        let paths: Vec<String> = list
            .paths
            .iter()
            .map(|p| format!("{}{tail}", fold_name(p)))
            .collect();
        let shapes = paths.iter().map(|p| shape_of(p)).collect();
        SearchList {
            list,
            names,
            paths,
            shapes,
        }
    }

    /// The commit box's rows are matched by their whole line and never ranked: no shapes.
    fn of_commits(rows: &[CommitRow], partial: bool) -> SearchList {
        let paths: Vec<String> = rows.iter().map(row_line).collect();
        let names: Vec<String> = paths.iter().map(|line| fold_name(line)).collect();
        SearchList {
            list: Arc::new(FileList {
                folders: Vec::new(),
                paths,
                from: ListedFrom::Git,
                partial,
            }),
            paths: names.clone(),
            names,
            shapes: Vec::new(),
        }
    }
}

/// From this many paths a list is freed on its own thread: freeing a home folder's stalls the keys.
const FREED_ELSEWHERE: usize = 10_000;

impl Drop for SearchList {
    fn drop(&mut self) {
        if self.paths.len() < FREED_ELSEWHERE {
            return;
        }
        let empty = FileList {
            folders: Vec::new(),
            paths: Vec::new(),
            from: self.list.from,
            partial: self.list.partial,
        };
        let list = std::mem::replace(&mut self.list, Arc::new(empty));
        let names = std::mem::take(&mut self.names);
        let paths = std::mem::take(&mut self.paths);
        // No thread to be had: the closure is dropped here, which frees them all the same.
        let _ = thread::Builder::new().spawn(move || drop((list, names, paths)));
    }
}

/// A listing, ready to search for the boxes that have asked for it. Built on a listing thread
/// and shared: opening a box or switching what it searches copies nothing. Each kind is prepared
/// only when its box asks, so the cd box does not wait for every file's name to be folded.
#[derive(Clone, Debug)]
pub struct Listed {
    list: Arc<FileList>,
    files: Option<Arc<SearchList>>,
    folders: Option<Arc<SearchList>>,
}

impl Listed {
    pub fn new(list: FileList, kind: FinderKind) -> Listed {
        let listed = Listed {
            list: Arc::new(list),
            files: None,
            folders: None,
        };
        listed.ready_for(kind)
    }

    /// The same listing, ready for the box of `kind` too.
    pub fn ready_for(mut self, kind: FinderKind) -> Listed {
        if self.search(kind).is_some() {
            return self;
        }
        match kind {
            FinderKind::Folder => {
                let folders = Arc::new(folder_list(&self.list));
                self.folders = Some(Arc::new(SearchList::new(folders, "/")));
            }
            FinderKind::File | FinderKind::Commit | FinderKind::Project => {
                let files = Arc::clone(&self.list);
                self.files = Some(Arc::new(SearchList::new(files, "")));
            }
        }
        self
    }

    /// What the box of `kind` searches, if it is prepared.
    pub fn search(&self, kind: FinderKind) -> Option<&Arc<SearchList>> {
        match kind {
            FinderKind::Folder => self.folders.as_ref(),
            FinderKind::File | FinderKind::Commit | FinderKind::Project => self.files.as_ref(),
        }
    }
}

/// What the box lists: files to open, folders to browse (`cd`), commits for `d` to compare
/// against, or git projects to browse (absolute paths, under the config's `project-roots`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FinderKind {
    File,
    Folder,
    Commit,
    Project,
}

#[derive(Clone, Debug)]
pub struct Finder {
    pub kind: FinderKind,
    /// Which files it searches; None for the commit and project boxes, which list no files.
    pub scope: Option<FileScope>,
    pub query: String,
    /// Index into `matches` of the selected entry.
    pub sel: usize,
    /// The first match drawn.
    pub scroll: usize,
    /// None while the files are being listed.
    pub search: Option<Arc<SearchList>>,
    /// Why the files could not be listed.
    pub error: Option<String>,
    /// `search` holds the files walked so far: more are coming.
    pub growing: bool,
    /// Indices into the list's paths whose name (or path, see `filter`) contains the query, closest
    /// first (see `rank`); in list order for an empty query and for commits.
    pub matches: Vec<usize>,
    /// The commit box's rows, the work tree then the commits newest first: `search` holds their
    /// lines, in the same order.
    rows: Vec<CommitRow>,
    /// The commit box: the row (an index into `rows`, which typing never changes) marked as one
    /// end of a run of commits; the selected row is the other.
    mark: Option<usize>,
}

impl Finder {
    pub fn new(kind: FinderKind) -> Finder {
        let scope = match kind {
            FinderKind::File | FinderKind::Folder => Some(FileScope::Usual),
            FinderKind::Commit | FinderKind::Project => None,
        };
        Finder {
            kind,
            scope,
            query: String::new(),
            sel: 0,
            scroll: 0,
            search: None,
            error: None,
            growing: false,
            matches: Vec::new(),
            rows: Vec::new(),
            mark: None,
        }
    }

    /// The commit box's list: the work tree on top, then each commit as one line (short hash,
    /// when, subject), matched whole.
    pub fn set_commits(&mut self, commits: Vec<Commit>) {
        let partial = commits.len() >= COMMIT_LIMIT;
        let mut rows = vec![CommitRow::WorkTree];
        rows.extend(commits.into_iter().map(CommitRow::Commit));
        self.search = Some(Arc::new(SearchList::of_commits(&rows, partial)));
        self.rows = rows;
        self.mark = None;
        self.filter();
    }

    /// The list searched, once it is listed.
    pub fn list(&self) -> Option<&FileList> {
        self.search.as_ref().map(|search| search.list.as_ref())
    }

    /// The matches and the entries listed, for the box's count: the commit box's work tree row is
    /// not a commit, so it is not counted.
    pub fn counts(&self) -> (usize, usize) {
        let listed = self.list().map_or(0, |l| l.paths.len());
        if self.kind != FinderKind::Commit {
            return (self.matches.len(), listed);
        }
        let commits = |i: &&usize| matches!(self.rows.get(**i), Some(CommitRow::Commit(_)));
        let found = self.matches.iter().filter(commits).count();
        (found, listed.saturating_sub(1))
    }

    /// The commit box's row at `i` (an index `matches` holds).
    pub fn row(&self, i: usize) -> Option<&CommitRow> {
        self.rows.get(i)
    }

    /// The index into `rows` of the selected row.
    fn selected_row(&self) -> Option<usize> {
        let i = *self.matches.get(self.sel)?;
        self.rows.get(i).map(|_| i)
    }

    /// Space in the commit box: mark the selected row as one end of a run, or unmark it.
    pub fn toggle_mark(&mut self) {
        let Some(i) = self.selected_row() else {
            return;
        };
        self.mark = if self.mark == Some(i) { None } else { Some(i) };
    }

    pub fn mark(&self) -> Option<usize> {
        self.mark
    }

    /// The rows between the mark and the selection, both included, by their index in `rows`;
    /// the selected row alone with none marked.
    pub fn picked_range(&self) -> Option<(usize, usize)> {
        let at = self.selected_row()?;
        let other = self.mark.unwrap_or(at);
        Some((at.min(other), at.max(other)))
    }

    /// Enter in the commit box: the newer and the older end of what is picked (the same row for
    /// one alone).
    pub fn picked_rows(&self) -> Option<(&CommitRow, &CommitRow)> {
        let (newer, older) = self.picked_range()?;
        Some((self.rows.get(newer)?, self.rows.get(older)?))
    }

    /// The list to search; a new list for the one shown (the folder changed) keeps the selected
    /// path selected while it is still listed and matches.
    pub fn set_list(&mut self, search: Arc<SearchList>) {
        let kept = self.selected().map(str::to_string);
        self.rows.clear();
        self.mark = None;
        self.search = Some(search);
        self.filter();
        let Some(kept) = kept else {
            return;
        };
        let at = self
            .matches
            .iter()
            .position(|&i| self.list().and_then(|l| l.paths.get(i)) == Some(&kept));
        if let Some(at) = at {
            self.sel = at;
        }
    }

    /// A longer list from the walk under way (`more`: still walking), or its whole list once done.
    /// Unless the selection was moved, the top match stays selected, so Enter opens the closest
    /// match found so far rather than whichever was first when fewer files were in.
    pub fn grow_list(&mut self, search: Arc<SearchList>, more: bool) {
        self.growing = more;
        if self.sel != 0 {
            self.set_list(search);
            return;
        }
        self.search = Some(search);
        self.filter();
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
        self.search = None;
        self.error = None;
        self.growing = false;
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
        Some(self.list()?.paths.get(i)?.as_str())
    }

    /// The wheel: scroll the list `delta` rows of `visible`, within its ends. The selection stays
    /// put unless that would take it off screen; then it is kept at the edge it would cross.
    pub fn scroll_by(&mut self, delta: isize, visible: usize) {
        let max = self.matches.len().saturating_sub(visible) as isize;
        self.scroll = (self.scroll as isize + delta).clamp(0, max.max(0)) as usize;
        let last = self.matches.len().saturating_sub(1);
        let bottom = (self.scroll + visible).saturating_sub(1).min(last);
        self.sel = self.sel.clamp(self.scroll.min(bottom), bottom);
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

    /// A query without a `/` narrows by file name; in the file box, files whose folders hold it
    /// follow every name match, so `.androidkeys` finds the files in `.androidkeys/` without
    /// `src` burying `main.rs` under every file in `src/`. One with a `/` narrows by the whole
    /// path relative to the browsed folder, a leading `/` dropped (the paths have none). A
    /// commit's line is not a path: matched whole, as typed, and kept newest first. Paths are
    /// ranked, so `src` lists `src` before `functions/src`.
    fn filter(&mut self) {
        self.sel = 0;
        self.scroll = 0;
        let Some(search) = &self.search else {
            self.matches.clear();
            return;
        };
        let query = match self.kind {
            FinderKind::Commit => self.query.as_str(),
            FinderKind::File | FinderKind::Folder => self.query.trim_start_matches('/'),
            // A project's path is absolute: a leading `/` is part of it.
            FinderKind::Project => self.query.as_str(),
        };
        let needle = fold_name(query);
        let by_path = self.query.contains('/');
        let haystack = if by_path {
            &search.paths
        } else {
            &search.names
        };
        if self.kind == FinderKind::Commit || needle.is_empty() {
            self.matches = listed_matches(haystack, &needle);
            return;
        }
        // Only the file box looks in the folders: the cd box's names are the folders already,
        // and a project's path is mostly the folders above it.
        let folders = if self.kind == FinderKind::File && !by_path {
            Some(search.paths.as_slice())
        } else {
            None
        };
        self.matches = ranked_matches(haystack, folders, &search.shapes, &needle);
    }
}

/// The indices of the texts holding `needle`, in list order.
fn listed_matches(texts: &[String], needle: &str) -> Vec<usize> {
    texts
        .iter()
        .enumerate()
        .filter(|(_, text)| text.contains(needle))
        .map(|(i, _)| i)
        .collect()
}

/// The indices of the texts holding `needle`, closest first, then, given `folders` (each text's
/// whole path), of those whose path alone holds it. This runs on every key typed, over up to
/// `FILE_LIMIT` paths, so the keys are plain integers: sorting them is what keeps it quick.
fn ranked_matches(
    texts: &[String],
    folders: Option<&[String]>,
    shapes: &[u64],
    needle: &str,
) -> Vec<usize> {
    let mut keys = Vec::new();
    for (i, text) in texts.iter().enumerate() {
        if text.contains(needle) {
            keys.push(sort_key(closeness(text, needle), shapes[i], i));
            continue;
        }
        let Some(folders) = folders else {
            continue;
        };
        if folders[i].contains(needle) {
            keys.push(sort_key(Closeness::Folder, shapes[i], i));
        }
    }
    keys.sort_unstable();
    keys.into_iter()
        .map(|key| (key & INDEX_MASK) as usize)
        .collect()
}

/// How closely a name or path holds the query, best first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Closeness {
    /// The whole text, or the text without its extension (`main` for `main.rs`).
    Exact,
    Prefix,
    /// At the start of a folder or file name inside a path.
    Segment,
    /// After another separator such as `-`, `_` or `.`.
    Word,
    Inside,
    /// Not in the file's name but in a folder above it.
    Folder,
}

/// Where `needle`, which `text` contains, sits in it. Both are folded.
fn closeness(text: &str, needle: &str) -> Closeness {
    let wanted = needle.trim_end_matches('/');
    if text.starts_with(wanted) {
        let whole = text.trim_end_matches('/');
        let stem = match whole.rsplit_once('.') {
            Some((stem, ext)) if !ext.contains('/') => stem,
            _ => whole,
        };
        if whole == wanted || stem == wanted {
            return Closeness::Exact;
        }
        if text.starts_with(needle) {
            return Closeness::Prefix;
        }
    }
    let mut best = Closeness::Inside;
    for (at, _) in text.match_indices(needle) {
        match text[..at].chars().next_back() {
            Some('/') => return Closeness::Segment,
            Some(c) if c.is_alphanumeric() => {}
            _ => best = Closeness::Word,
        }
    }
    best
}

// A match's sort key as one number, compared from the top bits down: how close it is, how few
// folders deep, how short, then its place in the list, so equal matches keep their order.
const CLOSENESS_SHIFT: u32 = 61;
const DEPTH_SHIFT: u32 = 48;
const LENGTH_SHIFT: u32 = 32;
const DEPTH_MAX: u64 = (1 << 13) - 1;
const LENGTH_MAX: u64 = (1 << 16) - 1;
const INDEX_MASK: u64 = (1 << LENGTH_SHIFT) - 1;

/// A folded path's depth and length, in their places in the sort key.
fn shape_of(path: &str) -> u64 {
    let whole = path.trim_end_matches('/');
    let depth = (whole.matches('/').count() as u64).min(DEPTH_MAX);
    let length = (whole.len() as u64).min(LENGTH_MAX);
    (depth << DEPTH_SHIFT) | (length << LENGTH_SHIFT)
}

fn sort_key(closeness: Closeness, shape: u64, index: usize) -> u64 {
    ((closeness as u64) << CLOSENESS_SHIFT) | shape | index as u64
}

/// A row of the commit box as it is matched.
fn row_line(row: &CommitRow) -> String {
    match row {
        CommitRow::WorkTree => WORK_TREE_LINE.to_string(),
        CommitRow::Commit(commit) => {
            format!("{} {} {}", commit.short(), commit.when, commit.subject)
        }
    }
}

/// The commit box's top row: what is not committed yet.
const WORK_TREE_LINE: &str = "work tree uncommitted changes";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::explorer::files::ListedFrom;
    use crate::explorer::test_repo::test_commit;

    fn list(paths: &[&str]) -> FileList {
        FileList {
            folders: Vec::new(),
            paths: paths.iter().map(|p| p.to_string()).collect(),
            from: ListedFrom::Walk,
            partial: false,
        }
    }

    fn searched(paths: &[&str], kind: FinderKind) -> Arc<SearchList> {
        let listed = Listed::new(list(paths), kind);
        Arc::clone(listed.search(kind).unwrap())
    }

    fn files(paths: &[&str]) -> Arc<SearchList> {
        searched(paths, FinderKind::File)
    }

    fn folders(paths: &[&str]) -> Arc<SearchList> {
        searched(paths, FinderKind::Folder)
    }

    fn found(f: &Finder) -> Vec<&str> {
        let paths = &f.list().unwrap().paths;
        f.matches.iter().map(|&i| paths[i].as_str()).collect()
    }

    #[test]
    fn the_sort_key_weighs_closeness_then_depth_then_length_then_place() {
        let key = |closeness, path: &str, index| sort_key(closeness, shape_of(path), index);
        assert!(key(Closeness::Exact, "a/b/long", 9) < key(Closeness::Prefix, "a", 0));
        assert!(key(Closeness::Prefix, "a/long", 9) < key(Closeness::Prefix, "a/b/c", 0));
        assert!(key(Closeness::Prefix, "a/b", 9) < key(Closeness::Prefix, "a/bc", 0));
        assert!(key(Closeness::Prefix, "a/b", 1) < key(Closeness::Prefix, "c/d", 2));
        // A length or depth past its field stops there, and never reaches the field above it.
        let long = "a".repeat(70_000);
        assert!(key(Closeness::Prefix, &long, 9) < key(Closeness::Prefix, "a/b", 0));
        let deep = format!("{}b", "a/".repeat(9_000));
        assert!(key(Closeness::Exact, &deep, 9) < key(Closeness::Prefix, "a", 0));
    }

    #[test]
    fn a_listing_prepares_only_what_its_box_asked_for_and_keeps_it() {
        let listed = Listed::new(list(&["docs/a.md"]), FinderKind::Folder);
        assert!(listed.search(FinderKind::File).is_none());
        let folders = Arc::clone(listed.search(FinderKind::Folder).unwrap());
        let both = listed.ready_for(FinderKind::File);
        assert!(both.search(FinderKind::File).is_some());
        assert!(Arc::ptr_eq(
            both.search(FinderKind::Folder).unwrap(),
            &folders
        ));
    }

    #[test]
    fn the_nearest_folder_of_a_name_comes_first() {
        let mut f = Finder::new(FinderKind::Folder);
        f.set_list(folders(&[
            "functions/src/a.ts",
            "lib/my-src/b.ts",
            "lib/srcs/c.ts",
            "src/d.ts",
        ]));
        f.set_query("src");
        assert_eq!(
            found(&f),
            ["src", "functions/src", "lib/srcs", "lib/my-src"]
        );
        f.set_query("src/");
        assert_eq!(found(&f), ["src", "functions/src", "lib/my-src"]);
    }

    #[test]
    fn a_path_query_lists_the_nearest_folders_files_first() {
        let mut f = Finder::new(FinderKind::File);
        f.set_list(files(&["functions/src/a.ts", "src/b.ts", "src/deep/c.ts"]));
        f.set_query("src/");
        assert_eq!(
            found(&f),
            ["src/b.ts", "src/deep/c.ts", "functions/src/a.ts"]
        );
    }

    #[test]
    fn the_wheel_scrolls_the_list_and_keeps_the_selection_on_screen() {
        let names: Vec<String> = (0..20).map(|i| format!("f{i:02}.md")).collect();
        let paths: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut f = Finder::new(FinderKind::File);
        f.set_list(files(&paths));
        f.move_by(4);
        f.scroll_by(3, 10);
        assert_eq!(
            (f.scroll, f.sel),
            (3, 4),
            "the list moves, the selection stays"
        );
        f.scroll_by(3, 10);
        assert_eq!((f.scroll, f.sel), (6, 6), "kept at the top edge");
        f.scroll_by(30, 10);
        assert_eq!((f.scroll, f.sel), (10, 10), "not past the end");
        f.move_by(9);
        f.scroll_by(-3, 10);
        assert_eq!((f.scroll, f.sel), (7, 16), "kept at the bottom edge");
        f.scroll_by(-30, 10);
        assert_eq!((f.scroll, f.sel), (0, 9), "not above the top");
        let mut short = Finder::new(FinderKind::File);
        short.set_list(files(&["a.md", "b.md"]));
        short.scroll_by(3, 10);
        assert_eq!((short.scroll, short.sel), (0, 0), "a list that fits stays");
        let mut empty = Finder::new(FinderKind::File);
        empty.scroll_by(3, 10);
        assert_eq!((empty.scroll, empty.sel), (0, 0));
    }

    #[test]
    fn an_exact_name_beats_a_shallower_partial_one() {
        let mut f = Finder::new(FinderKind::File);
        f.set_list(files(&["main-old.rs", "remain.rs", "src/main.rs"]));
        f.set_query("main");
        assert_eq!(found(&f), ["src/main.rs", "main-old.rs", "remain.rs"]);
    }

    #[test]
    fn an_empty_query_keeps_the_list_order() {
        let mut f = Finder::new(FinderKind::File);
        f.set_list(files(&["z/deep/a.md", "b.md"]));
        assert_eq!(found(&f), ["z/deep/a.md", "b.md"]);
        f.set_query("/");
        assert_eq!(found(&f), ["z/deep/a.md", "b.md"]);
    }

    #[test]
    fn a_new_list_keeps_the_selection_among_ranked_matches() {
        let mut f = Finder::new(FinderKind::Folder);
        f.set_list(folders(&["functions/src/a.ts", "src/b.ts"]));
        f.set_query("src");
        f.move_by(1);
        assert_eq!(f.selected(), Some("functions/src"));
        f.set_list(folders(&["app/src/c.ts", "functions/src/a.ts", "src/b.ts"]));
        assert_eq!(f.selected(), Some("functions/src"));
    }

    #[test]
    fn commits_stay_newest_first_however_they_match() {
        let mut f = Finder::new(FinderKind::Commit);
        f.set_commits(vec![
            test_commit('a', "Rework the fix"),
            test_commit('b', "fix"),
        ]);
        f.set_query("fix");
        // Under the work tree's row, which "fix" does not match.
        assert_eq!(f.matches, [1, 2]);
    }

    #[test]
    fn the_commit_box_picks_one_row_or_the_run_between_the_mark_and_the_selection() {
        let mut f = Finder::new(FinderKind::Commit);
        let (a, b, c) = (
            test_commit('a', "alpha"),
            test_commit('b', "bravo"),
            test_commit('c', "charlie"),
        );
        f.set_commits(vec![a.clone(), b, c.clone()]);
        assert_eq!(f.counts(), (3, 3), "the work tree's row is not a commit");
        assert_eq!(
            f.picked_rows(),
            Some((&CommitRow::WorkTree, &CommitRow::WorkTree))
        );
        f.move_by(3);
        f.toggle_mark();
        // Narrowing to another row keeps the mark: the run is between the two, either way up.
        f.set_query("alpha");
        assert_eq!(f.counts(), (1, 3));
        let (alpha, charlie) = (CommitRow::Commit(a), CommitRow::Commit(c));
        assert_eq!(f.picked_rows(), Some((&alpha, &charlie)));
        assert_eq!(f.picked_range(), Some((1, 3)));
        f.set_query("");
        f.move_by(3);
        f.toggle_mark();
        assert_eq!(f.mark(), None, "Space on the marked row unmarks it");
        assert_eq!(f.picked_rows(), Some((&charlie, &charlie)));
    }

    #[test]
    fn a_new_list_keeps_the_selected_path_while_it_matches() {
        let mut f = Finder::new(FinderKind::File);
        f.set_list(files(&["a.md", "b.md", "c.md"]));
        f.move_by(2);
        // The folder changed: a file appears before the selected one.
        f.set_list(files(&["a.md", "aa.md", "b.md", "c.md"]));
        assert_eq!(f.selected(), Some("c.md"));
        // The selected file is gone: the selection goes back to the top.
        f.set_list(files(&["a.md", "b.md"]));
        assert_eq!(f.selected(), Some("a.md"));
    }

    #[test]
    fn narrows_by_file_name_ignoring_case_folders_after() {
        let mut f = Finder::new(FinderKind::File);
        f.set_list(files(&["docs/guide.md", "guides/a.md", "GUIDE-2.md"]));
        f.set_query("guide");
        let found: Vec<&str> = f
            .matches
            .iter()
            .map(|&i| f.list().unwrap().paths[i].as_str())
            .collect();
        assert_eq!(found, ["docs/guide.md", "GUIDE-2.md", "guides/a.md"]);
        f.move_by(5);
        assert_eq!(f.selected(), Some("guides/a.md"));
    }

    #[test]
    fn a_query_with_a_slash_narrows_by_the_whole_path_leading_slash_dropped() {
        let mut f = Finder::new(FinderKind::File);
        f.set_list(files(&["docs/guide.md", "guides/a.md", "GUIDE-2.md"]));
        let found = |f: &Finder| -> Vec<String> {
            f.matches
                .iter()
                .map(|&i| f.list().unwrap().paths[i].clone())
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
    }

    #[test]
    fn a_name_query_finds_the_files_in_a_matching_folder_after_the_names() {
        let mut f = Finder::new(FinderKind::File);
        f.set_list(files(&[
            "deep/.androidkeys/b.jks",
            ".androidkeys/a.jks",
            "notes/androidkeys.md",
            "src/main.rs",
        ]));
        f.set_query(".androidkeys");
        assert_eq!(found(&f), [".androidkeys/a.jks", "deep/.androidkeys/b.jks"]);
        f.set_query("androidkeys");
        assert_eq!(
            found(&f),
            [
                "notes/androidkeys.md",
                ".androidkeys/a.jks",
                "deep/.androidkeys/b.jks"
            ]
        );
        f.set_query("main");
        assert_eq!(found(&f), ["src/main.rs"]);
    }

    #[test]
    fn the_cd_box_takes_a_folder_path_too() {
        let mut f = Finder::new(FinderKind::Folder);
        f.set_list(folders(&["docs/deep/x.sh", "src/deep/y.sh"]));
        f.set_query("deep");
        assert_eq!(f.matches.len(), 2);
        f.set_query("docs/deep");
        assert_eq!(f.selected(), Some("docs/deep"));
        f.set_query("docs/");
        let found: Vec<&str> = f
            .matches
            .iter()
            .map(|&i| f.list().unwrap().paths[i].as_str())
            .collect();
        assert_eq!(found, ["docs", "docs/deep"]);
    }

    #[test]
    fn switching_scope_keeps_the_query_and_waits_for_the_other_list() {
        let mut f = Finder::new(FinderKind::File);
        f.set_list(files(&["guide.md"]));
        f.set_query("guide");
        assert!(f.switch_scope());
        assert_eq!(f.scope, Some(FileScope::All));
        assert_eq!((f.query.as_str(), f.list().is_none()), ("guide", true));
        assert_eq!(f.selected(), None);
        f.set_list(files(&["guide.md", "target/guide.md"]));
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
        assert_eq!(f.picked_range(), Some((1, 1)));
        f.set_query("bbbb");
        assert_eq!(f.picked_range(), Some((2, 2)));
        f.set_query("/");
        assert_eq!(f.matches, [1]);
        f.set_query("uncommitted");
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

    #[test]
    fn a_walks_folders_come_first_each_once_whatever_they_hold() {
        let mut walked = list(&["etc/hosts", "etc/ssh/config", "opt/tools/bin/x"]);
        walked.folders = ["empty", "etc", "opt", "etc/ssh", "opt/tools"]
            .map(String::from)
            .to_vec();
        // `opt/tools/bin`: a folder known only by its file is still offered.
        assert_eq!(
            folder_list(&walked).paths,
            [
                "empty",
                "etc",
                "opt",
                "etc/ssh",
                "opt/tools",
                "opt/tools/bin"
            ]
        );
    }

    #[test]
    fn a_growing_list_keeps_the_top_match_selected_unless_the_selection_moved() {
        let mut f = Finder::new(FinderKind::File);
        f.set_query("main");
        f.grow_list(files(&["src/deep/main.rs", "README.md"]), true);
        assert_eq!((f.selected(), f.growing), (Some("src/deep/main.rs"), true));
        // A closer match walked later goes on top, selected.
        f.grow_list(files(&["src/deep/main.rs", "README.md", "main.rs"]), true);
        assert_eq!(f.selected(), Some("main.rs"));
        // Moved by hand: it stays on its file as more arrive, and the walk ends.
        f.move_by(1);
        f.grow_list(
            files(&["src/deep/main.rs", "README.md", "main.rs", "x/main.rs"]),
            false,
        );
        assert_eq!((f.selected(), f.growing), (Some("src/deep/main.rs"), false));
    }

    #[test]
    fn plain_ascii_folds_as_the_full_fold_does() {
        let full = |name: &str| name.nfc().collect::<String>().to_lowercase();
        for name in ["README.md", "src/Main.RS", "a-B_c.D ~!@#", ""] {
            assert_eq!(fold_name(name), full(name), "{name}");
        }
        assert_eq!(fold_name("ÉTÉ/Cafe\u{301}.MD"), "été/café.md");
    }
}
