// The explorer's file tree: every entry of a folder (hidden ones too), flattened into the rows
// that are visible. A folder is read when it is opened, or when it is on screen, to see whether it
// holds only one folder: such a chain is one row (`src/explorer`), as in VS Code. With
// `show_only`, the entries come from a list of files instead of the disk (the changed-files mode),
// so a deleted file can be listed. Opening a folder reads it again; the explorer's watcher
// (`explorer/watch.rs`) compares the folders read with the disk.
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    Dir,
    File,
    /// A folder that could not be read: the row says why.
    Error,
}

/// One visible row of the tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeRow {
    /// Absolute path (for an error row: the folder that could not be read; for a chain of
    /// folders: the last).
    pub path: PathBuf,
    /// The entry's name; for a chain of folders each holding only the next, their names joined
    /// with `/`.
    pub name: String,
    /// 0 for entries of the root folder.
    pub depth: usize,
    pub kind: RowKind,
    /// A folder that is expanded.
    pub open: bool,
}

/// One entry of a folder, as the filesystem gives it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirEntryInfo {
    pub name: String,
    pub is_dir: bool,
    pub is_symlink: bool,
}

/// The filesystem calls the tree makes, a trait so tests can play a filesystem.
pub trait TreeFs {
    fn read_dir(&self, path: &Path) -> io::Result<Vec<DirEntryInfo>>;
    /// Follows symlinks: whether the target is a folder (an error for a broken link).
    fn is_dir(&self, path: &Path) -> io::Result<bool>;
}

/// The real filesystem.
pub struct DiskFs;

impl TreeFs for DiskFs {
    fn read_dir(&self, path: &Path) -> io::Result<Vec<DirEntryInfo>> {
        let mut out = Vec::new();
        for entry in std::fs::read_dir(path)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            out.push(DirEntryInfo {
                name: entry.file_name().to_string_lossy().into_owned(),
                is_dir: kind.is_dir(),
                is_symlink: kind.is_symlink(),
            });
        }
        Ok(out)
    }

    fn is_dir(&self, path: &Path) -> io::Result<bool> {
        Ok(std::fs::metadata(path)?.is_dir())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    name: String,
    path: PathBuf,
    dir: bool,
}

#[derive(Clone, Debug)]
enum Listing {
    Entries(Vec<Entry>),
    Error(String),
}

/// Numbers the trees' listings: a tree that read, dropped or re-read a folder takes the next one.
/// One counter for every tree, so a new tree (another folder browsed) never repeats a number.
static LISTING_VERSION: AtomicU64 = AtomicU64::new(1);

fn next_listing_version() -> u64 {
    LISTING_VERSION.fetch_add(1, AtomicOrdering::Relaxed)
}

/// Most folders one row stands for: a symlink to a folder above would otherwise chain for ever.
const MAX_CHAIN: usize = 64;

/// A name as runs of digits and of everything else, for natural order (2 before 10).
fn chunks(name: &str) -> Vec<(bool, String)> {
    let mut out: Vec<(bool, String)> = Vec::new();
    for c in name.chars() {
        let digit = c.is_ascii_digit();
        match out.last_mut() {
            Some((d, text)) if *d == digit => text.push(c),
            _ => out.push((digit, c.to_string())),
        }
    }
    out
}

/// Two names in natural order, ignoring case: numbers compared by value.
fn natural(a: &str, b: &str) -> Ordering {
    let (ca, cb) = (chunks(&a.to_lowercase()), chunks(&b.to_lowercase()));
    for ((da, ta), (db, tb)) in ca.iter().zip(cb.iter()) {
        let order = if *da && *db {
            let (na, nb) = (ta.trim_start_matches('0'), tb.trim_start_matches('0'));
            na.len().cmp(&nb.len()).then_with(|| na.cmp(nb))
        } else {
            ta.cmp(tb)
        };
        if order != Ordering::Equal {
            return order;
        }
    }
    ca.len().cmp(&cb.len())
}

/// Folders first, then files; each by name, ignoring case, numbers in numeric order (2 before 10);
/// names equal so are ordered by their bytes, so the order is total.
fn compare_entries(a: &Entry, b: &Entry) -> Ordering {
    b.dir
        .cmp(&a.dir)
        .then_with(|| natural(&a.name, &b.name))
        .then_with(|| a.name.cmp(&b.name))
}

pub struct FileTree {
    root: PathBuf,
    fs: Box<dyn TreeFs>,
    /// Folder path → its entries, read when first shown and again each time it is opened (and
    /// after `refresh`).
    listings: HashMap<PathBuf, Listing>,
    /// Changes whenever `listings` does, so the watcher is told only then.
    version: u64,
    expanded: HashSet<PathBuf>,
    cache: Option<Vec<TreeRow>>,
    /// Folder path → its entries, built from `show_only`'s files; None while listing the disk.
    only: Option<HashMap<PathBuf, Vec<Entry>>>,
}

impl FileTree {
    pub fn new(root: PathBuf, fs: Box<dyn TreeFs>) -> FileTree {
        FileTree {
            root,
            fs,
            listings: HashMap::new(),
            version: next_listing_version(),
            expanded: HashSet::new(),
            cache: None,
            only: None,
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The visible rows, top to bottom: the root's entries, and the entries of every open folder
    /// under its folder.
    pub fn rows(&mut self) -> &[TreeRow] {
        if self.cache.is_none() {
            let rows = self.build_rows();
            self.cache = Some(rows);
        }
        self.cache.as_deref().unwrap_or_default()
    }

    fn build_rows(&mut self) -> Vec<TreeRow> {
        let mut out = Vec::new();
        // Depth first without recursion: a deep chain of open folders must not exhaust the stack.
        let mut stack: Vec<(PathBuf, usize, usize)> = vec![(self.root.clone(), 0, 0)];
        while let Some((dir, depth, index)) = stack.last().cloned() {
            self.ensure_listing(&dir);
            let last = stack.len() - 1;
            stack[last].2 += 1;
            let entry = match self.listed(&dir) {
                Err(message) => {
                    if index == 0 {
                        out.push(TreeRow {
                            path: dir,
                            name: message.to_string(),
                            depth,
                            kind: RowKind::Error,
                            open: false,
                        });
                    } else {
                        stack.pop();
                    }
                    continue;
                }
                Ok(entries) => entries.get(index).cloned(),
            };
            let Some(e) = entry else {
                stack.pop();
                continue;
            };
            let (path, name) = if e.dir {
                self.chain(&e)
            } else {
                (e.path.clone(), e.name.clone())
            };
            let open = e.dir && self.expanded.contains(&path);
            let kind = if e.dir { RowKind::Dir } else { RowKind::File };
            out.push(TreeRow {
                path: path.clone(),
                name,
                depth,
                kind,
                open,
            });
            if open {
                stack.push((path, depth + 1, 0));
            }
        }
        out
    }

    /// Folder `e`, followed down while each folder holds only one entry and that is a folder.
    fn chain(&mut self, e: &Entry) -> (PathBuf, String) {
        let mut path = e.path.clone();
        let mut name = e.name.clone();
        for _ in 0..MAX_CHAIN {
            self.ensure_listing(&path);
            let only = match self.listed(&path) {
                Ok([single]) if single.dir => single.clone(),
                _ => break,
            };
            path = only.path;
            name = format!("{name}/{}", only.name);
        }
        (path, name)
    }

    /// A folder's entries (or why it could not be read), once `ensure_listing` read it.
    fn listed(&self, dir: &Path) -> Result<&[Entry], &str> {
        if let Some(only) = &self.only {
            return Ok(only.get(dir).map(Vec::as_slice).unwrap_or_default());
        }
        match self.listings.get(dir) {
            Some(Listing::Entries(entries)) => Ok(entries),
            Some(Listing::Error(message)) => Err(message),
            None => Ok(&[]),
        }
    }

    /// Read `dir` from the filesystem unless it is read already (or the tree lists `only`).
    fn ensure_listing(&mut self, dir: &Path) {
        if self.only.is_some() || self.listings.contains_key(dir) {
            return;
        }
        let listing = match self.fs.read_dir(dir) {
            Ok(entries) => {
                let mut out: Vec<Entry> = entries
                    .into_iter()
                    .map(|d| {
                        let path = dir.join(&d.name);
                        // A symlink is shown as what it points to; a broken one as a file (opening
                        // it says why).
                        let dir_like = if d.is_symlink {
                            self.fs.is_dir(&path).unwrap_or(false)
                        } else {
                            d.is_dir
                        };
                        Entry {
                            name: d.name,
                            path,
                            dir: dir_like,
                        }
                    })
                    .collect();
                out.sort_by(compare_entries);
                Listing::Entries(out)
            }
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                Listing::Error("(permission denied)".into())
            }
            Err(e) => Listing::Error(format!("(cannot read: {e})")),
        };
        self.listings.insert(dir.to_path_buf(), listing);
        self.version = next_listing_version();
    }

    /// Changes whenever a folder is read, dropped, read again, opened or closed.
    pub fn listing_version(&self) -> u64 {
        self.version
    }

    /// The root and the open folders (with the folders of a chain leading to one), each with the
    /// names it held when read: what the watcher compares with the disk. A closed folder is left
    /// out (it is read again when opened), and so is one that could not be read (its row says
    /// why).
    pub fn listed_folders(&self) -> Vec<(PathBuf, Vec<String>)> {
        let mut out = Vec::new();
        for (dir, listing) in &self.listings {
            let Listing::Entries(entries) = listing else {
                continue;
            };
            let open = *dir == self.root || self.expanded.iter().any(|e| e.starts_with(dir));
            if !open {
                continue;
            }
            let names = entries.iter().map(|e| e.name.clone()).collect();
            out.push((dir.clone(), names));
        }
        out
    }

    pub fn is_open(&self, dir: &Path) -> bool {
        self.expanded.contains(dir)
    }

    /// Open a folder. It is read again, so it shows what is on disk now, also when it was read
    /// before (closed, or on screen to see whether it chains).
    pub fn expand(&mut self, dir: &Path) {
        if self.expanded.insert(dir.to_path_buf()) {
            self.cache = None;
            self.listings.remove(dir);
            self.version = next_listing_version();
        }
    }

    pub fn collapse(&mut self, dir: &Path) {
        if self.expanded.remove(dir) {
            self.cache = None;
            self.version = next_listing_version();
        }
    }

    /// The folder holding `path`, or None for an entry of the root (or a path outside it).
    pub fn parent_of(&self, path: &Path) -> Option<PathBuf> {
        let parent = path.parent()?;
        if parent == self.root || !self.contains(parent) {
            return None;
        }
        Some(parent.to_path_buf())
    }

    /// Open every folder between the root and `path`, so its row is visible.
    pub fn reveal(&mut self, path: &Path) {
        let mut p = self.parent_of(path);
        while let Some(dir) = p {
            p = self.parent_of(&dir);
            self.expand(&dir);
        }
    }

    fn contains(&self, path: &Path) -> bool {
        path != self.root && path.starts_with(&self.root)
    }

    /// List only `paths` (relative to the root, `/`-separated) and the folders holding them, each
    /// folder open when first listed (one closed meanwhile stays closed when listed again); None
    /// lists the disk again, the folders opened meanwhile staying open while they exist.
    pub fn show_only(&mut self, paths: Option<&[String]>) {
        self.cache = None;
        let Some(paths) = paths else {
            self.only = None;
            self.forget_deleted_folders();
            return;
        };
        let before = self.only.take();
        let mut only: HashMap<PathBuf, Vec<Entry>> = HashMap::new();
        for rel in paths {
            let parts: Vec<&str> = rel.split('/').collect();
            let mut dir = self.root.clone();
            for (i, part) in parts.iter().enumerate() {
                let path = dir.join(part);
                let is_dir = i + 1 < parts.len();
                if !is_dir {
                    only.entry(dir.clone()).or_default().push(Entry {
                        name: part.to_string(),
                        path: path.clone(),
                        dir: false,
                    });
                } else if !only.contains_key(&path) {
                    // A folder is added once, when the first file under it is.
                    only.entry(dir.clone()).or_default().push(Entry {
                        name: part.to_string(),
                        path: path.clone(),
                        dir: true,
                    });
                    only.insert(path.clone(), Vec::new());
                    if !before.as_ref().is_some_and(|b| b.contains_key(&path)) {
                        self.expanded.insert(path.clone());
                    }
                }
                dir = path;
            }
        }
        for entries in only.values_mut() {
            entries.sort_by(compare_entries);
        }
        self.only = Some(only);
    }

    /// Listing `show_only`'s files rather than the disk.
    pub fn filtered(&self) -> bool {
        self.only.is_some()
    }

    /// Every file `show_only` lists, in the tree's order, closed folders included; none when the
    /// tree lists the disk.
    pub fn listed_files(&self) -> Vec<PathBuf> {
        let Some(only) = &self.only else {
            return Vec::new();
        };
        let mut out = Vec::new();
        // Depth first without recursion, as `build_rows`.
        let mut stack: Vec<(&Path, usize)> = vec![(self.root.as_path(), 0)];
        while let Some((dir, index)) = stack.last().copied() {
            let entries = only.get(dir).map(Vec::as_slice).unwrap_or_default();
            let Some(entry) = entries.get(index) else {
                stack.pop();
                continue;
            };
            let last = stack.len() - 1;
            stack[last].1 += 1;
            if entry.dir {
                stack.push((entry.path.as_path(), 0));
            } else {
                out.push(entry.path.clone());
            }
        }
        out
    }

    /// Read the folders again (files added or removed since); open folders stay open while they
    /// exist.
    pub fn refresh(&mut self) {
        self.listings.clear();
        self.version = next_listing_version();
        self.cache = None;
        // Listing changed files: the caller lists them again (`show_only`).
        if self.only.is_some() {
            return;
        }
        self.forget_deleted_folders();
    }

    /// A folder deleted meanwhile is forgotten: if it comes back (a checkout), it comes back closed.
    fn forget_deleted_folders(&mut self) {
        let fs = &self.fs;
        self.expanded.retain(|dir| fs.is_dir(dir).unwrap_or(false));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_order_ignores_case_and_reads_numbers() {
        let mut names = vec!["file10.md", "README.md", "file2.md", ".env"];
        names.sort_by(|a, b| natural(a, b).then_with(|| a.cmp(b)));
        assert_eq!(names, [".env", "file2.md", "file10.md", "README.md"]);
    }
}
